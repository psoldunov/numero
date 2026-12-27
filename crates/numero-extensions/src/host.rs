//! The JavaScript side: one dedicated thread owns the QuickJS runtime and
//! its one shared context. It runs every script at load, reports what they
//! asked for as [`Event`]s, then serves extension function calls sent over
//! a channel until every [`ScriptFunction`] holding the sender is gone.
//!
//! A deadline guards every run: QuickJS's interrupt handler aborts a
//! script past it, so an endless loop costs one timeout, not the thread.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use numero_engine::{FunctionSpec, ScriptFunction, ScriptValue, UnitSpec};
use rquickjs::context::EvalOptions;
use rquickjs::function::Rest;
use rquickjs::{
    Array, Coerced, Context, Ctx, Exception, Function, Object, Persistent, Runtime,
    String as JsString, Value,
};

use crate::convert::{self, TextBudget, coerce_text, exception_text};
use crate::files::{ScriptFile, read_source};

/// How long one extension function call may run.
const CALL_TIMEOUT: Duration = Duration::from_millis(250);
/// How long one file may run at load.
const FILE_TIMEOUT: Duration = Duration::from_millis(1000);
/// After a call times out, further calls to that function fail at once
/// for this long, so a document calling it on every line stays usable.
const COOLDOWN: Duration = Duration::from_secs(2);
/// The error a timed-out call gives.
const TIMED_OUT: &str = "extension timed out";

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const STACK_LIMIT: usize = 1024 * 1024;
/// Extra wait for a reply past the deadline, for the interrupt to land.
const REPLY_SLACK: Duration = Duration::from_millis(50);
/// Time available to all calls in one burst, including time queued.
const BURST_TIMEOUT: Duration = Duration::from_millis(350);
pub(super) const LOG_BYTES: usize = 64 * 1024;
/// Shared byte allowance for script startup events, including queued event overhead.
const STARTUP_BYTES: usize = 1024 * 1024;
const OUTPUT_TRUNCATED: &str = "Extension log truncated";
const DIAGNOSTIC_TRUNCATED: &str = "Error: startup diagnostic truncated";
const NOTICE_BYTES: usize =
    2 * std::mem::size_of::<Event>() + OUTPUT_TRUNCATED.len() + DIAGNOSTIC_TRUNCATED.len();

thread_local! {
    static EVALUATION_START: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Resets the shared extension call allowance for the next document evaluation.
///
/// Call this on the evaluating thread immediately before each evaluation. The
/// worker applies the reset at the next call when no requests are in flight.
pub fn reset_evaluation_budget() {
    EVALUATION_START.set(Some(Instant::now()));
}

/// Functions are rooted in Rust for the lifetime of the worker's context.
type Functions = RefCell<Vec<Persistent<Function<'static>>>>;
/// Shared allowance for an evaluation burst; queued time counts against it.
#[derive(Debug)]
struct Burst {
    remaining: Duration,
    in_flight: usize,
    evaluation_start: Option<Instant>,
}

impl Burst {
    /// Applies a newly marked evaluation boundary and reserves time for the next call.
    ///
    /// # Errors
    ///
    /// Returns a timeout when no time remains in the current burst.
    fn reserve(&mut self) -> Result<Duration, String> {
        let evaluation_start = EVALUATION_START.get();
        if self.in_flight == 0 && evaluation_start > self.evaluation_start {
            self.remaining = BURST_TIMEOUT;
            self.evaluation_start = evaluation_start;
        }
        let allowance = self.remaining.min(CALL_TIMEOUT);
        if allowance.is_zero() {
            return Err(TIMED_OUT.into());
        }
        self.remaining -= allowance;
        self.in_flight += 1;
        Ok(allowance)
    }

    /// Returns the unused part of `allowance` after a call that ran from `start` to `end`.
    fn finish(&mut self, allowance: Duration, start: Instant, end: Instant) {
        self.remaining += allowance.saturating_sub(end.duration_since(start));
        self.in_flight -= 1;
    }
}

/// Byte budget shared by startup messages and script error diagnostics.
#[derive(Debug)]
struct LogBudget {
    remaining: Cell<usize>,
    startup: Cell<usize>,
    truncated_output: Cell<bool>,
    truncated_error: Cell<bool>,
}

impl LogBudget {
    /// Creates an empty startup log budget with room for bounded diagnostics.
    fn new() -> Self {
        Self {
            remaining: Cell::new(LOG_BYTES),
            startup: Cell::new(STARTUP_BYTES - NOTICE_BYTES),
            truncated_output: Cell::new(false),
            truncated_error: Cell::new(false),
        }
    }

    /// Appends `line` to `events` if its startup reservation and the current
    /// log allowance cover it. Returns whether the reservation should be kept.
    fn append(&self, events: &Events, line: Option<String>, is_error: bool) -> bool {
        if let Some(line) = line {
            let bytes = line.len() + std::mem::size_of::<Event>();
            if let Some(left) = self.remaining.get().checked_sub(bytes).or_else(|| is_error.then_some(self.remaining.get())) {
                self.remaining.set(left);
                push(
                    events,
                    if is_error {
                        Event::Error(line)
                    } else {
                        Event::Log(line)
                    },
                );
                return true;
            }
        }
        self.remaining.set(0);
        if is_error {
            if !self.truncated_error.replace(true) {
                push(events, Event::Error(DIAGNOSTIC_TRUNCATED.into()));
            }
        } else if !self.truncated_output.replace(true) {
            push(events, Event::Log(OUTPUT_TRUNCATED.into()));
        }
        false
    }
}

/// What the scripts did at load, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Log(String),
    Error(String),
    SetVariable(String, ScriptValue),
    AddUnit(UnitSpec),
    AddFunction(FunctionSpec, u32),
}

