//! The calculations folder as other devices change it: a watcher on the
//! folder, a rescan a moment after it fires and once a minute besides, the
//! open calculation reloaded
//! when it changed elsewhere and has no unsaved edits, or left when it was
//! deleted there, and choosing another folder, or moving the calculations
//! into it, from Preferences.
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
use crate::library::{self, Changes, Library};
use crate::settings::Settings;

/// How long after the watcher fires the folder is read: sync tools write
/// in bursts.
const RESCAN_AFTER: Duration = Duration::from_millis(300);

/// How often the folder is read whether the watcher fired or not: a network
/// folder tells its watcher nothing of what other machines write.
const RESCAN_EVERY: Duration = Duration::from_secs(60);

impl Calculator {
    /// Watches the library's folder and reads it again every
    /// [`RESCAN_EVERY`], replacing any watch before.
    ///
    /// # Remarks
    ///
    /// Tests get the minutely reading only: GPUI's test scheduler panics
    /// when a task is woken from another thread, as the watcher's would be.
    pub(super) fn watch_library(&mut self, cx: &mut Context<'_, Self>) {
        self._watcher = None;
        self._watch_task = None;
        self._poll_task = Some(self.poll_library(cx));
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

    /// Returns the task that reads the folder again every [`RESCAN_EVERY`]
    /// until the calculator or its window is gone.
    fn poll_library(&self, cx: &mut Context<'_, Self>) -> Task<()> {
        let window = self.window;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RESCAN_EVERY).await;
                // shortcut: reads on the UI thread; background it if a big network folder stalls typing.
                if !cx.update(|cx| rescan_in(window, &this, cx)) {
                    break;
                }
            }
        })
    }

    /// Reads the folder again and follows what other devices changed, in
    /// `window`.
    pub(crate) fn rescan(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        let changes = library.rescan();
        if changes.is_empty() {
            return;
        }
        tracing::info!(?changes, "the calculations folder changed");
        let focused = window.focused(cx);
        self.follow_open_calculation(&changes, window, cx);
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
                self.open_last(window, cx);
                self.show_notice("Deleted in the calculations folder", cx);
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
        self.move_offer = old
            .filter(|old| !old.is_empty() && library.is_empty() && old.folder() != library.folder())
            .map(|old| old.folder().to_owned());
        self.switch_library(library, cx);
        Ok(())
    }

    /// Moves the calculations from the folder used before into the one in
    /// use now, as Preferences offers when the new one is empty. Returns
    /// how many moved.
    ///
    /// # Errors
    ///
    /// Says why when the open calculation can't be saved first, or when not
    /// every calculation moved; the offer then stays, to try again.
    pub(crate) fn move_calculations_here(
        &mut self,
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
        let source = Library::open(&old, &paths.state_dir);
        let count = source.ids().len();
        self._watcher = None;
        match source.move_into(&target) {
            Ok(library) => {
                self.move_offer = None;
                self.switch_library(library, cx);
                Ok(count)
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
        self.entries.clear();
        self.refresh_open_list(&[], cx);
        self.watch_library(cx);
        self.in_window(cx, Self::open_last);
    }

    /// Opens in `window` the calculation open last in the library. An empty
    /// library shows an empty calculation, written once the user types, so a
    /// new synced folder gets no file it didn't ask for. The footer says
    /// when none can be opened.
    pub(super) fn open_last(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        if library.is_empty() {
            self.show(None, "", window, cx);
            return;
        }
        match library.open_last("") {
            Ok((id, text)) => self.show(Some(id), &text, window, cx),
            Err(error) => {
                tracing::error!(%error, "couldn't open a calculation");
                self.show_notice("Couldn't open a calculation", cx);
            }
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
