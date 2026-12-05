//! Numero's calculations on disk: one plain UTF-8 `.txt` file each, in a
//! folder the user picks.
//!
//! The folder may live in iCloud Drive, Syncthing or Dropbox and be shared
//! with a Mac running Numi, so it holds nothing but the calculations: each
//! file is named after its first line (`Trip to Rome.txt`), written
//! atomically through a hidden temporary file, and never renamed on edit.
//! What only this machine cares about, the order of the list and the
//! calculation open last, lives in `<state dir>/library.json`, keyed by the
//! folder.
//!
//! Another device may change the folder at any time. [`Library::rescan`]
//! reports what changed since the library last read or wrote each file;
//! [`scan`] and [`Library::apply`] do the same with the listing made apart.
//! [`Library::save`] writes a conflict copy when it detects an external edit
//! before saving. On filesystems with atomic exchange, it also preserves
//! edits that arrive during the save. [`watch`] tells the app when to rescan.

mod files;
mod id;
mod library;
mod migrate;
mod naming;
mod state;
mod watch;

use std::path::PathBuf;

pub use files::MAX_FILE_BYTES;
pub use id::CalculationId;
pub use library::{Library, Scan, scan};
pub use watch::{FolderWatcher, watch};

/// The calculations folder when the user hasn't picked one:
/// `<data dir>/numero/calculations`.
pub fn default_folder() -> Option<PathBuf> {
    state_dir().map(|dir| dir.join("calculations"))
}

/// Where the library keeps what belongs to this machine only:
/// `<data dir>/numero`.
pub fn state_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("numero"))
}

/// A calculation as the list of calculations shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: CalculationId,
    /// Its first non-empty line, if it has one.
    pub title: Option<String>,
    pub text: String,
    /// Searchable text, folded once when the entry is loaded.
    folded: String,
}

impl Entry {
    /// The entry of the calculation `id`, which holds `text`.
    pub fn new(id: CalculationId, text: String) -> Self {
        Self {
            id,
            title: title(&text),
            folded: fold_search(&text),
            text,
        }
    }

    /// Returns `query` trimmed and folded for [`Entry::matches`].
    pub fn needle(query: &str) -> String {
        fold_search(query.trim())
    }

    /// Whether `needle`, as [`Entry::needle`] makes one, appears in the
    /// calculation, ignoring case. An empty one matches everything.
    pub fn matches(&self, needle: &str) -> bool {
        self.folded.contains(needle)
    }
}

/// Lowercases `text` for search, folding both forms of Greek lowercase sigma together.
fn fold_search(text: &str) -> String {
    text.to_lowercase().replace('ς', "σ")
}

/// The first non-empty line of `text`, trimmed.
pub fn title(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// What [`Library::save`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// The text is in the calculation's file.
    Written,
    /// An external edit, unreadable file or changed filename prevented an
    /// in-place save. The text went to the new calculation `copy`, which is
    /// now the open one.
    Conflict { copy: CalculationId },
}

/// What [`Library::rescan`] found changed in the folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// New files, now at the top of the list.
    pub added: Vec<CalculationId>,
    /// Files gone from the folder, now gone from the list.
    pub removed: Vec<CalculationId>,
    /// Files whose text or readability changed. This includes a return to the
    /// saved text after a reported edit. [`Library::load`] accepts the current text.
    pub modified: Vec<CalculationId>,
}

impl Changes {
    /// Returns whether there are no additions, removals or modifications.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }
}
