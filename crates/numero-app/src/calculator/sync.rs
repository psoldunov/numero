//! The calculations folder as other devices change it: a watcher on the
//! folder, a rescan a moment after it fires, a listing off the UI thread
//! once a minute besides, applied when it differs from what the library
//! holds, the open calculation reloaded when it changed elsewhere and has no
//! unsaved edits, or left when it was deleted there, and choosing another
//! folder, or moving the calculations into it, from Preferences.
//!
//! An edit is never lost to sync: when the open calculation changed on
//! disk while it had unsaved edits, the library writes them to a
//! `… (conflict).txt` copy, which becomes the open calculation
//! (`calculations::write_now`).

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io};

use gpui::{AnyWindowHandle, App, Context, Task, WeakEntity, Window};

use super::Calculator;
use crate::library::{self, CalculationId, Changes, Library, Scan};
use crate::settings::Settings;

/// How long after the watcher fires the folder is read: sync tools write
/// in bursts.
const RESCAN_AFTER: Duration = Duration::from_millis(300);

/// How often the folder is listed whether the watcher fired or not: a
/// network folder tells its watcher nothing of what other machines write.
const RESCAN_EVERY: Duration = Duration::from_secs(60);

impl Calculator {
    /// Watches the library's folder and lists it again every
    /// [`RESCAN_EVERY`], replacing any watch before.
    ///
    /// # Remarks
    ///
    /// Tests get the minutely listing only: GPUI's test scheduler panics
    /// when a task is woken from another thread, as the watcher's would be.
    pub(super) fn watch_library(&mut self, cx: &mut Context<'_, Self>) {
        self._watcher = None;
        self._watch_task = None;
        self._poll_task = self.poll_library(cx);
        if cfg!(test) {
            return;
        }
        let Some(folder) = self
            .library
            .as_ref()
            .map(|library| library.folder().to_owned())
        else {
            return;
        };
        let (sender, receiver) = async_channel::bounded::<()>(1);
        match library::watch(&folder, move || {
            let _ = sender.try_send(());
        }) {
            Ok(watcher) => self._watcher = Some(watcher),
            Err(error) => {
                tracing::warn!(%error, folder = %folder.display(), "can't watch the calculations folder");
                return;
            }
        }
        let window = self.window;
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while receiver.recv().await.is_ok() {
                cx.background_executor().timer(RESCAN_AFTER).await;
                while receiver.try_recv().is_ok() {}
                if !cx.update(|cx| rescan_in(window, &this, cx)) {
                    break;
                }
            }
        }));
    }

    /// Returns the task that lists the library's folder every
    /// [`RESCAN_EVERY`], until the calculator or its window is gone, and
    /// applies a listing that differs from what the library holds. `None`
    /// when nothing is kept.
    ///
    /// # Remarks
    ///
    /// The listing runs on the background executor: on a network folder it
    /// may take seconds, which must not stop the typing. Applying it reads
    /// only the files that changed.
    fn poll_library(&self, cx: &mut Context<'_, Self>) -> Option<Task<()>> {
        let folder = self.calculations_folder()?;
        let window = self.window;
        Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RESCAN_EVERY).await;
                let Ok(before) = this.read_with(cx, |this, _| this.library_changes) else {
                    break;
                };
                let folder = folder.clone();
                let scanned = cx
                    .background_executor()
                    .spawn(async move { library::scan(&folder) })
                    .await;
                if !cx.update(|cx| follow_scan(window, &this, before, scanned, cx)) {
                    break;
                }
            }
        }))
    }

    /// Counts a write or delete of the calculation `id` by the app itself,
    /// which a listing under way may have missed, and keeps an armed delete
    /// of it in step with its file.
    pub(super) fn note_written(&mut self, id: &CalculationId) {
        self.library_changes += 1;
        if self.pending_delete.as_ref() == Some(id) {
            self.confirmed = self.text_on_disk(id);
        }
    }

    /// Reads the folder again and follows what other devices changed, in
    /// `window`.
    pub(crate) fn rescan(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        let changes = library.rescan();
        self.follow_changes(&changes, window, cx);
    }

    /// Does what [`Calculator::rescan`] does with `scan`, a listing of the
    /// folder already made.
    fn apply_scan(&mut self, scan: Scan, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        let changes = library.apply(scan);
        self.follow_changes(&changes, window, cx);
    }

    /// Follows in `window` the `changes` the library just found: disarms a
    /// delete of a changed file, follows the open calculation and the open
    /// list, and leaves the keyboard where it was.
    fn follow_changes(
        &mut self,
        changes: &Changes,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if changes.is_empty() {
            return;
        }
        self.library_changes += 1;
        tracing::info!(?changes, "the calculations folder changed");
        if self.pending_delete.as_ref().is_some_and(|armed| {
            changes.modified.contains(armed) || changes.removed.contains(armed)
        }) {
            self.pending_delete = None;
            cx.notify();
        }
        let focused = window.focused(cx);
        self.follow_open_calculation(changes, window, cx);
        if let Some(focused) = focused {
            focused.focus(window, cx);
        }
        self.refresh_open_list(&changes.modified, cx);
    }

    /// Follows what `changes` did to the open calculation, in `window`. With
    /// no unsaved edits it is reloaded when it changed elsewhere, and left
    /// for another when it was deleted there. Unsaved edits to a deleted one
    /// are written back; those to a changed one go to a conflict copy when
    /// they are saved.
    fn follow_open_calculation(
        &mut self,
        changes: &Changes,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(library), Some(current)) = (self.library.as_mut(), self.current.clone()) else {
            return;
        };
        let unsaved = self.revision != self.saved_revision;
        if changes.modified.contains(&current) && !unsaved {
            match library.load(&current) {
                Ok(text) => self.reload(&text, window, cx),
                Err(error) => {
                    tracing::error!(%error, ?current, "couldn't read the changed calculation");
                    self.show_notice("Couldn't read the changed calculation", cx);
                }
            }
        } else if changes.removed.contains(&current) {
            if unsaved {
                self.schedule_save(cx);
            } else {
                self.current = None;
                self.show_notice("Deleted in the calculations folder", cx);
                self.open_last(window, cx);
            }
        }
    }

    /// Shows `text`, changed elsewhere, in place of the open calculation's
    /// in `window`, keeping the caret where it was.
    fn reload(&mut self, text: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.text(cx) == text {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            let caret = editor.cursor_position();
            editor.set_value(text.to_owned(), window, cx);
            editor.set_cursor_position(caret, window, cx);
        });
        self.evaluate(cx);
        self.show_notice("Updated from the calculations folder", cx);
    }

    /// The folder the calculations are kept in, if they are kept.
    pub(crate) fn calculations_folder(&self) -> Option<PathBuf> {
        self.library
            .as_ref()
            .map(|library| library.folder().to_owned())
    }

    /// Keeps the calculations in `folder` from now on (the default one for
    /// `None`), and opens the one open last there. Nothing is moved; when
    /// the new folder is empty and the old one isn't, Preferences offers to.
    /// An offer already made stands while the folders chosen since stay
    /// empty.
    ///
    /// # Errors
    ///
    /// Says why, and keeps the folder in use, when there is no data folder,
    /// the new one can't be made or takes no files, the open calculation
    /// can't be saved first, or the choice can't be saved.
    pub(crate) fn set_calculations_dir(
        &mut self,
        folder: Option<PathBuf>,
        cx: &mut Context<'_, Self>,
    ) -> Result<(), String> {
        let Some(paths) = self.library_paths.clone() else {
            return Err("This system has no data folder to keep calculations in.".into());
        };
        let target = paths.folder(folder.as_deref());
        check_writable(&target)
            .map_err(|error| format!("Couldn't use {}: {error}", target.display()))?;
        if !self.save_now(cx) {
            return Err("Couldn't save the open calculation, so the folder is unchanged.".into());
        }
        let next = Settings {
            calculations_dir: folder,
            ..self.settings.clone()
        }
        .checked();
        self.save_settings(&next).map_err(|error| {
            format!("Couldn't save the settings, so the folder is unchanged: {error}")
        })?;
        let old = self.library.take();
        self.apply_settings(next, cx);
        let library = paths.open(self.settings.calculations_dir.as_deref());
        let left = old
            .filter(|old| !old.is_empty())
            .map(|old| old.folder().to_owned());
        self.move_offer = left
            .or_else(|| {
                self.move_offer
                    .take()
                    .filter(|from| !Library::open(from, &paths.state_dir).is_empty())
            })
            .filter(|from| library.is_empty() && from.as_path() != library.folder());
        self.switch_library(library, cx);
        Ok(())
    }

    /// Moves the calculations from the folder used before into the one in
    /// use now, as Preferences offers when the new one is empty. Returns
    /// how many moved: those the folder in use has gained.
    ///
    /// # Errors
    ///
    /// Says why when the open calculation can't be saved first, or when not
    /// every calculation moved; the offer then stays, to try again.
    pub(crate) fn move_calculations_here(
        &mut self,
        cx: &mut Context<'_, Self>,
    ) -> Result<usize, String> {
        self.move_calculations_with(Library::move_into, cx)
    }

    /// Does what [`Calculator::move_calculations_here`] does, moving with
    /// `move_into`: a test stands in for it to change the old folder under
    /// the move.
    ///
    /// # Errors
    ///
    /// Those of [`Calculator::move_calculations_here`].
    pub(super) fn move_calculations_with(
        &mut self,
        move_into: impl FnOnce(Library, &Path) -> io::Result<Library>,
        cx: &mut Context<'_, Self>,
    ) -> Result<usize, String> {
        let (Some(old), Some(paths)) = (self.move_offer.clone(), self.library_paths.clone()) else {
            return Ok(0);
        };
        if !self.save_now(cx) {
            return Err("Couldn't save the open calculation, so nothing was moved.".into());
        }
        let Some(target) = self.calculations_folder() else {
            return Ok(0);
        };
        let held = Library::open(&target, &paths.state_dir).ids().len();
        self._watcher = None;
        match move_into(Library::open(&old, &paths.state_dir), &target) {
            Ok(library) => {
                let moved = library.ids().len().saturating_sub(held);
                self.move_offer = None;
                self.switch_library(library, cx);
                Ok(moved)
            }
            Err(error) => {
                tracing::error!(%error, from = %old.display(), to = %target.display(), "couldn't move the calculations");
                self.switch_library(Library::open(&target, &paths.state_dir), cx);
                Err(format!("Couldn't move every calculation: {error}"))
            }
        }
    }

    /// Uses `library` from now on: opens its last calculation in the
    /// calculator's window and watches its folder. An open list is read
    /// again, since the new folder may name its files as the old one did.
    fn switch_library(&mut self, library: Library, cx: &mut Context<'_, Self>) {
        self.library = Some(library);
        self.current = None;
        self.pending_delete = None;
        self.entries.clear();
        self.refresh_open_list(&[], cx);
        self.watch_library(cx);
        self.in_window(cx, Self::open_last);
    }

    /// Opens in `window` what [`last_calculation`] finds in the library, and
    /// says in the footer when it could read none.
    pub(super) fn open_last(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        let (id, text, failure) = last_calculation(library, "");
        self.show(id, &text, window, cx);
        if let Some(failure) = failure {
            self.show_notice(failure, cx);
        }
    }
}

