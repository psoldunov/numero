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
    Array, Coerced, Context, Ctx, Exception, Function, Object, Persistent, Runtime, Value,
};

use crate::convert;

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
/// Calls less than this far apart count as part of the same evaluation burst.
const BURST_GAP: Duration = Duration::from_millis(100);
/// Time available to all calls in one burst, including time queued.
const BURST_TIMEOUT: Duration = Duration::from_millis(350);
pub(super) const LOG_BYTES: usize = 64 * 1024;

/// Functions are rooted in Rust for the lifetime of the worker's context.
type Functions = RefCell<Vec<Persistent<Function<'static>>>>;
/// Shared allowance for an evaluation burst; queued time counts against it.
#[derive(Debug)]
struct Burst {
    remaining: Duration,
    in_flight: usize,
    last_finished: Option<Instant>,
}

impl Burst {
    /// Resets the budget after a quiet gap and reserves time for a call starting at `now`.
    ///
    /// # Errors
    ///
    /// Returns a timeout when no time remains in the current burst.
    fn reserve(&mut self, now: Instant) -> Result<Duration, String> {
        if self.in_flight == 0
            && self
                .last_finished
                .is_none_or(|last| now.saturating_duration_since(last) >= BURST_GAP)
        {
            self.remaining = BURST_TIMEOUT;
        }
        let allowance = self.remaining.min(CALL_TIMEOUT);
        if allowance.is_zero() {
            if self.in_flight == 0 {
                self.last_finished = Some(now);
            }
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
        self.last_finished = Some(self.last_finished.map_or(end, |last| end.max(last)));
    }
}

/// Byte budget shared by startup messages and script error diagnostics.
#[derive(Debug)]
struct LogBudget {
    remaining: Cell<usize>,
    truncated_output: Cell<bool>,
    truncated_error: Cell<bool>,
}

impl LogBudget {
    /// Creates an empty startup log budget with room for bounded diagnostics.
    fn new() -> Self {
        Self {
            remaining: Cell::new(LOG_BYTES),
            truncated_output: Cell::new(false),
            truncated_error: Cell::new(false),
        }
    }