/// A loaded runtime: its events and the way to call its functions.
#[derive(Debug)]
pub struct Host {
    pub events: Vec<Event>,
    calls: Sender<Call>,
    burst: Arc<Mutex<Burst>>,
}

#[derive(Debug)]
struct Call {
    index: u32,
    args: Vec<ScriptValue>,
    deadline: Instant,
    reply: SyncSender<Result<ScriptValue, String>>,
}

/// Collects events while loading; `None` afterwards, so `log()` inside a
/// function called on every keystroke does not pile up.
type Events = Rc<RefCell<Option<Vec<Event>>>>;

/// Runs `scripts` on a new JavaScript thread and returns its startup events and call handle.
///
/// # Errors
///
/// Returns an error when the worker or JavaScript runtime cannot start or loading exceeds its budget.
pub fn start(scripts: Vec<ScriptFile>) -> Result<Host, String> {
    let budget = FILE_TIMEOUT * u32::try_from(scripts.len()).unwrap_or(u32::MAX);
    let (calls, call_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("numero-extensions".into())
        .spawn(move || serve(scripts, &events_tx, &call_rx))
        .map_err(|e| format!("could not start the extensions thread: {e}"))?;
    let events = events_rx
        .recv_timeout(budget + Duration::from_secs(1))
        .map_err(|_| "extensions did not finish loading".to_string())??;
    Ok(Host {
        events,
        calls,
        burst: Arc::new(Mutex::new(Burst {
            remaining: BURST_TIMEOUT,
            in_flight: 0,
            evaluation_start: None,
        })),
    })
}

impl Host {
    /// Returns engine function `index`, sharing the host's deadline across a burst.
    pub fn function(&self, index: u32) -> ScriptFunction {
        let calls = self.calls.clone();
        let burst = Arc::clone(&self.burst);
        let cooling_until: Mutex<Option<Instant>> = Mutex::new(None);
        Arc::new(move |args: &[ScriptValue]| {
            let now = Instant::now();
            let cooldown = *cooling_until.lock().unwrap_or_else(PoisonError::into_inner);
            if cooldown.is_some_and(|t| now < t) {
                return Err(TIMED_OUT.into());
            }
            let allowance = burst
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .reserve()?;
            let result = call(&calls, index, args, now + allowance);
            let finished = Instant::now();
            burst
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finish(allowance, now, finished);
            if allowance == CALL_TIMEOUT && matches!(&result, Err(e) if e == TIMED_OUT) {
                *cooling_until.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(finished + COOLDOWN);
            }
            result
        })
    }
}

/// Sends function `index` and `args` to the worker and waits for its result.
///
/// # Errors
///
/// Returns a timeout if the `deadline` passes or the worker drops a queued
/// request unanswered. Returns other worker errors as reported.
fn call(
    calls: &Sender<Call>,
    index: u32,
    args: &[ScriptValue],
    deadline: Instant,
) -> Result<ScriptValue, String> {
    let (reply, reply_rx) = mpsc::sync_channel(1);
    let request = Call {
        index,
        args: args.to_vec(),
        deadline,
        reply,
    };
    calls
        .send(request)
        .map_err(|_| "extensions are not running".to_string())?;
    let wait = (deadline + REPLY_SLACK).saturating_duration_since(Instant::now());
    match reply_rx.recv_timeout(wait) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(TIMED_OUT.into()),
    }
}

