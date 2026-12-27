//! The results column: each line's value, right-aligned and level with the
//! line, in the theme's result green. Under the pointer a result sits on a
//! green pill (`docs/numi-spec-ui.md` §4.2); a click copies it, and the
//! footer says so.
//!
//! The column is laid out with line 0 at its top and as tall as the
//! document; `FollowEditorScroll` moves it with the editor and says which
//! lines are in view.

use std::ops::Range;

use gpui::{
    ClickEvent, Context, Div, InteractiveElement as _, ParentElement as _, Pixels, SharedString,
    Stateful, StatefulInteractiveElement as _, StyleRefinement, Styled as _, div, px,
};
use gpui_component::ActiveTheme as _;

use crate::calculator::Calculator;
use crate::document::ResultRow;
use crate::theme::Palette;

/// Returns `style` as the green pill under the pointer, a result's and the
/// grand total's, in `palette`'s colours.
pub(crate) fn hovered_pill(style: StyleRefinement, palette: Palette) -> StyleRefinement {
    style
        .bg(palette.result_hover)
        .text_color(palette.result_hover_text)
}

/// Returns `style` as that pill while it is pressed, in `palette`'s colours.
/// The text colour is set again: GPUI drops the hover style once the pointer
/// leaves a pill still held down.
pub(crate) fn pressed_pill(style: StyleRefinement, palette: Palette) -> StyleRefinement {
    style
        .bg(palette.result_pressed)
        .text_color(palette.result_hover_text)
}

/// The column for `calculator`'s current results, as tall as the document,
/// of which only the results of the lines in `visible` are built. A hover
/// held by a result that isn't built is dropped once this frame is drawn.
pub(crate) fn column(
    calculator: &Calculator,
    visible: Range<usize>,
    line_height: Pixels,
    cx: &mut Context<'_, Calculator>,
) -> Div {
    let lines = calculator.results.len().max(1);
    let first = calculator
        .rows
        .partition_point(|row| row.line < visible.start);
    drop_unseen_hover(calculator, &visible, cx);
    div()
        .relative()
        .w_full()
        .flex_shrink_0()
        .h(line_height * lines as f32)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(calculator.text_size())
        .line_height(line_height)
        .children(
            calculator.rows[first..]
                .iter()
                .take_while(|row| row.line < visible.end)
                .map(|row| cell(calculator, row, line_height, cx)),
        )
}

/// Drops the hover of a result of `calculator` that has no row among the
/// lines in `visible`: with no element left, nothing else would say the
/// pointer left it.
///
/// # Remarks
///
/// Deferred through `cx`, since a change made while the frame is drawn asks
/// for no new frame.
fn drop_unseen_hover(
    calculator: &Calculator,
    visible: &Range<usize>,
    cx: &mut Context<'_, Calculator>,
) {
    let Some(line) = calculator.hovered_result else {
        return;
    };
    let built = visible.contains(&line)
        && calculator
            .rows
            .binary_search_by_key(&line, |row| row.line)
            .is_ok();
    if !built {
        let this = cx.entity();
        cx.defer(move |cx| this.update(cx, |this, cx| this.hover_result(line, false, cx)));
    }
}

/// The result of `row`, drawn `line_height` tall and level with its line, in
/// `calculator`'s colours. Returns the element, whose hover and click
/// listeners are made with `cx`.
fn cell(
    calculator: &Calculator,
    row: &ResultRow,
    line_height: Pixels,
    cx: &mut Context<'_, Calculator>,
) -> Stateful<Div> {
    let palette = calculator.palette;
    let line = row.line;
    let label: SharedString = row.display.clone().into();
    div()
        .id(("result", line))
        .debug_selector(move || format!("result-{line}"))
        .absolute()
        .top(line_height * line as f32)
        .right_0()
        .max_w_full()
        .h(line_height)
        .flex()
        .items_center()
        .px(px(6.))
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(palette.result)
        .hover(move |style| hovered_pill(style, palette))
        .active(move |style| pressed_pill(style, palette))
        .on_hover(
            cx.listener(move |this, hovered: &bool, _, cx| this.hover_result(line, *hovered, cx)),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy_result(line, cx)))
        .child(div().truncate().child(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pressed_pill_keeps_the_hovered_text_colour() {
        for palette in [Palette::light(), Palette::night()] {
            let style = pressed_pill(StyleRefinement::default(), palette);
            assert_eq!(style.text.color, Some(palette.result_hover_text));
        }
    }
}
