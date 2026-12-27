//! What happens to the editor's text when it can't be saved, or when its
//! calculation is deleted.

use std::cell::Cell;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};

use super::{first_run_in, kept_in, library_in, open, text, type_document, with_view};
use crate::app::quit_once_saved;
use crate::calculator::{Calculator, Zoom};
use crate::library::SAMPLE;
use crate::menus::CloseWindow;

/// Makes the folder at `path` refuse new files, or take them again as
/// `writable` says.
pub(super) fn set_writable(path: &Path, writable: bool) {
    let mode = if writable { 0o755 } else { 0o555 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// What the footer of `view` says, or nothing.
pub(super) fn notice(view: &gpui::Entity<Calculator>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |calculator, _| {
        calculator
            .notice
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    })
}

#[gpui::test]
fn a_failed_save_keeps_the_edits_on_screen_and_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calculations");
    let (view, cx) = open(cx, kept_in(dir.path()));
    let first = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    with_view(&view, cx, Calculator::new_calculation);
    let second = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    type_document(&view, "mine", cx);
    set_writable(&folder, false);

    with_view(&view, cx, Calculator::new_calculation);
    assert_eq!(text(&view, cx), "mine", "New keeps the edits");
    assert!(notice(&view, cx).contains("Couldn't save"));

    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_calculation(&first, window, cx);
    });
    assert_eq!(text(&view, cx), "mine", "opening another keeps the edits");

    let switched = view.update(cx, |calculator, cx| {
        calculator.set_calculations_dir(Some(dir.path().join("other")), cx)
    });
    cx.run_until_parked();
    assert!(switched.is_err(), "the folder isn't changed");
    assert_eq!(text(&view, cx), "mine");
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.current.as_ref(), Some(&second));
        assert_eq!(calculator.calculations_folder(), Some(folder.clone()));
    });

    set_writable(&folder, true);
    with_view(&view, cx, Calculator::new_calculation);
    assert_eq!(library_in(dir.path()).load(&second).unwrap(), "mine");
}

#[gpui::test]
fn a_window_stays_open_while_its_calculation_cannot_be_saved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calculations");
    let (view, cx) = open(cx, kept_in(dir.path()));
    cx.update(|window, cx| {
        crate::menus::init(cx);
        window.activate_window();
    });
    type_document(&view, "mine", cx);
    set_writable(&folder, false);

    assert!(!cx.simulate_close(), "the platform's close is refused");
    cx.dispatch_action(CloseWindow);
    cx.run_until_parked();
    assert_eq!(cx.cx.update(|cx| cx.windows().len()), 1);

    set_writable(&folder, true);
    assert!(cx.simulate_close());
    cx.dispatch_action(CloseWindow);
    cx.run_until_parked();
    assert_eq!(cx.cx.update(|cx| cx.windows().len()), 0);
}

#[gpui::test]
fn deleting_the_open_calculation_discards_its_unsaved_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    type_document(&view, "secret", cx);

    with_view(&view, cx, |calculator, window, cx| {
        calculator.delete_pressed(&id, window, cx);
        calculator.delete_pressed(&id, window, cx);
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    let texts: Vec<String> = library_in(dir.path())
        .entries()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    assert!(texts.is_empty(), "no file nobody asked for: {texts:?}");
    assert_eq!(text(&view, cx), "");
}

#[gpui::test]
fn a_calculation_that_cannot_be_deleted_is_said_in_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calculations");
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    set_writable(&folder, false);

    with_view(&view, cx, |calculator, window, cx| {
        calculator.delete_pressed(&id, window, cx);
        calculator.delete_pressed(&id, window, cx);
    });
    set_writable(&folder, true);

    assert_eq!(notice(&view, cx), "Couldn't delete the calculation");
}

#[gpui::test]
fn a_calculation_that_cannot_be_opened_is_said_in_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let first = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    with_view(&view, cx, Calculator::new_calculation);
    std::fs::write(dir.path().join("calculations").join(first.as_str()), [0xff]).unwrap();

    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_calculation(&first, window, cx);
    });

    assert_eq!(notice(&view, cx), "Couldn't open the calculation");
}

#[gpui::test]
fn quitting_waits_for_a_save_that_works(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calculations");
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = view.read_with(cx, |calculator, _| calculator.current.clone().unwrap());
    type_document(&view, "mine", cx);
    let ended = Rc::new(Cell::new(false));
    let quit = |ended: Rc<Cell<bool>>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| quit_once_saved(move |_| ended.set(true), cx));
    };

    set_writable(&folder, false);
    quit(ended.clone(), cx);
    assert!(!ended.get(), "the edits would be lost");
    assert_eq!(
        notice(&view, cx),
        "Couldn't save: your edits are still here"
    );

    set_writable(&folder, true);
    quit(ended.clone(), cx);
    assert!(ended.get());
    assert_eq!(library_in(dir.path()).load(&id).unwrap(), "mine");
}

#[gpui::test]
fn an_empty_folder_shows_the_sample_and_gets_no_file_until_typing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, first_run_in(dir.path()));

    assert_eq!(text(&view, cx), SAMPLE);
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.current.clone()),
        None
    );
    assert!(library_in(dir.path()).is_empty());

    type_document(&view, "1 + 1", cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert_eq!(library_in(dir.path()).ids().len(), 1);
}

#[gpui::test]
fn a_settings_save_that_fails_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("numero/settings.json")).unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| calculator.zoom(Zoom::In, cx));

    assert_eq!(notice(&view, cx), "Couldn't save the settings");
}
