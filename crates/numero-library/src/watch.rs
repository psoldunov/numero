//! Telling the app when the folder changes, so it can rescan.

use std::fmt;
use std::path::Path;

use notify::event::{AccessKind, AccessMode};
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};

use crate::id::CalculationId;

/// Watches a folder until dropped.
pub struct FolderWatcher {
    _watcher: RecommendedWatcher,
}

impl fmt::Debug for FolderWatcher {
    /// Writes the watcher type to the formatter.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FolderWatcher")
            .finish_non_exhaustive()
    }
}

/// Calls `on_change`, on a thread of the watcher's, whenever something
/// happens to a calculation's file directly in `folder`: FSEvents on macOS,
/// inotify on Linux. Hidden files, such as the library's own temporary
/// ones, and anything not `.txt` are passed over. Calls come in bursts;
/// debounce them, then call [`crate::Library::rescan`].
///
/// # Errors
/// Returns a description if the watcher cannot start or watch the folder.
pub fn watch(
    folder: &Path,
    on_change: impl Fn() + Send + 'static,
) -> Result<FolderWatcher, String> {
    let handler = move |result: notify::Result<Event>| match result {
        Ok(event) if touches_calculation(&event) => on_change(),
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "the calculations folder watcher failed"),
    };
    let config =
        Config::default().with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE);
    let mut watcher =
        RecommendedWatcher::new(handler, config).map_err(|error| failed(folder, &error))?;
    watcher
        .watch(folder, RecursiveMode::NonRecursive)
        .map_err(|error| failed(folder, &error))?;
    Ok(FolderWatcher { _watcher: watcher })
}

/// Returns whether the event signals a missed event or a calculation change.
fn touches_calculation(event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    if let EventKind::Access(kind) = event.kind
        && !matches!(kind, AccessKind::Close(AccessMode::Write))
    {
        return false;
    }
    event.paths.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(CalculationId::is_valid)
    })
}

/// Logs and returns a message for the folder and watcher error.
fn failed(folder: &Path, error: &notify::Error) -> String {
    let message = format!("couldn't watch {}: {error}", folder.display());
    tracing::warn!("{message}");
    message
}

#[cfg(test)]
mod tests {
    use notify::event::Flag;

    use super::*;

    #[test]
    fn pathless_overflow_requests_a_rescan() {
        let event = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert!(touches_calculation(&event));
    }

    #[test]
    fn read_open_and_close_without_write_do_not_request_a_rescan() {
        for kind in [
            AccessKind::Read,
            AccessKind::Open(AccessMode::Any),
            AccessKind::Close(AccessMode::Read),
        ] {
            let event = Event::new(EventKind::Access(kind)).add_path("Rent.txt".into());
            assert!(
                !touches_calculation(&event),
                "unexpected rescan for {kind:?}"
            );
        }
    }

    #[test]
    fn closing_a_calculation_after_writing_requests_a_rescan() {
        let event = Event::new(EventKind::Access(AccessKind::Close(AccessMode::Write)))
            .add_path("Rent.txt".into());
        assert!(touches_calculation(&event));
    }
}