/// Returns the calculation open last in `library`, its text, and what the
/// footer should say. An empty library gives `blank` with no file, written
/// once the user types, so a new synced folder gets no file it didn't ask
/// for. One whose calculations can't be read gives no file either, and an
/// empty text, so that typing brings back nothing shown before.
pub(super) fn last_calculation(
    library: &mut Library,
    blank: &str,
) -> (Option<CalculationId>, String, Option<&'static str>) {
    if library.is_empty() {
        return (None, blank.to_owned(), None);
    }
    match library.open_last() {
        Ok((id, text)) => (Some(id), text, None),
        Err(error) => {
            tracing::error!(%error, "couldn't open a calculation");
            (None, String::new(), Some("Couldn't open a calculation"))
        }
    }
}

/// Has `calculator` read its folder again in `window`. Returns `false` when
/// either is gone.
fn rescan_in(window: AnyWindowHandle, calculator: &WeakEntity<Calculator>, cx: &mut App) -> bool {
    window
        .update(cx, |_, window, cx| {
            calculator.update(cx, |calculator, cx| calculator.rescan(window, cx))
        })
        .is_ok_and(|updated| updated.is_ok())
}

/// Has `calculator` apply `scanned`, a listing of its folder, in `window` if
/// it differs from what the library holds. A folder that couldn't be listed,
/// which is not an empty one, changes nothing; nor does a listing under way
/// while the calculator wrote to the folder or read changes from it, since
/// when its count of those was `before`: the next one is taken instead.
/// Returns `false` when either is gone.
pub(super) fn follow_scan(
    window: AnyWindowHandle,
    calculator: &WeakEntity<Calculator>,
    before: u64,
    scanned: io::Result<Scan>,
    cx: &mut App,
) -> bool {
    let Some(entity) = calculator.upgrade() else {
        return false;
    };
    let scan = match scanned {
        Ok(scan) => scan,
        Err(error) => {
            tracing::warn!(%error, "couldn't list the calculations");
            return true;
        }
    };
    let this = entity.read(cx);
    let current = this.library_changes == before;
    if !current
        || !this
            .library
            .as_ref()
            .is_some_and(|held| held.differs(&scan))
    {
        return true;
    }
    window
        .update(cx, |_, window, cx| {
            calculator.update(cx, |calculator, cx| calculator.apply_scan(scan, window, cx))
        })
        .is_ok_and(|updated| updated.is_ok())
}

/// Makes `folder` if need be and checks that it takes a new file, by making
/// one under a name nothing has yet and removing it again.
///
/// # Errors
///
/// The error of making the folder, or of writing or removing the file.
fn check_writable(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    tempfile::Builder::new()
        .prefix(".numero-probe-")
        .tempfile_in(folder)?
        .close()
}
