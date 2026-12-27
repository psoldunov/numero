//! The Edit menu's own commands (`docs/numi-spec.md` §12.3): Copy Result,
//! Copy All, Delete All and Surround with Parentheses. Each edit goes
//! through the editor as typing would, so it can be undone and the
//! calculation is evaluated and saved as after any edit.

use std::ops::Range;

use gpui::{App, ClipboardItem, Context, EntityInputHandler as _, Focusable as _, Window};
use gpui_component::input::RopeExt as _;

use super::{Calculator, surround};
use crate::export;

impl Calculator {
    /// The line the caret is on.
    pub(crate) fn caret_line(&self, cx: &App) -> usize {
        self.editor.read(cx).cursor_position().line as usize
    }

    /// Copies the result of the caret's line, if it has one.
    pub(crate) fn copy_result_at_caret(&mut self, cx: &mut Context<'_, Self>) {
        let line = self.caret_line(cx);
        self.copy_result(line, cx);
    }

    /// Copies the selected lines, or all of them, each with its result, or
    /// as typed while results are paused, which the footer says.
    pub(crate) fn copy_all(&mut self, cx: &mut Context<'_, Self>) {
        let selection = self.editor.read(cx).selected_range();
        let text = export::copy_all(&self.text(cx), &self.results, selection);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let notice = if self.results_paused() {
            "Copied without results"
        } else {
            "Copied with results"
        };
        self.show_notice(notice, cx);
    }

    /// Empties the open calculation, as one edit that can be undone. Does
    /// nothing unless the editor has the keyboard in `window`, the window in
    /// front: the shortcut reaches the whole app.
    pub(crate) fn delete_all(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if !self.is_editing(window, cx) {
            return;
        }
        let end = self.text(cx).len();
        self.replace_range(0..end, "", window, cx);
    }

    /// Whether the editor has the keyboard in `window` and that window is
    /// in front.
    fn is_editing(&self, window: &Window, cx: &App) -> bool {
        window.is_window_active() && self.editor.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Offers Delete All in the menu bar only while it would act, as
    /// `window` stands.
    pub(super) fn offer_delete_all(&self, window: &Window, cx: &mut App) {
        crate::menus::offer_delete_all(self.is_editing(window, cx), cx);
    }

    /// Wraps the selection, or the caret line's expression, in parentheses.
    /// While results are paused nothing marks the expression, so only a
    /// selection is wrapped, which the footer says. Like Delete All, does
    /// nothing unless the editor has the keyboard in `window`, the window in
    /// front.
    pub(crate) fn surround_with_parentheses(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.is_editing(window, cx) {
            return;
        }
        let text = self.text(cx);
        let selection = self.editor.read(cx).selected_range();
        if selection.is_empty() && self.results_paused() {
            self.show_notice("Results paused: select what to surround", cx);
            return;
        }
        let Some(range) = surround::target(&text, selection, &self.results) else {
            return;
        };
        let wrapped = surround::wrapped(&text, &range);
        self.replace_range(range, &wrapped, window, cx);
    }

    /// Replaces the bytes `range` of the editor's text with `replacement`.
    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.text();
            let utf16 =
                text.offset_to_offset_utf16(range.start)..text.offset_to_offset_utf16(range.end);
            editor.replace_text_in_range(Some(utf16), replacement, window, cx);
            editor.focus(window, cx);
        });
    }
}
