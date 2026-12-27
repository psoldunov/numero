//! "Save as…", from the dialog to the file on disk.

use std::path::PathBuf;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::saving::notice;
use super::{open, open_window, type_document, with_view};
use crate::calculator::exporting::{FILE_LIMIT, dialog_answer, read_text_file};
use crate::calculator::{Calculator, Sources};

/// Runs "Save as…" for a calculator holding `text`, answering its dialog
/// with `path`. Returns what the footer says afterwards.
fn save_as(text: &str, path: PathBuf, cx: &mut TestAppContext) -> String {
    let (view, cx): (_, &mut VisualTestContext) = open(cx, Sources::default());
    type_document(&view, text, cx);
    with_view(&view, cx, |calculator, _, cx| calculator.save_as(cx));
    cx.simulate_new_path_selection(|_| Some(path));
    cx.run_until_parked();
    notice(&view, cx)
}

#[gpui::test]
fn saving_over_a_file_replaces_it_rather_than_truncating_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("trip.numi");
    let other_name = dir.path().join("other.numi");
    std::fs::write(&target, "old").unwrap();
    std::fs::hard_link(&target, &other_name).unwrap();

    save_as("1 + 1", target.clone(), cx);

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "1 + 1");
    assert_eq!(
        std::fs::read_to_string(&other_name).unwrap(),
        "old",
        "the old contents were never written over"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[gpui::test]
fn a_file_that_cannot_be_written_is_said_in_the_app(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();

    let notice = save_as("1 + 1", dir.path().join("missing/trip.numi"), cx);

    assert!(notice.contains("Couldn't save"), "{notice}");
}

#[gpui::test]
fn a_file_saved_while_results_are_paused_is_said_to_hold_none(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let long = "1\n".repeat(10_000);

    let notice = save_as(&long, dir.path().join("long.txt"), cx);

    assert_eq!(notice, "Saved without results");
}

#[gpui::test]
fn a_numi_file_saved_while_results_are_paused_misses_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let long = "1\n".repeat(10_000);
    let target = dir.path().join("long.numi");

    let notice = save_as(&long, target.clone(), cx);

    assert_eq!(notice, "");
    assert_eq!(std::fs::read_to_string(target).unwrap(), long);
}

/// Opens another calculator, which becomes the one shown, and closes the
/// window of `first`, dropping its calculator, as hiding and showing does on
/// Linux. Returns the new view and its window's context.
fn show_another(
    first: Entity<Calculator>,
    cx: &mut VisualTestContext,
) -> (Entity<Calculator>, &mut VisualTestContext) {
    let closed = cx.update(|window, _| window.window_handle());
    drop(first);
    let (shown, cx) = open_window(cx, Sources::default());
    cx.update(|_, cx| closed.update(cx, |_, window, _| window.remove_window()))
        .unwrap();
    cx.run_until_parked();
    (shown, cx)
}

#[gpui::test]
fn a_failed_save_is_said_by_the_calculator_shown_since(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (first, window) = open(cx, Sources::default());
    with_view(&first, window, |calculator, _, cx| calculator.save_as(cx));
    let (shown, window) = show_another(first, window);

    window.simulate_new_path_selection(|_| Some(dir.path().join("missing/trip.txt")));
    window.run_until_parked();

    let said = notice(&shown, window);
    assert!(said.starts_with("Couldn't save the file"), "{said}");
}

#[gpui::test]
fn a_failed_import_is_said_by_the_calculator_shown_since(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("picture.png");
    std::fs::write(&file, [0xff]).unwrap();
    let (first, window) = open(cx, Sources::default());
    with_view(&first, window, |calculator, _, cx| {
        calculator.import_file(cx)
    });
    let (shown, window) = show_another(first, window);

    window.simulate_path_prompt_response(|_| Some(vec![file]));
    window.run_until_parked();

    assert_eq!(notice(&shown, window), "picture.png isn't a text file");
}

#[test]
fn a_dialog_that_cant_be_shown_is_told_from_a_cancel() {
    let failed: Result<Result<Option<()>, &str>, ()> = Ok(Err("no portal"));
    assert_eq!(
        dialog_answer(failed),
        Err("Couldn't open the file dialog: no portal".to_owned())
    );
    assert_eq!(dialog_answer::<(), (), &str>(Ok(Ok(None))), Ok(None));
    assert_eq!(dialog_answer::<(), (), &str>(Err(())), Ok(None));
    assert_eq!(dialog_answer::<_, (), &str>(Ok(Ok(Some(1)))), Ok(Some(1)));
}

#[test]
fn import_drops_a_leading_byte_order_mark() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("trip.txt");
    std::fs::write(&file, "\u{feff}# Trip 2024\r\na\u{feff}b").unwrap();

    assert_eq!(
        read_text_file(&file, FILE_LIMIT).unwrap(),
        "# Trip 2024\na\u{feff}b"
    );
}
