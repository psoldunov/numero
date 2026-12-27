//! The menus' commands on the calculator, and the bottom bar's total.

use gpui::{Entity, TestAppContext, VisualTestContext, px};

use super::{draw, kept_in, library_in, open, text, type_document, with_view};
use crate::calculator::exporting::{FILE_LIMIT, read_text_file};
use crate::calculator::{Calculator, LIVE_BYTES, Sources};
use crate::menus::samples::SAMPLES;
use crate::menus::{CopyAll, DeleteAll, NewCalculation, OpenSample, SurroundWithParentheses};
use crate::settings::SettingsFile;

/// Returns the clipboard's text, read through `cx`, if it holds any.
fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

/// Puts the caret at the start of `line`.
fn caret_to_line(view: &Entity<Calculator>, line: u32, cx: &mut VisualTestContext) {
    let editor = view.read_with(cx, |calculator, _| calculator.editor.clone());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(gpui_component::input::Position::new(line, 0), window, cx);
        });
    });
}

/// Binds the shortcuts and the app-wide handlers, as the app does at start,
/// and brings the window in front, as one a shortcut reaches is.
fn with_menus(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        crate::menus::init(cx);
        window.activate_window();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn copy_all_puts_each_result_after_its_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    type_document(&view, "# Two\n1 + 1\n\n3 * 4", cx);

    cx.dispatch_action(CopyAll);
    cx.run_until_parked();

    assert_eq!(
        clipboard(cx).as_deref(),
        Some("# Two\n1 + 1 = 2\n\n3 * 4 = 12")
    );
}

#[gpui::test]
fn copy_result_copies_the_caret_lines_result(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    type_document(&view, "1\n2 + 3\n10", cx);
    caret_to_line(&view, 1, cx);

    with_view(&view, cx, |calculator, _, cx| {
        calculator.copy_result_at_caret(cx)
    });

    assert_eq!(clipboard(cx).as_deref(), Some("5"));
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.notice.clone()),
        Some("Result copied".into())
    );
}

#[gpui::test]
fn surround_wraps_the_caret_lines_expression(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    type_document(&view, "// 🧾\nx = 4 + 5\nx * 2", cx);
    caret_to_line(&view, 1, cx);

    cx.dispatch_action(SurroundWithParentheses);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "// 🧾\nx = (4 + 5)\nx * 2");
}

#[gpui::test]
fn surround_leaves_the_calculation_while_the_search_has_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    type_document(&view, "1 + 1", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    cx.dispatch_action(SurroundWithParentheses);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "1 + 1");
}

#[gpui::test]
fn surround_wraps_only_a_selection_while_results_are_paused(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    let long = format!("x = 4 + 5{}", "\n1".repeat(10_000));
    type_document(&view, &long, cx);
    caret_to_line(&view, 0, cx);

    cx.dispatch_action(SurroundWithParentheses);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), long);
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, Some("Results paused: select what to surround".into()));

    let editor = view.read_with(cx, |calculator, _| calculator.editor.clone());
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.select_all(window, cx)));
    cx.dispatch_action(SurroundWithParentheses);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), format!("({long})"));
}

#[gpui::test]
fn copying_a_paused_calculation_claims_no_results(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    let long = "1\n".repeat(10_000);
    type_document(&view, &long, cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".to_owned()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator.copy_results_only(cx)
    });

    assert_eq!(clipboard(cx).as_deref(), Some("kept"));
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, Some("Results paused: nothing copied".into()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator.copy_with_results(cx)
    });

    assert_eq!(clipboard(cx).as_deref(), Some(long.as_str()));
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, Some("Copied without results".into()));

    with_view(&view, cx, |calculator, _, cx| calculator.copy_all(cx));

    assert_eq!(clipboard(cx), Some(long));
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, Some("Copied without results".into()));
}

#[gpui::test]
fn one_very_large_line_pauses_the_results_too(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    let long = "a".repeat(LIVE_BYTES + 1);

    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_new_with(&long, window, cx);
    });

    view.read_with(cx, |calculator, _| {
        assert!(calculator.results.is_empty());
        assert_eq!(
            calculator.footer_hint(),
            Some("Results paused: calculation too long".into())
        );
    });
}

#[gpui::test]
fn delete_all_empties_the_calculation(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    type_document(&view, "1 + 1\n2", cx);

    cx.dispatch_action(DeleteAll);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "");
    view.read_with(cx, |calculator, _| {
        assert!(calculator.rows.is_empty());
        assert_eq!(calculator.grand_total, None);
    });
}

#[gpui::test]
fn delete_all_acts_only_while_the_editor_has_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    with_menus(cx);
    type_document(&view, "keep", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    cx.dispatch_action(DeleteAll);
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "keep");
}