/// Loads `scripts`, sends the startup outcome to `events_tx` and serves `calls` until disconnected.
fn serve(
    scripts: Vec<ScriptFile>,
    events_tx: &SyncSender<Result<Vec<Event>, String>>,
    calls: &Receiver<Call>,
) {
    let deadline = Rc::new(Cell::new(None::<Instant>));
    let (runtime, context) = match runtime(&deadline) {
        Ok(pair) => pair,
        Err(error) => {
            let _ = events_tx.send(Err(format!("could not start JavaScript: {error}")));
            return;
        }
    };
    context.with(|ctx| {
        let length = match ctx.eval::<Function<'_>, _>("text => text.length") {
            Ok(length) => Rc::new(length),
            Err(error) => {
                let _ = events_tx.send(Err(format!("could not initialize JavaScript: {error}")));
                return;
            }
        };
        let events: Events = Rc::new(RefCell::new(Some(Vec::new())));
        let functions = Rc::new(Functions::default());
        load_scripts(
            &ctx,
            &deadline,
            &events,
            Rc::downgrade(&functions),
            &length,
            scripts,
        );
        let loaded = events.borrow_mut().take().unwrap_or_default();
        if events_tx.send(Ok(loaded)).is_err() {
            return;
        }
        while let Ok(request) = calls.recv() {
            if Instant::now() >= request.deadline {
                continue;
            }
            deadline.set(Some(request.deadline));
            let result = invoke(&ctx, &functions, &length, &request);
            let result = if Instant::now() >= request.deadline {
                Err(TIMED_OUT.into())
            } else {
                result
            };
            deadline.set(None);
            let _ = request.reply.send(result);
        }
    });
    drop(context);
    drop(runtime);
}

/// Drains queued jobs in `ctx` under its active interrupt deadline.
///
/// # Errors
/// Rethrows a failed job's retained exception into the calling context.
fn drain_jobs(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    ctx.drain_jobs().map_err(|error| match error.into_value(ctx) {
        Ok(value) => ctx.throw(value),
        Err(error) => error,
    })
}

/// Creates a memory- and stack-limited runtime and context with the given interrupt deadline.
///
/// # Errors
///
/// Propagates failure to create the runtime or context.
fn runtime(deadline: &Rc<Cell<Option<Instant>>>) -> rquickjs::Result<(Runtime, Context)> {
    let runtime = Runtime::new()?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let deadline = Rc::clone(deadline);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        deadline.get().is_some_and(|t| Instant::now() >= t)
    })));
    let context = Context::full(&runtime)?;
    Ok((runtime, context))
}

/// Appends an `event` only while the `events` collector is active.
fn push(events: &Events, event: Event) {
    if let Some(events) = events.borrow_mut().as_mut() {
        events.push(event);
    }
}

/// Installs extension bindings in `ctx`, then reads and runs `scripts` one at a time
/// with per-file evaluation deadlines and appends startup events to `events`.
fn load_scripts<'js>(
    ctx: &Ctx<'js>,
    deadline: &Cell<Option<Instant>>,
    events: &Events,
    functions: Weak<Functions>,
    length: &Rc<Function<'js>>,
    scripts: Vec<ScriptFile>,
) {
    let budget = Rc::new(LogBudget::new());
    if let Err(error) = install(ctx, events, functions, length, Rc::clone(&budget)) {
        append_host_event(events, &budget, format!("Error: {error}"), true);
    }
    for script in scripts {
        append_host_event(events, &budget, format!("Loading {}", script.name), false);
        match read_source(&script.path) {
            Ok(source) => run_file(ctx, deadline, events, &budget, length, &script.name, source),
            Err(error) => append_host_event(
                events,
                &budget,
                format!("Error: could not read {}: {error}", script.name),
                true,
            ),
        }
    }
}

/// Queues a host-generated `line` in `events` within the shared startup allowance.
fn append_host_event(events: &Events, budget: &LogBudget, line: String, is_error: bool) {
    if let Some(left) = budget
        .startup
        .get()
        .checked_sub(std::mem::size_of::<Event>() + line.len())
    {
        budget.startup.set(left);
        push(
            events,
            if is_error {
                Event::Error(line)
            } else {
                Event::Log(line)
            },
        );
    } else {
        budget.append(events, None, is_error);
    }
}

