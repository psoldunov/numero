//! Keeping calculations: the open one saved a moment after each edit and
//! again on quitting, and the list's add, open, search and delete.

use std::time::Duration;

use gpui::{Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};

use super::Calculator;
use crate::library::{CalculationId, Entry, Library, Saved};

/// How long after the last edit the calculation is saved.
const SAVE_AFTER: Duration = Duration::from_millis(500);

impl Calculator {
    /// Saves the open calculation a moment from now. Replacing the pending
    /// task drops, and so cancels, the one before.
    pub(super) fn schedule_save(&mut self, cx: &mut Context<'_, Self>) {
        if self.library.is_none() {
            return;
        }
        self._save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.write_now(cx));
        }));
    }

    /// Saves the open calculation at once, if it changed since its last
    /// save: before quitting, switching to another, or `system` closing the
    /// window to hide it. Returns `false` when it couldn't be written: the
    /// caller then keeps it on screen.
    pub(crate) fn save_now(&mut self, cx: &mut Context<'_, Self>) -> bool {
        self._save = None;
        self.write_now(cx)
    }

    /// Writes the open calculation if it has unsaved edits. A calculation
    /// shown before it had a file gets one now. When the file changed on
    /// disk meanwhile, the library keeps that version and writes the edits
    /// to a conflict copy, which becomes the open calculation. Returns
    /// `false`, and says so in the footer, when the write failed. With
    /// nothing kept on disk there is nothing to fail.
    fn write_now(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.revision == self.saved_revision {
            return true;
        }
        let text = self.text(cx);
        let current = self.current.clone();
        let Some(library) = self.library.as_mut() else {
            return true;
        };
        let written = match &current {
            Some(id) => library.save(id, &text),
            None => library.create(&text).map(|id| {
                self.current = Some(id);
                Saved::Written
            }),
        };
        match written {
            Ok(saved) => {
                self.saved_revision = self.revision;
                if let Saved::Conflict { copy } = saved {
                    self.follow_conflict_copy(copy, cx);
                }
                true
            }
            Err(error) => {
                tracing::error!(%error, id = ?current, "couldn't save the calculation");
                self.show_notice("Couldn't save: your edits are still here", cx);
                false
            }
        }
    }

    /// Makes `copy`, where the library put edits that clashed with a change
    /// made elsewhere, the open calculation, and says so.
    fn follow_conflict_copy(&mut self, copy: CalculationId, cx: &mut Context<'_, Self>) {
        tracing::warn!(
            id = ?self.current,
            ?copy,
            "the calculation changed elsewhere; kept the edits in a copy"
        );
        self.show_notice(
            format!("Changed elsewhere: your edits are in “{}”", copy.stem()),
            cx,
        );
        self.current = Some(copy);
        self.refresh_open_list(cx);
    }

    /// Shows `text` as the open calculation, kept in the file `id`, in
    /// `window`. The edits of the one shown before are forgotten: save them
    /// first.
    pub(super) fn show(
        &mut self,
        id: Option<CalculationId>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self._save = None;
        self.current = id;
        self.revision = 0;
        self.saved_revision = 0;
        self.editor.update(cx, |editor, cx| {
            editor.set_value(text.to_owned(), window, cx);
            editor.focus(window, cx);
        });
        self.evaluate(cx);
    }

    /// Adds an empty calculation and opens it in `window`.
    pub(crate) fn new_calculation(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.open_new_with("", window, cx);
    }

    /// Adds a calculation holding `text` and opens it in `window`: New,
    /// Import, the samples and the syntax guide. Does nothing when the open
    /// one can't be saved.
    pub(crate) fn open_new_with(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.save_now(cx) {
            return;
        }
        let Some(library) = self.library.as_mut() else {
            self.show(None, text, window, cx);
            return;
        };
        match library.create(text) {
            Ok(id) => self.show(Some(id), text, window, cx),
            Err(error) => {
                tracing::error!(%error, "couldn't add a calculation");
                self.show_notice("Couldn't add a calculation", cx);
            }
        }
    }

    /// Opens the calculation `id` in `window`, after saving the one open
    /// now, which stays open when that fails.
    pub(crate) fn open_calculation(
        &mut self,
        id: &CalculationId,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.current.as_ref() == Some(id) || !self.save_now(cx) {
            return;
        }
        let Some(library) = self.library.as_mut() else {
            return;
        };
        match library.load(id) {
            Ok(text) => {
                library.set_last_open(id);
                self.show(Some(id.clone()), &text, window, cx);
            }
            Err(error) => tracing::error!(%error, ?id, "couldn't open the calculation"),
        }
    }

    /// Asks before deleting `id`: the first press arms the delete, the
    /// second one carries it out in `window`.
    pub(crate) fn delete_pressed(
        &mut self,
        id: &CalculationId,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.pending_delete.as_ref() == Some(id) {
            self.pending_delete = None;
            self.delete_calculation(id, window, cx);
        } else {
            self.pending_delete = Some(id.clone());
            cx.notify();
        }
    }

    /// Deletes `id`. Deleting the open calculation drops its unsaved edits
    /// with it and opens in `window` the newest one left, or a new empty
    /// one.
    fn delete_calculation(
        &mut self,
        id: &CalculationId,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(library) = self.library.as_mut() else {
            return;
        };
        if let Err(error) = library.delete(id) {
            tracing::error!(%error, ?id, "couldn't delete the calculation");
            return;
        }
        if self.current.as_ref() == Some(id) {
            self._save = None;
            self.saved_revision = self.revision;
            self.current = None;
            let next = library.entries().into_iter().next();
            match next {
                Some(entry) => {
                    library.set_last_open(&entry.id);
                    self.show(Some(entry.id), &entry.text, window, cx);
                }
                None => self.new_calculation(window, cx),
            }
        }
        self.refresh_open_list(cx);
    }

    /// Opens or closes the list of calculations, as `open` says. Opening
    /// reads them afresh and gives the search field in `window` the
    /// keyboard; closing gives it back to the editor.
    pub(crate) fn set_list_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.list_open = open;
        self.pending_delete = None;
        if open {
            self.search.update(cx, |search, cx| {
                search.set_value("", window, cx);
                search.focus(window, cx);
            });
            self.refresh_entries(cx);
        } else {
            self.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    /// Reads the list again if it is open; a closed one is read when it
    /// opens.
    pub(super) fn refresh_open_list(&mut self, cx: &mut Context<'_, Self>) {
        if self.list_open {
            self.refresh_entries(cx);
        }
    }

    /// Reads the list of calculations, with the open one as it stands in
    /// the editor rather than as last saved.
    pub(crate) fn refresh_entries(&mut self, cx: &mut Context<'_, Self>) {
        let live = self.text(cx);
        let entries = self.library.as_ref().map(Library::entries);
        self.entries = entries
            .unwrap_or_default()
            .into_iter()
            .map(|entry| {
                if self.current.as_ref() == Some(&entry.id) {
                    Entry {
                        title: crate::library::title(&live),
                        text: live.clone(),
                        ..entry
                    }
                } else {
                    entry
                }
            })
            .collect();
        self.filter_entries(cx);
    }

    /// Notes which calculations the search lets through, so drawing the
    /// list searches nothing.
    fn filter_entries(&mut self, cx: &mut Context<'_, Self>) {
        let query = self.search.read(cx).value();
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.matches(&query))
            .map(|(index, _)| index)
            .collect();
        cx.notify();
    }

    /// How many calculations the search lets through.
    pub(crate) fn visible_count(&self) -> usize {
        self.matches.len()
    }

    /// The calculation at `position` among those the search lets through.
    pub(crate) fn visible_entry(&self, position: usize) -> Option<&Entry> {
        self.entries.get(*self.matches.get(position)?)
    }

    /// Follows the search field's `event`: typing filters the list, and
    /// Enter opens the first match in `window`.
    pub(super) fn on_search_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.pending_delete = None;
                self.filter_entries(cx);
            }
            InputEvent::PressEnter { .. } => {
                if let Some(first) = self.visible_entry(0).map(|entry| entry.id.clone()) {
                    self.open_calculation(&first, window, cx);
                    self.set_list_open(false, window, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }
}
