//! Pending-job execution within the host deadline.

use std::cell::Cell;
use std::time::Instant;

use rquickjs::Ctx;

/// Shared execution deadline and permanent quarantine for jobs left after a timeout.
#[derive(Default)]
pub(super) struct Execution {
    pub(super) end: Cell<Option<Instant>>,
    jobs_disabled: Cell<bool>,
}

/// Drains jobs after `result` in `ctx` within `execution`, reporting job errors only at startup.
///
/// # Errors
/// Preserves a synchronous failure; at startup, rethrows the first job failure after draining siblings.
pub(super) fn drain_jobs<T>(
    ctx: &Ctx<'_>,
    execution: &Execution,
    result: rquickjs::Result<T>,
    startup: bool,
) -> rquickjs::Result<T> {
    let thrown = result.is_err().then(|| ctx.catch());
    let mut first_error = None;
    while !execution.jobs_disabled.get() {
        match ctx.drain_jobs() {
            Ok(()) => break,
            Err(error) => {
                first_error.get_or_insert_with(|| error.into_value(ctx));
                if execution.end.get().is_some_and(|end| Instant::now() >= end) {
                    execution.jobs_disabled.set(true);
                    break;
                }
            }
        }
    }
    if let Some(thrown) = thrown {
        ctx.throw(thrown);
        return result;
    }
    if let Some(error) = first_error.filter(|_| startup) {
        return Err(match error {
            Ok(value) => ctx.throw(value),
            Err(error) => error,
        });
    }
    result
}
