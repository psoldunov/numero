//! What outlives a calculator's window: Linux closes the window to hide it
//! and builds a new calculator to show it again.

use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::{first_run_in, kept_in, library_in, text, type_document};
use crate::calculator::{Calculator, Sources, keep_language};
use crate::library::SAMPLE;

/// Sources kept under `dir`, with the extensions in its `extensions` folder.
fn with_extensions(dir: &Path) -> Sources {
    Sources {
        extensions: Some(dir.join("extensions")),
        ..kept_in(dir)
    }
}

/// Writes the extension that sets the variable `levy` to `value` under
/// `dir`.
fn write_levy(dir: &Path, value: u32) {
    let folder = dir.join("extensions");
    std::fs::create_dir_all(&folder).unwrap();
    let source = format!("numi.setVariable(\"levy\", {value});");
    std::fs::write(folder.join("levy.js"), source).unwrap();
}

/// Closes the window of `view`, dropping the calculator with it.
fn close(view: Entity<Calculator>, cx: &mut VisualTestContext) {
    drop(view);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}

/// The first result `view` shows.
fn first_result(view: &Entity<Calculator>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |calculator, _| calculator.rows[0].display.clone())
}

#[gpui::test]
fn the_systems_language_reaches_every_engine(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_levy(dir.path(), 7);
    library_in(dir.path())
        .create("5 Meter in cm\nlevy + 1")
        .unwrap();
    cx.update(gpui_component::init);
    cx.update(|cx| keep_language(Some("de_DE.UTF-8"), cx));

    let sources = with_extensions(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| {
        let calculator = Calculator::new(sources, window, cx);
        assert_eq!(calculator.rows[0].display, "500 cm", "before extensions");
        calculator
    });
    window.run_until_parked();

    view.read_with(window, |calculator, _| {
        assert_eq!(calculator.rows[0].display, "500 cm", "with extensions");
        assert_eq!(calculator.rows[1].display, "8");
    });
}

#[gpui::test]
fn extensions_load_once_per_run_and_off_the_ui_thread(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_levy(dir.path(), 7);
    library_in(dir.path()).create("levy + 1").unwrap();
    cx.update(gpui_component::init);

    let sources = with_extensions(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| {
        let calculator = Calculator::new(sources, window, cx);
        assert!(calculator.extension_log.is_empty(), "loading doesn't block");
        calculator
    });
    window.run_until_parked();
    assert_eq!(
        first_result(&view, window),
        "8",
        "evaluated again once loaded"
    );
    close(view, window);

    write_levy(dir.path(), 9);
    library_in(dir.path()).create("levy + 2").unwrap();
    let sources = with_extensions(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.run_until_parked();

    assert_eq!(
        first_result(&view, window),
        "8",
        "the scripts ran only once"
    );
    assert!(!view.read_with(window, |calculator, _| calculator.extension_log.is_empty()));
    type_document(&view, "levy + 2", window);
    assert_eq!(first_result(&view, window), "9");
}

#[gpui::test]
fn a_reopened_calculator_sees_what_changed_while_it_was_closed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(gpui_component::init);
    let sources = kept_in(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.run_until_parked();
    let id = view.read_with(window, |calculator, _| calculator.current.clone().unwrap());
    close(view, window);

    std::fs::write(
        dir.path().join("calculations").join(id.as_str()),
        "# Sample\nelsewhere",
    )
    .unwrap();
    let sources = kept_in(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.run_until_parked();

    assert_eq!(text(&view, window), "# Sample\nelsewhere");
}

#[gpui::test]
fn preferences_follow_a_reopened_calculator(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(gpui_component::init);
    let sources = kept_in(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.update(|_, cx| crate::settings_panel::open(cx));
    window.run_until_parked();
    assert_eq!(window.update(|_, cx| cx.windows().len()), 2);

    close(view, window);

    assert_eq!(
        cx.update(|cx| cx.windows().len()),
        0,
        "no Preferences is left on the closed calculator"
    );
    let sources = kept_in(dir.path());
    let (_view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.update(|_, cx| crate::settings_panel::open(cx));
    window.run_until_parked();
    assert_eq!(window.update(|_, cx| cx.windows().len()), 2);
}

#[gpui::test]
fn only_the_first_window_of_the_first_launch_shows_the_sample(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(gpui_component::init);
    let sources = first_run_in(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.run_until_parked();
    assert_eq!(text(&view, window), SAMPLE);
    close(view, window);

    let sources = first_run_in(dir.path());
    let (view, window) = cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
    window.run_until_parked();

    assert_eq!(text(&view, window), "");
}
