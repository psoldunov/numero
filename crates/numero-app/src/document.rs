//! What the window shows for a document, as plain data: which ranges to
//! colour, and which lines have a result.
//!
//! The engine answers per line, with spans relative to the line. The editor
//! wants byte ranges into the whole text, and the results column wants one
//! entry per line that has something to show. Nothing here touches GPUI.

use std::ops::Range;

use numero_engine::{LineKind, LineResult, TokenClass};

/// The spans of every line, moved to byte ranges into the whole `text`.
///
/// Spans that run past their line, are empty, or don't fall on character
/// boundaries are dropped: the engine and the editor may briefly disagree
/// on the text, and a bad range must never reach the editor. No results, as
/// while they are paused, colour nothing without reading `text`.
pub(crate) fn highlight_ranges(
    text: &str,
    results: &[LineResult],
) -> Vec<(Range<usize>, TokenClass)> {
    if results.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .scan(0, |next, line| {
            let start = *next;
            *next += line.len() + 1;
            Some((start, line))
        })
        .zip(results)
        .flat_map(|((start, line), result)| {
            result.spans.iter().filter_map(move |span| {
                let range = &span.range;
                line.get(range.clone())
                    .is_some_and(|token| !token.is_empty())
                    .then(|| (start + range.start..start + range.end, span.class))
            })
        })
        .collect()
}

/// A line's entry in the results column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResultRow {
    /// The line's index in the document, from 0.
    pub line: usize,
    /// What the column shows and what a click copies.
    pub display: String,
}

/// The lines that have a value to show. Numi shows nothing for headers,
/// comments, empty lines and errors, and neither does Numero.
pub(crate) fn result_rows(results: &[LineResult]) -> Vec<ResultRow> {
    results
        .iter()
        .enumerate()
        .filter(|(_, result)| result.kind == LineKind::Value)
        .filter_map(|(line, result)| {
            let display = result.display.as_deref()?.trim();
            (!display.is_empty()).then(|| ResultRow {
                line,
                display: display.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use numero_engine::Span;

    use super::*;

    /// Returns a value line's result showing `display`, with `spans`.
    fn value(display: &str, spans: Vec<Span>) -> LineResult {
        LineResult {
            kind: LineKind::Value,
            display: Some(display.to_owned()),
            spans,
        }
    }

    /// Returns an empty line's result.
    fn empty() -> LineResult {
        LineResult {
            kind: LineKind::Empty,
            display: None,
            spans: Vec::new(),
        }
    }

    /// Returns a span of `class` over the bytes `range` of a line.
    fn span(range: Range<usize>, class: TokenClass) -> Span {
        Span { range, class }
    }

    #[test]
    fn spans_move_to_their_line_in_the_document() {
        let text = "# Sum\n12 + 3\n";
        let results = vec![
            LineResult {
                kind: LineKind::Header,
                spans: vec![span(0..5, TokenClass::Header)],
                ..empty()
            },
            value(
                "15",
                vec![
                    span(0..2, TokenClass::Number),
                    span(3..4, TokenClass::Operator),
                    span(5..6, TokenClass::Number),
                ],
            ),
            empty(),
        ];

        let ranges = highlight_ranges(text, &results);

        assert_eq!(
            ranges,
            [
                (0..5, TokenClass::Header),
                (6..8, TokenClass::Number),
                (9..10, TokenClass::Operator),
                (11..12, TokenClass::Number),
            ]
        );
    }

    /// The first span falls inside the three bytes of `€`; the third runs
    /// into the next line.
    #[test]
    fn spans_past_their_line_or_inside_a_character_are_dropped() {
        let text = "€5\n1";
        let results = vec![
            value(
                "5",
                vec![
                    span(1..2, TokenClass::Currency),
                    span(3..4, TokenClass::Number),
                    span(3..6, TokenClass::Number),
                    span(2..2, TokenClass::Number),
                ],
            ),
            value("1", vec![span(0..1, TokenClass::Number)]),
        ];

        assert_eq!(
            highlight_ranges(text, &results),
            [(3..4, TokenClass::Number), (5..6, TokenClass::Number)]
        );
    }

    #[test]
    fn only_values_with_something_to_show_get_a_row() {
        let results = vec![
            LineResult {
                kind: LineKind::Header,
                ..empty()
            },
            value("3.2", Vec::new()),
            empty(),
            LineResult {
                kind: LineKind::Error,
                display: Some("unknown unit".into()),
                ..empty()
            },
            value("  ", Vec::new()),
            value("$ 9.00 ", Vec::new()),
        ];

        assert_eq!(
            result_rows(&results),
            [
                ResultRow {
                    line: 1,
                    display: "3.2".into()
                },
                ResultRow {
                    line: 5,
                    display: "$ 9.00".into()
                },
            ]
        );
    }
}