#[gpui::test]
fn new_and_the_samples_open_new_calculations(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    with_menus(cx);
    let first = view.read_with(cx, |calculator, _| calculator.current.clone());

    cx.dispatch_action(OpenSample(1));
    cx.run_until_parked();
    assert_eq!(text(&view, cx), SAMPLES[1].text);

    cx.dispatch_action(NewCalculation);
    cx.run_until_parked();
    assert_eq!(text(&view, cx), "");
    assert_ne!(
        view.read_with(cx, |calculator, _| calculator.current.clone()),
        first
    );
    assert_eq!(library_in(dir.path()).entries().len(), 3);
}

#[gpui::test]
fn importing_a_text_file_makes_a_new_calculation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("budget.numi");
    std::fs::write(&file, "# Budget\r\n1200 + 300").unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    let imported = read_text_file(&file, FILE_LIMIT).unwrap();
    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_new_with(&imported, window, cx);
    });

    assert_eq!(text(&view, cx), "# Budget\n1200 + 300");
    let titles: Vec<_> = library_in(dir.path())
        .entries()
        .into_iter()
        .map(|entry| entry.title)
        .collect();
    assert_eq!(titles.first(), Some(&Some("# Budget".to_owned())));
}

#[test]
fn import_refuses_what_isnt_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("picture.png");
    std::fs::write(&file, [0x89, b'P', b'N', b'G', 0, 0xff]).unwrap();
    assert!(
        read_text_file(&file, FILE_LIMIT)
            .unwrap_err()
            .contains("isn't a text file")
    );
}

#[test]
fn only_a_regular_file_within_the_limit_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sum.txt");
    std::fs::write(&file, "1 + 1").unwrap();
    assert_eq!(read_text_file(&file, 5).unwrap(), "1 + 1");
    assert!(read_text_file(&dir.path().join("missing"), 5).is_err());
    assert!(read_text_file(&file, 4).unwrap_err().contains("too large"));

    let pipe = dir.path().join("pipe.txt");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    for path in [
        pipe.as_path(),
        dir.path(),
        std::path::Path::new("/dev/zero"),
    ] {
        assert!(
            read_text_file(path, 5)
                .unwrap_err()
                .contains("isn't a file"),
            "{path:?}"
        );
    }
}

#[gpui::test]
fn the_total_shows_only_when_the_calculation_has_one(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());

    type_document(&view, "# Notes\njust words", cx);
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.grand_total.clone()),
        None
    );

    type_document(&view, "2\n3", cx);
    let total = view.read_with(cx, |calculator, _| calculator.grand_total.clone());
    assert_eq!(total.as_deref(), Some("5"));
    draw(cx);

    with_view(&view, cx, |calculator, _, cx| calculator.copy_total(cx));
    assert_eq!(clipboard(cx).as_deref(), Some("5"));
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.footer_hint()),
        Some("Total copied".into())
    );
}

#[gpui::test]
fn the_totals_hint_goes_with_the_total(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    type_document(&view, "2\n3", cx);
    with_view(&view, cx, |calculator, _, cx| {
        calculator.hover_total(true, cx)
    });

    type_document(&view, "# Notes", cx);
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, None, "nothing is left to click");

    type_document(&view, "2\n3", cx);
    let hint = view.read_with(cx, |calculator, _| calculator.footer_hint());
    assert_eq!(hint, None, "nor under the pointer once a total is back");
}

#[gpui::test]
fn a_dragged_result_pane_keeps_its_width(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let window_width = px(600.);

    with_view(&view, cx, |calculator, _, cx| {
        assert_eq!(calculator.results_width(window_width), px(200.));
        calculator.start_divider_drag(px(400.), window_width, cx);
        calculator.drag_divider(px(350.), window_width, cx);
        calculator.end_divider_drag(cx);
    });

    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.results_width(window_width), px(250.));
    });
    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().result_pane_width,
        250.
    );
}

#[gpui::test]
fn a_press_that_drags_nothing_keeps_the_stored_width(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator.start_divider_drag(px(400.), px(600.), cx);
        calculator.end_divider_drag(cx);
    });

    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().result_pane_width,
        120.
    );
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.results_width(px(370.)), px(370.) / 3.);
    });
}

#[gpui::test]
fn a_very_long_calculation_pauses_its_results_and_says_so(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Sources::default());
    let long = "1\n".repeat(10_000);

    type_document(&view, &long, cx);

    view.read_with(cx, |calculator, cx| {
        assert_eq!(calculator.text(cx), long, "the text stays");
        assert!(calculator.results.is_empty() && calculator.rows.is_empty());
        let hint = calculator.footer_hint().expect("the footer says why");
        assert!(hint.contains("paused"), "{hint}");
    });

    type_document(&view, "1 + 1", cx);

    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.rows[0].display, "2");
        assert_eq!(calculator.footer_hint(), None);
    });
}