/// Runs named `source` in `ctx` under `deadline` and records failures in
/// `events` within `budget`, checking string lengths with `length`.
fn run_file<'js>(
    ctx: &Ctx<'js>,
    deadline: &Cell<Option<Instant>>,
    events: &Events,
    budget: &LogBudget,
    length: &Function<'js>,
    name: &str,
    source: String,
) {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.filename = Some(name.to_string());
    let end = Instant::now() + FILE_TIMEOUT;
    deadline.set(Some(end));
    let result = ctx.eval_with_options::<(), _>(source, options)
        .and_then(|()| drain_jobs(ctx));
    if result.is_err() || Instant::now() >= end {
        let mut text = TextBudget::new(&budget.startup, length, LOG_BYTES);
        let thrown = ctx.catch();
        let line = text
            .charge(std::mem::size_of::<Event>())
            .ok()
            .and_then(|()| describe_error(thrown, end, &mut text));
        if budget.append(events, line, true) {
            text.commit();
        }
    }
    deadline.set(None);
}

/// Formats the exception `thrown` within the `text` allowance, substituting
/// a timeout diagnostic if the deadline `end` has passed.
fn describe_error<'js>(
    thrown: Value<'js>,
    end: Instant,
    text: &mut TextBudget<'_, 'js>,
) -> Option<String> {
    let (message, line) = if Instant::now() >= end {
        (None, None)
    } else if let Some(exception) = thrown
        .clone()
        .into_object()
        .and_then(Exception::from_object)
    {
        let message = exception_text(&exception, "message", text);
        let line = exception_text(&exception, "stack", text)
            .ok()
            .flatten()
            .and_then(|stack| line_in(stack.as_str()));
        (Some((message, "")), line)
    } else {
        (Some((coerce_text(thrown, text), "unknown error")), None)
    };
    if Instant::now() >= end {
        let timeout = file_timeout_message();
        text.charge(timeout.len()).ok()?;
        return Some(timeout);
    }
    let (message, fallback) = message?;
    let message = message.ok()?;
    let message = message.as_ref().map_or(fallback, |text| text.as_str());
    let prefix = match line {
        Some(line) => format!("Error on line {line}: "),
        None => "Error: ".into(),
    };
    text.charge(prefix.len()).ok()?;
    Some(prefix + message)
}

/// Returns the startup timeout diagnostic shown in the log.
fn file_timeout_message() -> String {
    format!("Error: ran longer than {} ms", FILE_TIMEOUT.as_millis())
}

/// The line of the innermost script frame (`at f (file:LINE:COL)` or
/// `at file:LINE:COL`), skipping native ones; Numi reports the line the
/// exception was raised on, wherever that is.
fn line_in(stack: &str) -> Option<u32> {
    stack.lines().find_map(|frame| {
        let location = frame.trim().strip_prefix("at ")?;
        let location = match location.rfind('(') {
            Some(open) => location[open + 1..].trim_end_matches(')'),
            None => location,
        };
        let mut parts = location.rsplitn(3, ':');
        let _column = parts.next()?;
        let line = parts.next()?.parse().ok()?;
        parts.next().map(|_| line)
    })
}

/// Throws a JavaScript type error with `message` in `ctx` and returns its Rust error.
fn throw(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, message)
}

