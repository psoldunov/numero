//! Numi-compatible JavaScript extensions: every `*.js` file under the
//! extensions folder runs once, at startup, in one shared JavaScript
//! context with a `numi` global (`setVariable`, `addUnit`, `addFunction`)
//! and a `log()` function, and drives the engine's extension hooks
//! (`docs/numi-spec.md` §12.8).
//!
//! Contract used by `numero-app` and `numero-cli`:
//! - [`extensions_dir`]: where the files live (the app's "Open extensions
//!   folder" button opens it).
//! - [`load`]: seeds `Default.js` when missing, runs every file into the
//!   engine and returns the log the Extensions tab shows.
//!
//! # Why QuickJS (`rquickjs`)
//!
//! The scripts are small and run once; what matters is startup cost and
//! the per-keystroke call path. QuickJS starts a runtime in well under a
//! millisecond, adds a few hundred KB, builds from C with the dev shell's
//! compiler on Linux and Xcode's on macOS, and has an interrupt handler,
//! which is what lets a runaway script be stopped rather than abandoned.
//! Boa is pure Rust but slower to start and to call into, and limits only
//! loop iterations and recursion, not time. Only the core intrinsics are loaded: no `std`/`os`
//! modules, so scripts get no file system or network.
//!
//! # Threading
//!
//! A QuickJS runtime is not `Send`, and engine functions must be `Send +
//! Sync`, so one dedicated thread owns the runtime ([`host`]). Each
//! extension function the engine calls sends a request to that thread and
//! waits for a bounded reply. A per-call deadline interrupts slow scripts,
//! and a shared deadline limits bursts of calls across functions. The thread
//! ends when the last engine holding one of its functions is dropped.
//! Call [`reset_evaluation_budget`] before each document evaluation.

mod convert;
mod files;
mod host;

use std::path::{Path, PathBuf};

use numero_engine::Engine;

pub use files::{DEFAULT_FILE, DEFAULT_SOURCE};
pub use host::reset_evaluation_budget;

use host::{Event, Host, Script};

/// The folder extensions load from: `<data dir>/numero/extensions`.
pub fn extensions_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("numero").join("extensions"))
}

/// What loading the extensions printed: "Extension path: …", "Loading
/// <file>", script `log()` output and "Error on line N: message".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadLog {
    pub lines: Vec<String>,
    diagnostics: Vec<String>,
    diagnostic_bytes: usize,
    diagnostics_truncated: bool,
}

impl LoadLog {
    /// Returns the original startup diagnostics in the order they were reported.
    pub fn errors(&self) -> impl Iterator<Item = &str> {
        self.diagnostics.iter().map(String::as_str)
    }

    /// Records `line` in the display log and diagnostic list within the byte limit.
    /// After overflow, emits a single notice.
    fn push_error(&mut self, line: String) {
        if self.diagnostics_truncated {
            return;
        }
        let bytes = self.diagnostic_bytes.saturating_add(line.len());
        let line = if bytes <= host::LOG_BYTES {
            self.diagnostic_bytes = bytes;
            line
        } else {
            self.diagnostics_truncated = true;
            "Error: startup diagnostics truncated".into()
        };
        self.diagnostics.push(line.clone());
        self.lines.push(line);
    }
}

/// Run every extension under `dir` into `engine`, creating `dir` and
/// seeding `Default.js` first when they are missing.
pub fn load(dir: &Path, engine: &mut Engine) -> LoadLog {
    let mut log = LoadLog::default();
    log.lines.push(format!("Extension path: {}", dir.display()));
    if let Err(error) = files::seed(dir) {
        log.push_error(format!("Error preparing {}: {error}", dir.display()));
    }
    let (found, errors) = files::scripts(dir);
    for error in errors {
        log.push_error(error);
    }
    if found.is_empty() {
        return log;
    }
    let scripts = found
        .into_iter()
        .map(|file| Script {
            source: std::fs::read_to_string(&file.path)
                .map_err(|e| format!("could not read {}: {e}", file.name)),
            name: file.name,
        })
        .collect();
    match host::start(scripts) {
        Ok(host) => apply(host, engine, &mut log),
        Err(error) => log.push_error(format!("Error: {error}")),
    }
    log
}

/// Applies `host` events to `engine` in order and appends their output to `log`.
fn apply(host: Host, engine: &mut Engine, log: &mut LoadLog) {
    for event in &host.events {
        let outcome = match event {
            Event::Log(line) => {
                log.lines.push(line.clone());
                Ok(())
            }
            Event::Error(line) => {
                log.push_error(line.clone());
                Ok(())
            }
            Event::SetVariable(name, value) => engine
                .set_global_variable(name, value.clone())
                .map_err(|e| format!("setVariable {name:?}: {e}")),
            Event::AddUnit(spec) => engine
                .add_unit(spec.clone())
                .map_err(|e| format!("addUnit {:?}: {e}", spec.id)),
            Event::AddFunction(spec, index) => {
                engine.add_function(spec.clone(), host.function(*index));
                Ok(())
            }
        };
        if let Err(message) = outcome {
            log.push_error(format!("Error: {message}"));
        }
    }
}
