//! The calculations folder as other devices change it, and choosing
//! another folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};

use super::saving::set_writable;
use super::{kept_in, library_in, open, text, type_document, with_view};
use crate::calculator::Calculator;
use crate::library::CalculationId;
use crate::settings::SettingsFile;

/// Returns the id of the calculation open in `view`, read through `cx`.
///
/// # Panics
///
/// When none is open.
fn current(view: &Entity<Calculator>, cx: &mut VisualTestContext) -> CalculationId {
    view.read_with(cx, |calculator, _| calculator.current.clone().unwrap())
}

/// Returns the path of the file of calculation `id` kept under `dir`.
fn path_of(dir: &Path, id: &CalculationId) -> PathBuf {
    dir.join("calculations").join(id.as_str())
}

/// Has the calculator of `view` rescan its folder, in the window of `cx`.
fn rescan(view: &Entity<Calculator>, cx: &mut VisualTestContext) {
    with_view(view, cx, Calculator::rescan);
}

/// Lets the debounced save run.
fn let_save(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
}

#[gpui::test]
fn calculations_are_plain_text_files_named_by_their_first_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    let id = current(&view, cx);
    assert_eq!(id.as_str(), "Sample.txt");
    type_document(&view, "# Sample\n2 + 2", cx);
    let_save(cx);
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &id)).unwrap(),
        "# Sample\n2 + 2"
    );
}

#[gpui::test]
fn a_change_from_another_device_shows_when_nothing_is_unsaved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = current(&view, cx);

    std::fs::write(path_of(dir.path(), &id), "# Sample\n40 + 2").unwrap();
    rescan(&view, cx);

    assert_eq!(text(&view, cx), "# Sample\n40 + 2");
    let rows = view.read_with(cx, |calculator, _| calculator.rows.clone());
    assert_eq!(rows[0].display, "42");
}

/// The edits stay on screen through the rescan; saving then puts them in a
/// conflict copy.
#[gpui::test]
fn unsaved_edits_go_to_a_conflict_copy_instead_of_over_a_synced_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = current(&view, cx);

    type_document(&view, "# Sample\nmine", cx);
    std::fs::write(path_of(dir.path(), &id), "# Sample\ntheirs").unwrap();
    rescan(&view, cx);
    assert_eq!(text(&view, cx), "# Sample\nmine");

    let_save(cx);

    let copy = current(&view, cx);
    assert_ne!(copy, id);
    assert!(copy.as_str().contains("(conflict)"), "{copy}");
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &id)).unwrap(),
        "# Sample\ntheirs"
    );
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &copy)).unwrap(),
        "# Sample\nmine"
    );
    assert_eq!(text(&view, cx), "# Sample\nmine");
}

#[gpui::test]
fn a_calculation_added_elsewhere_joins_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    std::fs::write(dir.path().join("calculations/Rent.txt"), "# Rent\n1200").unwrap();
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
        calculator.rescan(window, cx);
    });

    let titles: Vec<_> = view.read_with(cx, |calculator, _| {
        calculator
            .entries
            .iter()
            .map(|entry| entry.title.clone())
            .collect()
    });
    assert!(titles.contains(&Some("# Rent".to_owned())), "{titles:?}");
}

#[gpui::test]
fn another_folder_starts_empty_and_offers_to_move_the_calculations(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("Dropbox/Numero");
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });
    assert_eq!(text(&view, cx), "");
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.calculations_folder(), Some(synced.clone()));
        assert_eq!(calculator.move_offer, Some(dir.path().join("calculations")));
    });
    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().calculations_dir,
        Some(synced.clone())
    );

    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();

    assert_eq!(moved, Ok(1));
    assert!(synced.join("Sample.txt").exists());
    assert!(library_in(dir.path()).is_empty());
    assert!(text(&view, cx).starts_with("# Sample"));
}

/// Starts a second calculation holding `text` and saves it, so it is the
/// open one. Returns the first calculation's id and the second's.
fn two_calculations(
    view: &Entity<Calculator>,
    text: &str,
    cx: &mut VisualTestContext,
) -> (CalculationId, CalculationId) {
    let first = current(view, cx);
    with_view(view, cx, Calculator::new_calculation);
    type_document(view, text, cx);
    let_save(cx);
    (first, current(view, cx))
}

#[gpui::test]
fn a_saved_calculation_deleted_elsewhere_stays_deleted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "gone", cx);

    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert!(!path_of(dir.path(), &second).exists());
    assert_eq!(current(&view, cx), first);
    assert!(text(&view, cx).starts_with("# Sample"));
}

#[gpui::test]
fn an_unsaved_calculation_deleted_elsewhere_is_written_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "kept", cx);

    type_document(&view, "kept and edited", cx);
    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &second)).unwrap(),
        "kept and edited"
    );
    assert_eq!(current(&view, cx), second);
}

#[gpui::test]
#[ignore = "needs the library to keep its baseline across a removal (XS6)"]
fn a_calculation_removed_and_restored_by_sync_keeps_the_restored_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "before", cx);

    type_document(&view, "mine", cx);
    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    std::fs::write(path_of(dir.path(), &second), "theirs").unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &second)).unwrap(),
        "theirs"
    );
    let copy = current(&view, cx);
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &copy)).unwrap(),
        "mine"
    );
}

#[gpui::test]
fn a_synced_change_leaves_the_keyboard_in_the_search_field(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "before", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });
    let search = view.read_with(cx, |calculator, _| calculator.search.clone());
    let search_focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| search.focus_handle(cx).is_focused(window))
    };

    std::fs::write(path_of(dir.path(), &second), "after").unwrap();
    rescan(&view, cx);
    assert_eq!(text(&view, cx), "after");
    assert!(search_focused(cx), "after a change");

    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    assert!(search_focused(cx), "after a removal");
}

#[gpui::test]
fn the_list_is_not_read_while_it_is_closed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    std::fs::write(dir.path().join("calculations/Rent.txt"), "# Rent\n1200").unwrap();
    rescan(&view, cx);

    assert!(view.read_with(cx, |calculator, _| calculator.entries.is_empty()));
}

#[gpui::test]
fn a_folder_that_takes_no_files_is_refused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    set_writable(&locked, false);
    let (view, cx) = open(cx, kept_in(dir.path()));

    let switched = view.update(cx, |calculator, cx| {
        calculator.set_calculations_dir(Some(locked.clone()), cx)
    });
    cx.run_until_parked();
    set_writable(&locked, true);

    assert!(switched.is_err());
    view.read_with(cx, |calculator, _| {
        assert_eq!(
            calculator.calculations_folder(),
            Some(dir.path().join("calculations"))
        );
    });
    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().calculations_dir,
        None
    );
}

#[gpui::test]
fn a_failed_move_can_be_tried_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("synced");
    let (view, cx) = open(cx, kept_in(dir.path()));
    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });

    set_writable(&synced, false);
    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();
    assert!(moved.is_err());
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.move_offer.clone()),
        Some(dir.path().join("calculations"))
    );

    set_writable(&synced, true);
    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();
    assert_eq!(moved, Ok(1));
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.move_offer.clone()),
        None
    );
}