/// Installs the JavaScript bindings in `ctx`, collecting startup `events`
/// within the log `budget` and storing startup functions in the worker's `functions` registry.
/// The bindings borrow `length` weakly so they cannot keep the JavaScript context alive.
///
/// # Errors
///
/// Propagates failure to create or install the bindings.
fn install<'js>(
    ctx: &Ctx<'js>,
    events: &Events,
    functions: Weak<Functions>,
    length: &Rc<Function<'js>>,
    budget: Rc<LogBudget>,
) -> rquickjs::Result<()> {
    let numi = Object::new(ctx.clone())?;

    let sink = Rc::clone(events);
    let bytes = Rc::clone(&budget);
    let size = Rc::downgrade(length);
    let set_variable = move |ctx: Ctx<'js>, name: JsString<'js>, value: Value<'js>| {
        register(&ctx, &sink, &bytes.startup, &size, "setVariable", |text| {
            let name = text.copy(name)?;
            let value = convert::script_value(&value, text)?;
            Ok(Event::SetVariable(name, value))
        })
    };
    numi.set("setVariable", Function::new(ctx.clone(), set_variable)?)?;

    let sink = Rc::clone(events);
    let bytes = Rc::clone(&budget);
    let size = Rc::downgrade(length);
    let add_unit = move |ctx: Ctx<'js>, dict: Object<'js>| {
        register(&ctx, &sink, &bytes.startup, &size, "addUnit", |text| {
            convert::unit_spec(&dict, text).map(Event::AddUnit)
        })
    };
    numi.set("addUnit", Function::new(ctx.clone(), add_unit)?)?;

    let sink = Rc::clone(events);
    let bytes = Rc::clone(&budget);
    let size = Rc::downgrade(length);
    let add_function = move |ctx: Ctx<'js>, dict: Object<'js>, function: Function<'js>| {
        register(&ctx, &sink, &bytes.startup, &size, "addFunction", |text| {
            let spec = convert::function_spec(&dict, text)?;
            let functions = functions.upgrade().ok_or("extensions are shutting down")?;
            let mut functions = functions.borrow_mut();
            let index = u32::try_from(functions.len()).map_err(|_| "too many functions")?;
            functions.push(Persistent::save(&ctx, function));
            Ok(Event::AddFunction(spec, index))
        })
    };
    numi.set("addFunction", Function::new(ctx.clone(), add_function)?)?;

    let sink = Rc::clone(events);
    let size = Rc::downgrade(length);
    let log = move |parts: Rest<Value<'js>>| {
        if let Some(size) = size.upgrade() {
            append_log(&sink, &budget, &size, parts.0)?;
        }
        rquickjs::Result::Ok(())
    };
    let globals = ctx.globals();
    globals.set("numi", numi)?;
    globals.set("log", Function::new(ctx.clone(), log)?)?;
    Ok(())
}

/// Builds and queues one startup registration with `convert`. Holds its overhead
/// and text in the shared `available` pool even when getters queue nested events.
///
/// # Errors
///
/// Throws a JS error in `ctx` with `binding` and the reason conversion failed.
fn register<'js>(
    ctx: &Ctx<'js>,
    events: &Events,
    available: &Cell<usize>,
    length: &Weak<Function<'js>>,
    binding: &str,
    convert: impl FnOnce(&mut TextBudget<'_, 'js>) -> Result<Event, String>,
) -> rquickjs::Result<()> {
    if events.borrow().is_none() {
        return Ok(());
    }
    let length = length
        .upgrade()
        .ok_or_else(|| throw(ctx, "extensions are shutting down"))?;
    let mut text = TextBudget::new(available, &length, STARTUP_BYTES);
    let event = text
        .charge(std::mem::size_of::<Event>())
        .map_err(String::from)
        .and_then(|()| convert(&mut text))
        .map_err(|error| throw(ctx, &format!("{binding}: {error}")))?;
    push(events, event);
    text.commit();
    Ok(())
}

/// Joins the JavaScript log `parts` and queues the line within the shared `budget`.
/// Uses `length` to bound each conversion before copying it into the line.
///
/// # Errors
///
/// Propagates errors from converting a logged value to text.
fn append_log<'js>(
    events: &Events,
    budget: &LogBudget,
    length: &Function<'js>,
    parts: Vec<Value<'js>>,
) -> rquickjs::Result<()> {
    if events.borrow().is_none() {
        return Ok(());
    }
    let mut text = TextBudget::new(&budget.startup, length, budget.remaining.get());
    if text.charge(std::mem::size_of::<Event>()).is_err() {
        budget.append(events, None, false);
        return Ok(());
    }
    let mut line = String::new();
    for (index, part) in parts.into_iter().enumerate() {
        if index != 0 {
            if text.charge(1).is_err() {
                budget.append(events, None, false);
                return Ok(());
            }
            line.push(' ');
        }
        let Coerced(part) = part.get::<Coerced<JsString<'js>>>()?;
        let Some(part) = text.read(part)? else {
            budget.append(events, None, false);
            return Ok(());
        };
        line.push_str(part.as_str());
    }
    if budget.append(events, Some(line), false) {
        text.commit();
    }
    Ok(())
}

