//! A calculation as plain text, for the Export menu: the lines with their
//! results beside them, or the results alone.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use numero_engine::LineResult;

use crate::document::result_rows;

/// How far the results stand from the longest line.
const GAP: usize = 4;

/// The widest line that still pushes the results column out. A longer one
/// gets its result [`GAP`] spaces after it, so one long line can't pad every
/// short one to its width.
const MAX_ALIGNED: usize = 120;

/// What each line of `results` shows, by line, for those that show a value.
fn displays(results: &[LineResult]) -> HashMap<usize, String> {
    result_rows(results)
        .into_iter()
        .map(|row| (row.line, row.display))
        .collect()
}

/// Every line of `text`, and after each one with a value in `results`, that
/// value, the values lined up in one column.
pub(crate) fn with_results(text: &str, results: &[LineResult]) -> String {
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let shown = displays(results);
    let width = shown
        .keys()
        .filter_map(|line| lines.get(*line))
        .map(|line| line.chars().count())
        .filter(|width| *width <= MAX_ALIGNED)
        .max()
        .unwrap_or(0);
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| match shown.get(&index) {
            Some(display) => {
                let pad = width.saturating_sub(line.chars().count()) + GAP;
                format!("{line}{}{display}", " ".repeat(pad))
            }
            None => (*line).to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What Edit → Copy All copies: the lines of `text` that `selection`
/// touches (every line when it is empty), each followed by ` = ` and its
/// value in `results` where it has one, a line apart. A selection ending at a
/// line's start doesn't take that line. Without any `results`, as while they
/// are paused, the lines are copied as typed.
pub(crate) fn copy_all(text: &str, results: &[LineResult], selection: Range<usize>) -> String {
    let (first, last) = if selection.start < selection.end {
        let end = selection.end.min(text.len());
        let last_byte = end.saturating_sub(1).max(selection.start);
        (line_of(text, selection.start), line_of(text, last_byte))
    } else {
        (0, usize::MAX)
    };
    let shown = displays(results);
    text.split('\n')
        .enumerate()
        .filter(|(index, _)| (first..=last).contains(index))
        .map(|(index, line)| match shown.get(&index) {
            Some(display) => format!("{} = {display}", line.trim_end()),
            None if results.is_empty() => line.to_owned(),
            None => line.trim_end().to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The index of the line of `text` holding byte `offset`, which may fall
/// inside a character.
fn line_of(text: &str, offset: usize) -> usize {
    text.bytes()
        .take(offset)
        .filter(|byte| *byte == b'\n')
        .count()
}

/// The values of `results` alone, one per line, in order.
pub(crate) fn results_only(results: &[LineResult]) -> String {
    result_rows(results)
        .into_iter()
        .map(|row| row.display)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether "Save as…" writes the calculation to `path` as typed, without
/// results: a `.numi` file.
pub(crate) fn is_raw(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("numi"))
}

/// What "Save as…" writes to `path`: the calculation `text` as it is for a
/// `.numi` file, and with its `results` for anything else.
pub(crate) fn for_path(path: &Path, text: &str, results: &[LineResult]) -> String {
    if is_raw(path) {
        text.to_owned()
    } else {
        with_results(text, results)
    }
}

/// The longest name "Save as…" suggests, before its extension.
const NAME_LENGTH: usize = 40;

/// The file name "Save as…" suggests for a calculation titled `title`:
/// its letters, digits, spaces, dashes and dots, runs of white space made
/// one space, or "Calculation". Dots at either end are dropped: a leading
/// one hides the file and Windows drops a trailing one.
pub(crate) fn file_name(title: Option<&str>) -> String {
    let kept: String = title
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '_' | '.'))
        .collect();
    let words = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = words.chars().take(NAME_LENGTH).collect();
    let name = capped.trim_matches(['.', ' ']);
    if name.is_empty() {
        "Calculation.txt".to_owned()
    } else {
        format!("{name}.txt")
    }
}

#[cfg(test)]
mod tests {
    use numero_engine::LineKind;

    use super::*;

    /// Returns a line's result of `kind` showing `display`, without spans.
    fn line(kind: LineKind, display: Option<&str>) -> LineResult {
        LineResult {
            kind,
            display: display.map(str::to_owned),
            spans: Vec::new(),
        }
    }

    /// Returns a four-line calculation (header, value, empty, value) and its
    /// results.
    fn sample() -> (&'static str, Vec<LineResult>) {
        (
            "# Trip\n120 EUR in USD\n\n3 * 4",
            vec![
                line(LineKind::Header, None),
                line(LineKind::Value, Some("$ 130.20")),
                line(LineKind::Empty, None),
                line(LineKind::Value, Some("12")),
            ],
        )
    }

    #[test]
    fn results_line_up_after_the_longest_line_with_one() {
        let (text, results) = sample();
        assert_eq!(
            with_results(text, &results),
            "# Trip\n120 EUR in USD    $ 130.20\n\n3 * 4             12"
        );
    }

    #[test]
    fn copy_all_puts_each_result_after_an_equals_sign() {
        let (text, results) = sample();
        assert_eq!(
            copy_all(text, &results, 0..0),
            "# Trip\n120 EUR in USD = $ 130.20\n\n3 * 4 = 12"
        );
    }

    /// The selection runs from inside line 1 to the start of line 3, so it
    /// takes lines 1 and 2.
    #[test]
    fn copy_all_takes_only_the_selected_lines() {
        let (text, results) = sample();
        let start = text.find("EUR").unwrap();
        let end = text.find("3 *").unwrap();
        assert_eq!(
            copy_all(text, &results, start..end),
            "120 EUR in USD = $ 130.20\n"
        );
    }

    #[test]
    fn copy_all_takes_a_line_whose_selection_ends_inside_a_non_ascii_letter() {
        let text = "1\n2 // é";
        let results = vec![
            line(LineKind::Value, Some("1")),
            line(LineKind::Value, Some("2")),
        ];
        let start = text.find('é').unwrap();
        assert_eq!(
            copy_all(text, &results, start..start + 'é'.len_utf8()),
            "2 // é = 2"
        );
    }

    #[test]
    fn a_very_long_line_does_not_pad_the_short_ones() {
        let long = "1".repeat(5_000);
        let text = format!("{long}\n2");
        let results = vec![
            line(LineKind::Value, Some("1")),
            line(LineKind::Value, Some("2")),
        ];
        assert_eq!(
            with_results(&text, &results),
            format!("{long}    1\n2    2")
        );
    }

    #[test]
    fn results_only_lists_the_values() {
        let (_, results) = sample();
        assert_eq!(results_only(&results), "$ 130.20\n12");
    }

    #[test]
    fn errors_export_without_a_result() {
        let results = vec![line(LineKind::Error, Some("unknown unit"))];
        assert_eq!(with_results("5 florps", &results), "5 florps");
        assert_eq!(results_only(&results), "");
    }

    #[test]
    fn a_numi_file_gets_the_calculation_as_typed() {
        let (text, results) = sample();
        assert_eq!(for_path(Path::new("trip.numi"), text, &results), text);
        assert!(for_path(Path::new("trip.txt"), text, &results).contains("$ 130.20"));
    }

    #[test]
    fn copy_all_keeps_the_lines_as_typed_without_results() {
        assert_eq!(copy_all("1  \n2", &[], 0..0), "1  \n2");
    }

    #[test]
    fn the_suggested_name_keeps_dots_and_single_spaces() {
        assert_eq!(file_name(Some("$9.99 in EUR")), "9.99 in EUR.txt");
        assert_eq!(file_name(Some("3.5 * 2")), "3.5 2.txt");
        assert_eq!(file_name(Some("A\tB")), "A B.txt");
        assert_eq!(file_name(Some(".hidden.")), "hidden.txt");
    }

    #[test]
    fn the_suggested_name_comes_from_the_title() {
        assert_eq!(file_name(Some("# Trip to Rome")), "Trip to Rome.txt");
        assert_eq!(file_name(Some("../../x")), "x.txt");
        assert_eq!(file_name(Some("8 / 2")), "8 2.txt");
        assert_eq!(file_name(None), "Calculation.txt");
        assert_eq!(file_name(Some("/// *")), "Calculation.txt");
    }
}
