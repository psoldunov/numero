//! "Save as…", from the dialog to the file on disk.

use std::path::PathBuf;

use gpui::{TestAppContext, VisualTestContext};

use super::{open, type_document, with_view};
use crate::calculator::exporting::{FILE_LIMIT, read_text_file};
use crate::calculator::Sources;

/// Runs "Save as…" for a calculator holding `text`, answering its dialog
/// with `path`. Returns what the footer says afterwards.
fn save_as(text: &str, path: PathBuf, cx: &mut TestAppContext) -> String {
    let (view, cx): (_, &mut VisualTestContext) = open(cx, Sources::default());
    type_document(&view, text, cx);
    with_view(&view, cx, |calculator, _, cx| calculator.save_as(cx));
    cx.simulate_new_path_selection(|_| Some(path));
    cx.run_until_parked();
    view.read_with(cx, |calculator, _| {
        calculator
            .notice
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    })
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