/// Invokes the function selected by `request` in `ctx` using the worker's `functions`.
///
/// # Errors
///
/// Returns an error when the function is missing, throws, exceeds its deadline
/// or returns an invalid value.
fn invoke<'js>(
    ctx: &Ctx<'js>,
    functions: &Functions,
    length: &Function<'js>,
    request: &Call,
) -> Result<ScriptValue, String> {
    let function = functions
        .borrow()
        .get(request.index as usize)
        .cloned()
        .ok_or("extension function is missing")?
        .restore(ctx)
        .map_err(|error| error.to_string())?;
    let prepared = (|| {
        let values = Array::new(ctx.clone())?;
        for (i, arg) in request.args.iter().enumerate() {
            values.set(i, convert::value_dict(ctx, arg)?)?;
        }
        rquickjs::Result::Ok(values)
    })();
    let values = prepared.map_err(|e| e.to_string())?;
    let available = Cell::new(LOG_BYTES);
    let mut text = TextBudget::new(&available, length, LOG_BYTES);
    match function.call::<_, Value<'_>>((values,)).and_then(|value| {
        drain_jobs(ctx)?;
        Ok(value)
    }) {
        Ok(result) => {
            convert::script_value(&result, &mut text).map_err(|e| format!("extension result: {e}"))
        }
        Err(rquickjs::Error::Exception) => Err(exception_message(ctx, request.deadline, &mut text)),
        Err(error) => Err(error.to_string()),
    }
}

/// Consumes the pending exception in `ctx` and returns a bounded message
/// within the `text` allowance while time remains before `deadline`.
fn exception_message<'js>(
    ctx: &Ctx<'js>,
    deadline: Instant,
    text: &mut TextBudget<'_, 'js>,
) -> String {
    let thrown = ctx.catch();
    if Instant::now() >= deadline {
        return TIMED_OUT.into();
    }
    let (message, fallback) = match thrown
        .clone()
        .into_object()
        .and_then(Exception::from_object)
    {
        Some(exception) => (exception_text(&exception, "message", text), "error"),
        None => (coerce_text(thrown, text), "unknown error"),
    };
    match message {
        Ok(Some(value)) => value.as_str().into(),
        Ok(None) => fallback.into(),
        Err(reason) => reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, Host, OUTPUT_TRUNCATED, ScriptFile, line_in, start};

    /// Writes `source` to a temporary file and returns the host after loading it as `name`.
    ///
    /// # Panics
    /// Panics if the fixture cannot be written or the host fails to start.
    fn start_source(name: &str, source: &str) -> Host {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(name);
        std::fs::write(&path, source).expect("write script");
        start(vec![ScriptFile {
            name: name.into(),
            path,
        }])
        .expect("start host")
    }

    /// Checks that native frames are skipped and the first script line is returned.
    #[test]
    fn finds_the_innermost_script_line() {
        let stack = "    at addUnit (native)\n    at <eval> (sub/a.js:7:3)\n";
        assert_eq!(line_in(stack), Some(7));
        assert_eq!(line_in("    at b.js:3:9\n"), Some(3));
        assert_eq!(line_in("    at f (native)\n"), None);
    }

    #[test]
    fn callback_conversion_errors_are_bounded() {
        let host = start_source(
            "callbacks.js",
            r#"
                numi.addFunction({id:'throwslarge'}, () => { throw new Error('ü'.repeat(40 * 1024)); });
                numi.addFunction({id:'throwsvalue'}, () => { throw {toString: () => '😀'.repeat(20 * 1024)}; });
                numi.addFunction({id:'returnslarge'}, () => ({double: 1, unitId: 'ü'.repeat(40 * 1024)}));
            "#,
        );
        let mut count = 0;
        for event in &host.events {
            if let Event::AddFunction(spec, index) = event {
                let error = host.function(*index)(&[]).expect_err("oversized callback text");
                assert!(error.contains("byte limit"), "{}", spec.id);
                assert!(error.len() < 1024, "{}", spec.id);
                count += 1;
            }
        }
        assert_eq!(count, 3);
    }

    #[test]
    fn reentrant_getters_and_logs_share_the_startup_allowance() {
        let host = start_source(
            "reentrant.js",
            r#"
                const filler = 'f'.repeat(16 * 1024);
                for (let i = 0; i < 62; i++) numi.setVariable(filler, 1);
                numi.setVariable('outer' + filler, {
                    get double() {
                        try {
                            numi.setVariable('nested' + filler, 1);
                        } catch (error) {
                            if (error.message.includes('byte limit')) return 7;
                            throw error;
                        }
                        return 9;
                    }
                });
                log(filler);
            "#,
        );
        let outer = host.events.iter().find_map(|event| match event {
            Event::SetVariable(name, value) if name.starts_with("outer") => Some(value.number),
            _ => None,
        });
        assert_eq!(outer, Some(7.0));
        assert!(host.events.contains(&Event::Log(OUTPUT_TRUNCATED.into())));
    }
}
