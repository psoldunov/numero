//! What the library keeps outside the folder: each folder's order and the
//! calculation open last, in `<state dir>/library.json`.
//!
//! ```json
//! {
//!   "version": 1,
//!   "folders": {
//!     "/home/me/Sync/Calculations": {
//!       "order": ["Trip to Rome.txt", "Rent.txt"],
//!       "last_open": "Rent.txt"
//!     }
//!   }
//! }
//! ```
//!
//! Keeping it out of the folder means two machines syncing the folder never
//! fight over it, and a folder switched away from and back to keeps its
//! order. Names that aren't valid calculation ids are dropped on reading.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::id::CalculationId;

const FILE: &str = "library.json";
const VERSION: u32 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    folders: BTreeMap<String, FolderState>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FolderState {
    /// Newest first.
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    last_open: Option<String>,
}

/// One folder's order (newest first) and the calculation open last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Folder {
    pub order: Vec<CalculationId>,
    pub last_open: Option<CalculationId>,
}

/// Returns the absolute key for `folder`, resolving a dangling folder link
/// and existing ancestors so an unavailable folder can still match saved metadata.
pub(crate) fn key(folder: &Path) -> String {
    fs::canonicalize(folder)
        .ok()
        .or_else(|| {
            let absolute = std::path::absolute(folder).ok()?;
            let path = absolute
                .ancestors()
                .find_map(|ancestor| {
                    let target = fs::read_link(ancestor).ok()?;
                    let suffix = absolute.strip_prefix(ancestor).ok()?;
                    let target = ancestor.parent()?.join(target);
                    Some(if suffix.as_os_str().is_empty() {
                        target
                    } else {
                        target.join(suffix)
                    })
                })
                .unwrap_or(absolute);
            path.ancestors()
                .find_map(|ancestor| {
                    let resolved = fs::canonicalize(ancestor).ok()?;
                    let suffix = path.strip_prefix(ancestor).ok()?;
                    Some(if suffix.as_os_str().is_empty() {
                        resolved
                    } else {
                        resolved.join(suffix)
                    })
                })
                .or(Some(path))
        })
        .unwrap_or_else(|| folder.to_owned())
        .to_string_lossy()
        .into_owned()
}

/// Returns the saved metadata for the folder `key` in `state_dir`, if any.
///
/// # Errors
/// Returns an error if existing metadata cannot be read or decoded.
pub(crate) fn load(state_dir: &Path, key: &str) -> io::Result<Option<Folder>> {
    Ok(read(state_dir)?.folders.remove(key).map(|stored| Folder {
        order: stored
            .order
            .into_iter()
            .filter_map(|name| CalculationId::try_from(name).ok())
            .collect(),
        last_open: stored
            .last_open
            .and_then(|name| CalculationId::try_from(name).ok()),
    }))
}

/// Saves the folder metadata under its key in the state directory.
pub(crate) fn store(state_dir: &Path, key: &str, folder: &Folder) {
    let stored = FolderState {
        order: folder
            .order
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect(),
        last_open: folder.last_open.as_ref().map(|id| id.as_str().to_owned()),
    };
    update(state_dir, |file| {
        file.folders.insert(key.to_owned(), stored);
    });
}

/// Drops what's kept for the folder at `key`.
pub(crate) fn forget(state_dir: &Path, key: &str) {
    update(state_dir, |file| {
        file.folders.remove(key);
    });
}

/// Applies `change` to readable metadata in `state_dir` and logs errors.
fn update(state_dir: &Path, change: impl FnOnce(&mut StateFile)) {
    let Ok(mut file) = read(state_dir) else {
        return;
    };
    change(&mut file);
    file.version = VERSION;
    if let Err(error) = write(state_dir, &file) {
        tracing::error!(%error, path = %path(state_dir).display(), "couldn't save the order of calculations");
    }
}

/// Returns the metadata file path within the state directory.
fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE)
}

/// Reads the metadata in `state_dir` or returns empty metadata for a missing file.
///
/// # Errors
/// Logs and returns other filesystem errors and invalid JSON.
fn read(state_dir: &Path) -> io::Result<StateFile> {
    let path = path(state_dir);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::from),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && path
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(StateFile::default())
        }
        Err(error) => Err(error),
    }
    .inspect_err(|error| {
        tracing::error!(%error, path = %path.display(), "couldn't read the order of calculations");
    })
}

/// Serializes `file` through a unique sibling temporary file and atomically
/// installs it in `state_dir`.
///
/// # Errors
/// Returns an error if serialization, writing or renaming fails.
fn write(state_dir: &Path, file: &StateFile) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(file).map_err(io::Error::other)?;
    fs::create_dir_all(state_dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(state_dir)?;
    temporary.write_all(&json)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path(state_dir))
        .map_err(|error| error.error)?;
    Ok(())
}