    /// Appends `line` to `events` if it fits. On overflow, records one
    /// truncation notice for ordinary output and one for errors.
    fn append(&self, events: &Events, line: Option<String>, is_error: bool) {
        if let Some(line) = line {
            let bytes = line.len() + std::mem::size_of::<Event>();
            if let Some(left) = self.remaining.get().checked_sub(bytes) {
                self.remaining.set(left);
                push(
                    events,
                    if is_error {
                        Event::Error(line)
                    } else {
                        Event::Log(line)
                    },
                );
                return;
            }
        }
        self.remaining.set(0);
        if is_error {
            if !self.truncated_error.replace(true) {
                push(
                    events,
                    Event::Error("Error: startup diagnostic truncated".into()),
                );
            }
        } else if !self.truncated_output.replace(true) {
            push(events, Event::Log("Extension log truncated".into()));
        }
    }
}

/// A file to run: its relative name and its source, or why it could not
/// be read.
#[derive(Debug, Clone)]
pub struct Script {
    pub name: String,
    pub source: Result<String, String>,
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
pub fn start(scripts: Vec<Script>) -> Result<Host, String> {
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
            last_finished: None,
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
                .reserve(now)?;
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
    scripts: Vec<Script>,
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
    let events: Events = Rc::new(RefCell::new(Some(Vec::new())));
    let functions = Rc::new(Functions::default());
    context.with(|ctx| {
        load_scripts(&ctx, &deadline, &events, Rc::downgrade(&functions), scripts);
    });
    let loaded = events.borrow_mut().take().unwrap_or_default();
    if events_tx.send(Ok(loaded)).is_err() {
        return;
    }
    while let Ok(request) = calls.recv() {
        if Instant::now() >= request.deadline {
            continue;
        }
        deadline.set(Some(request.deadline));
        let result = context.with(|ctx| invoke(&ctx, &functions, &request));
        let result = if Instant::now() >= request.deadline {
            Err(TIMED_OUT.into())
        } else {
            result
        };
        deadline.set(None);
        let _ = request.reply.send(result);
    }
    drop(functions);
    drop(context);
    drop(runtime);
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

/// Installs extension bindings in `ctx`, then runs `scripts` in order with per-file
/// deadlines and appends their startup events to `events`.
fn load_scripts(
    ctx: &Ctx<'_>,
    deadline: &Cell<Option<Instant>>,
    events: &Events,
    functions: Weak<Functions>,
    scripts: Vec<Script>,
) {
    let budget = Rc::new(LogBudget::new());
    if let Err(error) = install(ctx, events, functions, Rc::clone(&budget)) {
        push(events, Event::Error(format!("Error: {error}")));
    }
    for script in scripts {
        push(events, Event::Log(format!("Loading {}", script.name)));
        match script.source {
            Ok(source) => run_file(ctx, deadline, events, &budget, &script.name, source),
            Err(error) => push(events, Event::Error(format!("Error: {error}"))),
        }
    }
}

/// Runs named `source` in `ctx` under `deadline` and records failures in
/// `events` within the shared log `budget`.
fn run_file(
    ctx: &Ctx<'_>,
    deadline: &Cell<Option<Instant>>,
    events: &Events,
    budget: &LogBudget,
    name: &str,
    source: String,
) {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.filename = Some(name.to_string());
    let end = Instant::now() + FILE_TIMEOUT;
    deadline.set(Some(end));
    let result = ctx.eval_with_options::<(), _>(source, options);
    if result.is_err() || Instant::now() >= end {
        budget.append(events, Some(describe_error(ctx, end)), true);
    }
    deadline.set(None);
}

/// Consumes the exception in `ctx` and returns Numi's error text.
/// Uses a generic timeout message if the file deadline `end` has passed.
fn describe_error(ctx: &Ctx<'_>, end: Instant) -> String {
    let thrown = ctx.catch();
    if Instant::now() >= end {
        return file_timeout_message();
    }
    let (message, stack) = match thrown
        .clone()
        .into_object()
        .and_then(Exception::from_object)
    {
        Some(exception) => (
            exception.message().unwrap_or_default(),
            exception.stack().unwrap_or_default(),
        ),
        None => (coerce(thrown), String::new()),
    };
    if Instant::now() >= end {
        return file_timeout_message();
    }
    match line_in(&stack) {
        Some(line) => format!("Error on line {line}: {message}"),
        None => format!("Error: {message}"),
    }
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

/// Converts a JavaScript `value` to error text, with a fallback if conversion fails.
fn coerce(value: Value<'_>) -> String {
    value
        .get::<Coerced<String>>()
        .map(|c| c.0)
        .unwrap_or_else(|_| "unknown error".into())
}

/// Throws a JavaScript type error with `message` in `ctx` and returns its Rust error.
fn throw(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, message)
}

/// Installs the JavaScript bindings in `ctx`, collecting startup `events`
/// within the log `budget` and storing startup functions in the worker's `functions` registry.
///
/// # Errors
///
/// Propagates failure to create or install the bindings.
fn install<'js>(
    ctx: &Ctx<'js>,
    events: &Events,
    functions: Weak<Functions>,
    budget: Rc<LogBudget>,
) -> rquickjs::Result<()> {
    let numi = Object::new(ctx.clone())?;

    let sink = Rc::clone(events);
    let set_variable = move |ctx: Ctx<'js>, name: String, value: Value<'js>| {
        let value =
            convert::script_value(&value).map_err(|e| throw(&ctx, &format!("setVariable: {e}")))?;
        push(&sink, Event::SetVariable(name, value));
        rquickjs::Result::Ok(())
    };
    numi.set("setVariable", Function::new(ctx.clone(), set_variable)?)?;

    let sink = Rc::clone(events);
    let add_unit = move |ctx: Ctx<'js>, dict: Object<'js>| {
        let spec = convert::unit_spec(&dict).map_err(|e| throw(&ctx, &format!("addUnit: {e}")))?;
        push(&sink, Event::AddUnit(spec));
        rquickjs::Result::Ok(())
    };
    numi.set("addUnit", Function::new(ctx.clone(), add_unit)?)?;

    let sink = Rc::clone(events);
    let add_function = move |ctx: Ctx<'js>, dict: Object<'js>, function: Function<'js>| {
        if sink.borrow().is_none() {
            return Ok(());
        }
        let spec =
            convert::function_spec(&dict).map_err(|e| throw(&ctx, &format!("addFunction: {e}")))?;
        let functions = functions
            .upgrade()
            .ok_or_else(|| throw(&ctx, "addFunction: extensions are shutting down"))?;
        let mut functions = functions.borrow_mut();
        let index = u32::try_from(functions.len())
            .map_err(|_| throw(&ctx, "addFunction: too many functions"))?;
        functions.push(Persistent::save(&ctx, function));
        push(&sink, Event::AddFunction(spec, index));
        rquickjs::Result::Ok(())
    };
    numi.set("addFunction", Function::new(ctx.clone(), add_function)?)?;

