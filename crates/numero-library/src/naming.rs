//! File names for new calculations, from their first line.

use std::collections::HashSet;
use std::io;

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::id::{CalculationId, EXTENSION, MAX_NAME_BYTES, fold};
use crate::title;

/// The most characters of the first line a name keeps.
const MAX_STEM_CHARS: usize = 60;
/// The name of a calculation whose first line gives none.
const UNTITLED: &str = "Untitled";
/// Punctuation a name keeps, besides letters, digits and spaces.
const KEPT_PUNCTUATION: &str = "-_.,()'&";
/// How many numbered names to try before giving up.
const MAX_ATTEMPTS: u32 = 10_000;

/// The name, without `.txt`, a new calculation holding `text` gets: its
/// first line, less a Markdown heading's `#`s and anything a file name on
/// some system can't hold, or `Untitled`. Leading dots hide files and
/// Windows drops trailing dots, so both are trimmed.
pub(crate) fn stem_for(text: &str) -> String {
    let line = title(text).unwrap_or_default();
    let line = line.trim_start_matches(|c: char| c == '#' || c.is_whitespace());
    let kept: String = line
        .chars()
        .filter_map(|c| {
            if c.is_whitespace() {
                Some(' ')
            } else if c.is_alphanumeric()
                || c.general_category_group() == GeneralCategoryGroup::Mark
                || KEPT_PUNCTUATION.contains(c)
            {
                Some(c)
            } else {
                None
            }
        })
        .collect();
    let collapsed = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = collapsed.chars().take(MAX_STEM_CHARS).collect();
    let tidy = capped.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if tidy.is_empty() {
        UNTITLED.to_owned()
    } else {
        tidy.to_owned()
    }
}

/// `Name`, `Name 2`, `Name 3`…: for new calculations and moved ones.
pub(crate) fn numbered(attempt: u32) -> String {
    if attempt == 1 {
        String::new()
    } else {
        format!(" {attempt}")
    }
}

/// `Name (conflict)`, `Name (conflict 2)`…: for a save that found the file
/// changed on disk.
pub(crate) fn conflict(attempt: u32) -> String {
    if attempt == 1 {
        " (conflict)".to_owned()
    } else {
        format!(" (conflict {attempt})")
    }
}

/// The names already used in a folder, compared without case, as macOS
/// volumes compare them.
#[derive(Debug, Default)]
pub(crate) struct Taken(HashSet<String>);

impl Taken {
    /// Collects the supplied `names` for case-insensitive lookup.
    pub(crate) fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self(names.into_iter().map(fold).collect())
    }

    /// Marks the name of `id` as occupied.
    pub(crate) fn insert(&mut self, id: &CalculationId) {
        self.0.insert(id.folded());
    }

    /// Returns whether `name` is already occupied, ignoring case.
    fn contains(&self, name: &str) -> bool {
        self.0.contains(&fold(name))
    }
}

/// Tries names built from `stem` and successive values of `suffix` until
/// `install` succeeds. Records occupied names in `taken` and returns the
/// selected name and installation result.
///
/// # Errors
/// Returns installation errors other than collisions, or `AlreadyExists` if
/// every candidate is occupied.
pub(crate) fn install<T>(
    stem: &str,
    taken: &mut Taken,
    suffix: impl Fn(u32) -> String,
    mut install: impl FnMut(&CalculationId) -> io::Result<T>,
) -> io::Result<(CalculationId, T)> {
    for attempt in 1..=MAX_ATTEMPTS {
        let suffix = suffix(attempt);
        let budget = MAX_NAME_BYTES.saturating_sub(suffix.len() + EXTENSION.len());
        let kept = truncate(stem, budget).trim_end();
        let kept = if kept.is_empty() { UNTITLED } else { kept };
        let name = format!("{kept}{suffix}{EXTENSION}");
        if taken.contains(&name) {
            continue;
        }
        let id = CalculationId::try_from(name).map_err(io::Error::other)?;
        let result = install(&id);
        match result {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => taken.insert(&id),
            result => {
                let value = result?;
                taken.insert(&id);
                return Ok((id, value));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free name for {stem:?}"),
    ))
}

/// The longest start of `text` at most `max_bytes` long.
pub(crate) fn truncate(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let end = (0..=max_bytes)
        .rev()
        .find(|&end| text.is_char_boundary(end))
        .unwrap_or(0);
    &text[..end]
}
