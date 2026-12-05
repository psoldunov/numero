//! The list of calculations as it is drawn, inside gpui-component's `Root`,
//! which its popover needs.

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use gpui_component::Root;

use super::{draw, kept_in, library_in};
use crate::calculator::{Calculator, Sources};

/// A calculator in a `Root` window, with the menus' shortcuts bound.
fn open_in_root(
    cx: &mut TestAppContext,
    sources: Sources,
) -> (Entity<Calculator>, &mut VisualTestContext) {
    cx.update(gpui_component::init);
    cx.update(crate::menus::init);
    let mut built = None;
    let (_, window) = cx.add_window_view(|window, cx| {
        let calculator = cx.new(|cx| Calculator::new(sources, window, cx));
        built = Some(calculator.clone());
        Root::new(calculator, window, cx)
    });
    window.run_until_parked();
    (built.unwrap(), window)
}

#[gpui::test]
fn the_list_shortcut_puts_the_keyboard_in_the_search_field(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open_in_root(cx, kept_in(dir.path()));
    draw(cx);

    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-l"
    } else {
        "ctrl-l"
    });
    cx.run_until_parked();
    draw(cx);
    cx.simulate_input("rent");
    cx.run_until_parked();

    let search = view.read_with(cx, |calculator, _| calculator.search.clone());
    assert_eq!(search.read_with(cx, |search, _| search.value()), "rent");
}

#[gpui::test]
fn only_the_rows_in_view_are_built(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut library = library_in(dir.path());
    for number in 0..200 {
        library.create(&format!("calculation {number}")).unwrap();
    }
    let (view, cx) = open_in_root(cx, kept_in(dir.path()));

    cx.update(|window, cx| {
        view.update(cx, |calculator, cx| {
            calculator.set_list_open(true, window, cx);
        });
    });
    cx.run_until_parked();
    draw(cx);
    draw(cx);

    assert!(cx.debug_bounds("calculation-row-0").is_some());
    assert!(cx.debug_bounds("calculation-row-199").is_none());
}