    let sink = Rc::clone(events);
    let log = move |parts: Rest<Value<'js>>| append_log(&sink, &budget, parts.0);
    let globals = ctx.globals();
    globals.set("numi", numi)?;
    globals.set("log", Function::new(ctx.clone(), log)?)?;
    Ok(())
}

/// Joins the JavaScript log `parts` and adds the line to `events` within the shared `budget`.
///
/// # Errors
///
/// Propagates errors from converting a logged value to text.
fn append_log(events: &Events, budget: &LogBudget, parts: Vec<Value<'_>>) -> rquickjs::Result<()> {
    if events.borrow().is_none() {
        return Ok(());
    }
    let mut line = String::new();
    for (index, part) in parts.into_iter().enumerate() {
        if budget.remaining.get() == 0 {
            budget.append(events, None, false);
            return Ok(());
        }
        let text = part.get::<Coerced<String>>()?.0;
        if index != 0 {
            line.push(' ');
        }
        if line.len().saturating_add(text.len()) > budget.remaining.get() {
            budget.append(events, None, false);
            return Ok(());
        }
        line.push_str(&text);
    }
    budget.append(events, Some(line), false);
    Ok(())
}

/// Invokes the function selected by `request` in `ctx` using the worker's `functions`.
///
/// # Errors
///
/// Returns an error when the function is missing, throws, exceeds its deadline
/// or returns an invalid value.
fn invoke(ctx: &Ctx<'_>, functions: &Functions, request: &Call) -> Result<ScriptValue, String> {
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
    match function.call::<_, Value<'_>>((values,)) {
        Ok(result) => convert::script_value(&result).map_err(|e| format!("extension result: {e}")),
        Err(rquickjs::Error::Exception) => Err(exception_message(ctx, request.deadline)),
        Err(error) => Err(error.to_string()),
    }
}

/// Consumes the pending exception in `ctx` and returns its message while time
/// remains before `deadline`.
fn exception_message(ctx: &Ctx<'_>, deadline: Instant) -> String {
    let thrown = ctx.catch();
    if Instant::now() >= deadline {
        return TIMED_OUT.into();
    }
    match thrown
        .clone()
        .into_object()
        .and_then(Exception::from_object)
    {
        Some(exception) => exception.message().unwrap_or_else(|| "error".into()),
        None => coerce(thrown),
    }
}

#[cfg(test)]
mod tests {
    use super::line_in;

    /// Checks that native frames are skipped and the first script line is returned.
    #[test]
    fn finds_the_innermost_script_line() {
        let stack = "    at addUnit (native)\n    at <eval> (sub/a.js:7:3)\n";
        assert_eq!(line_in(stack), Some(7));
        assert_eq!(line_in("    at b.js:3:9\n"), Some(3));
        assert_eq!(line_in("    at f (native)\n"), None);
    }
}
