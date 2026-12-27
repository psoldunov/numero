//! All calculations: a popover under the title bar's list button, with a
//! search field on top and the calculations below, newest first, each by
//! its first line. Typing filters them; a click or Enter opens one. The
//! trash on a row asks once, then deletes.

use std::ops::Range;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, App, Context, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ListSizingBehavior, MouseButton, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px, uniform_list,
};
use gpui_component::input::Input;
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::calculator::Calculator;
use crate::library::Entry;
use crate::widgets::corner_button;
use gpui::assets::IconName as Glyph;

/// Numi's list panel is 230 px wide (`docs/numi-spec-ui.md` §5.1).
const WIDTH: f32 = 230.;
/// The open calculation's mark.
const MARK_SIZE: f32 = 6.;
const LIST_HEIGHT: f32 = 260.;

/// The list button and its popover, as `calculator` stands. The popover
/// gives the keyboard to the search field when it opens.
pub(crate) fn popover(calculator: &Calculator, cx: &Context<'_, Calculator>) -> impl IntoElement {
    let this = cx.entity();
    let toggled = this.clone();
    Popover::new("calculations")
        .anchor(Anchor::TopRight)
        .open(calculator.list_open)
        .track_focus(&calculator.search.focus_handle(cx))
        .on_open_change(move |open, window, cx| {
            toggled.update(cx, |calculator, cx| {
                calculator.set_list_open(*open, window, cx)
            });
        })
        .trigger(corner_button(
            "calculations",
            Glyph::Menu,
            "All calculations",
            cx,
        ))
        .content(move |_, _, cx| content(&this, cx))
}

/// What the popover of `this` calculator holds: the search field and the
/// calculations it lets through, of which only those in view are built.
fn content(this: &Entity<Calculator>, cx: &mut App) -> Div {
    let calculator = this.read(cx);
    let count = calculator.visible_count();
    let none_at_all = calculator.entries.is_empty();
    let search = calculator.search.clone();
    let list = if count == 0 {
        div()
            .px_2()
            .py_1()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(if none_at_all {
                "All your calculations will appear here"
            } else {
                "No calculations match"
            })
            .into_any_element()
    } else {
        let this = this.clone();
        uniform_list("calculations-list", count, move |positions, _, cx| {
            rows(&this, positions, cx)
        })
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .max_h(px(LIST_HEIGHT))
        .into_any_element()
    };
    v_flex()
        .w(px(WIDTH))
        .gap_2()
        .child(
            Input::new(&search).small().rounded_full().prefix(
                Icon::new(IconName::Search)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            ),
        )
        .child(list)
}

/// The rows of `this` calculator's list at `positions` among the
/// calculations the search lets through.
fn rows(this: &Entity<Calculator>, positions: Range<usize>, cx: &App) -> Vec<Div> {
    let calculator = this.read(cx);
    let mark = calculator.palette.selected_mark;
    positions
        .filter_map(|position| {
            let entry = calculator.visible_entry(position)?;
            let selected = calculator.current.as_ref() == Some(&entry.id);
            let arming = calculator.pending_delete.as_ref() == Some(&entry.id);
            let row = row(this, position, entry, selected.then_some(mark), arming, cx);
            Some(
                div()
                    .w_full()
                    .pb_0p5()
                    .debug_selector(move || format!("calculation-row-{position}"))
                    .child(row),
            )
        })
        .collect()
}

/// The row of `entry`, the `ix`th shown: its first line, `mark` when it is
/// the open one, and the trash, which asks once while `arming` is false and
/// deletes on the next press. A click opens it. The mark's space stays for
/// the others, so every label starts in one place, and a press on the trash
/// stays with the trash.
fn row(
    this: &Entity<Calculator>,
    ix: usize,
    entry: &Entry,
    mark: Option<gpui::Hsla>,
    arming: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let group = format!("calculation-{ix}");
    let (hover, muted, danger) = (theme.secondary_hover, theme.muted_foreground, theme.danger);
    let opening = this.clone();
    let deleting = this.clone();
    let (open_id, delete_id) = (entry.id.clone(), entry.id.clone());
    let label = entry.title.clone().unwrap_or_else(|| "Empty".to_owned());
    h_flex()
        .id(("calculation", ix))
        .group(group.clone())
        .gap_2()
        .px_2()
        .py_1()
        .rounded(px(6.))
        .text_sm()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, window, cx| {
            opening.update(cx, |calculator, cx| {
                calculator.open_calculation(&open_id, window, cx);
                calculator.set_list_open(false, window, cx);
            });
        })
        .child(
            div()
                .flex_none()
                .size(px(MARK_SIZE))
                .rounded_full()
                .when_some(mark, |dot, mark| dot.bg(mark)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(entry.title.is_none(), |label| label.text_color(muted))
                .child(label),
        )
        .child(
            div()
                .id(("delete", ix))
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded(px(4.))
                .text_xs()
                .text_color(if arming { danger } else { muted })
                .when(!arming, |trash| {
                    trash
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                })
                .hover(move |style| style.text_color(danger))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    deleting.update(cx, |calculator, cx| {
                        calculator.delete_pressed(&delete_id, window, cx);
                    });
                })
                .when(arming, |trash| trash.child("Delete?"))
                .child(Icon::new(Glyph::Trash).xsmall()),
        )
}
