//! What Edit → Surround with Parentheses wraps: the selection, or else the
//! expression on the caret's line, without its label (`Price:`), the name
//! it is assigned to (`x =`) or a trailing comment.

use std::ops::Range;

use numero_engine::{LineResult, Span, TokenClass};

/// The byte range of `text` to wrap, given the editor's `selection` (an
/// empty one is the caret) and the line results; `None` when the caret's
/// line holds no expression.
pub(crate) fn target(
    text: &str,
    selection: Range<usize>,
    results: &[LineResult],
) -> Option<Range<usize>> {
    if selection.start < selection.end {
        return Some(selection);
    }
    let caret = selection.start.min(text.len());
    let line_index = text[..caret].matches('\n').count();
    let start = text[..caret].rfind('\n').map_or(0, |newline| newline + 1);
    let end = text[start..]
        .find('\n')
        .map_or(text.len(), |len| start + len);
    let spans = results
        .get(line_index)
        .map_or(&[][..], |result| result.spans.as_slice());
    expression(&text[start..end], spans).map(|range| start + range.start..start + range.end)
}

/// `text` with `range` wrapped in parentheses.
pub(crate) fn wrapped(text: &str, range: &Range<usize>) -> String {
    format!("({})", &text[range.clone()])
}

/// The expression's range within one `line`, whose highlight `spans` the
/// engine gave.
fn expression(line: &str, spans: &[Span]) -> Option<Range<usize>> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let start = after_prefix(line, spans);
    trim(line, start..before_trailing_comments(line, spans, start))
}

/// Where the expression starting at `start` of `line` ends: before the
/// comments among `spans`, which are in line order, that close the line. A
/// comment between two operands stays inside.
fn before_trailing_comments(line: &str, spans: &[Span], start: usize) -> usize {
    spans
        .iter()
        .rev()
        .filter(|span| span.class == TokenClass::Comment)
        .fold(line.trim_end().len(), |end, comment| {
            if (start..end).contains(&comment.range.start) && comment.range.end >= end {
                line[..comment.range.start].trim_end().len()
            } else {
                end
            }
        })
}

/// Where the expression of `line` starts: past a leading label and an
/// assignment, as `spans` mark them. A label's colon may sit outside its
/// span, so it is skipped too.
fn after_prefix(line: &str, spans: &[Span]) -> usize {
    let mut rest = spans.iter().peekable();
    let mut start = 0;
    while let Some(label) = rest.next_if(|span| span.class == TokenClass::Label) {
        start = label.range.end;
    }
    let assignment = rest
        .next_if(|span| span.class == TokenClass::Variable)
        .zip(rest.peek())
        .filter(|(_, operator)| line.get(operator.range.clone()).map(str::trim) == Some("="));
    if let Some((_, operator)) = assignment {
        start = operator.range.end;
    }
    let skipped = line[start..]
        .find(|c: char| !(c.is_whitespace() || c == ':'))
        .unwrap_or(line.len() - start);
    if start > 0 { start + skipped } else { start }
}

/// `range` of `line` without the whitespace at either end; `None` if
/// nothing is left.
fn trim(line: &str, range: Range<usize>) -> Option<Range<usize>> {
    let slice = line.get(range.clone())?;
    let leading = slice.len() - slice.trim_start().len();
    let trailing = slice.len() - slice.trim_end().len();
    let trimmed = range.start + leading..range.end - trailing;
    (trimmed.start < trimmed.end).then_some(trimmed)
}

#[cfg(test)]
mod tests {
    use numero_engine::{Config, Engine};

    use super::*;

    /// Surrounds with parentheses what a caret at byte `caret` of `text`
    /// targets. Returns the new text, or `None` when there is nothing to wrap.
    fn wrap_at(text: &str, caret: usize) -> Option<String> {
        let results = Engine::new(Config::default()).evaluate(text);
        let range = target(text, caret..caret, &results)?;
        let mut out = text.to_owned();
        out.replace_range(range.clone(), &wrapped(text, &range));
        Some(out)
    }

    #[test]
    fn a_selection_is_wrapped_as_it_is() {
        let text = "2 + 3 * 4";
        assert_eq!(target(text, 4..9, &[]), Some(4..9));
        assert_eq!(wrapped(text, &(4..9)), "(3 * 4)");
    }

    #[test]
    fn the_caret_line_is_wrapped_without_its_indent() {
        assert_eq!(
            wrap_at("1\n  2 + 3  \n4", 4).as_deref(),
            Some("1\n  (2 + 3)  \n4")
        );
    }

    #[test]
    fn a_label_and_an_assignment_stay_outside() {
        assert_eq!(
            wrap_at("Price: $6 times 5", 3).as_deref(),
            Some("Price: ($6 times 5)")
        );
        assert_eq!(wrap_at("x = 4 + 5", 0).as_deref(), Some("x = (4 + 5)"));
    }

    #[test]
    fn only_a_trailing_comment_stays_outside() {
        assert_eq!(
            wrap_at("2 + \"fee\" 3", 0).as_deref(),
            Some("(2 + \"fee\" 3)")
        );
        assert_eq!(
            wrap_at("2 + 3 \"fee\" // note", 0).as_deref(),
            Some("(2 + 3) \"fee\" // note")
        );
    }

    #[test]
    fn many_trailing_comments_are_walked_once() {
        let count = 100_000;
        let line = format!("1{}", " \"\"".repeat(count));
        let spans: Vec<Span> = (0..count)
            .map(|index| Span {
                range: 2 + 3 * index..4 + 3 * index,
                class: TokenClass::Comment,
            })
            .collect();

        let started = std::time::Instant::now();

        assert_eq!(expression(&line, &spans), Some(0..1));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn headers_comments_and_empty_lines_have_nothing_to_wrap() {
        assert_eq!(wrap_at("# Trip", 2), None);
        assert_eq!(wrap_at("// note", 2), None);
        assert_eq!(wrap_at("1\n\n2", 2), None);
    }
}
