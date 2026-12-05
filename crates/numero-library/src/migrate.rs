//! The one-time move from the first layout, `<hex id>.numi` files and an
//! `index.json` in the folder, to named `.txt` files.
//!
//! Each legacy file becomes a `.txt` named after its first line, in the
//! legacy index's order (files it doesn't list after, newest id first).
//! The legacy files then go to `<state dir>/legacy-backup/`, never deleted.
//! A file that fails to convert stays where it is, so the next start tries
//! it again; one that converted is gone from the folder, so a second run
//! has nothing to do.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;

use crate::files;
use crate::id::CalculationId;
use crate::naming::{self, Taken};
use crate::state;

const LEGACY_EXTENSION: &str = "numi";
const LEGACY_INDEX: &str = "index.json";
const BACKUP: &str = "legacy-backup";
/// Legacy ids were milliseconds since 1970 in lowercase hex.
const MAX_LEGACY_ID: usize = 32;

#[derive(Debug, Default, Deserialize)]
struct LegacyIndex {
    order: Vec<String>,
    #[serde(default)]
    last_open: Option<String>,
}

/// Converts the legacy calculations in `folder`, if it has any, and
/// returns their new names in order (newest first) and the one open last.
pub(crate) fn run(folder: &Path, state_dir: &Path) -> Option<state::Folder> {
    let legacy = legacy_ids(folder);
    if legacy.is_empty() {
        return None;
    }
    let index_path = folder.join(LEGACY_INDEX);
    let index = read_index(&index_path, &legacy);
    tracing::info!(count = legacy.len(), folder = %folder.display(), "moving calculations to named text files");
    let has_legacy_index = index.is_some();
    let index = index.unwrap_or_default();
    let mut taken = Taken::new(files::names(folder).iter().map(String::as_str));
    let mut renamed: Vec<(String, CalculationId)> = Vec::new();
    for hex in legacy_order(&legacy, &index) {
        match convert(folder, state_dir, &hex, &mut taken) {
            Ok(id) => renamed.push((hex, id)),
            Err(error) => {
                tracing::error!(%error, id = hex, "couldn't convert a calculation; it stays as it is");
            }
        }
    }
    if renamed.len() == legacy.len()
        && has_legacy_index
        && let Err(error) = back_up(state_dir, &index_path)
    {
        tracing::error!(%error, "couldn't move the old index out of the folder");
    }
    let last_open = index.last_open.and_then(|last| {
        renamed
            .iter()
            .find(|(hex, _)| *hex == last)
            .map(|(_, id)| id.clone())
    });
    Some(state::Folder {
        order: renamed.into_iter().map(|(_, id)| id).collect(),
        last_open,
    })
}

/// Writes the legacy calculation `hex` as a named `.txt`, then moves the
/// legacy file to the backup. Uses `taken` to avoid occupied names in `folder`
/// and puts the backup in `state_dir`. Returns the new calculation ID.
///
/// # Errors
/// Returns an error if either step fails and attempts to undo a partial conversion.
fn convert(
    folder: &Path,
    state_dir: &Path,
    hex: &str,
    taken: &mut Taken,
) -> io::Result<CalculationId> {
    let source = folder.join(format!("{hex}.{LEGACY_EXTENSION}"));
    let (text, _) = files::read(&source)?;
    let (id, stamp) = files::create(
        folder,
        &naming::stem_for(&text),
        &text,
        taken,
        naming::numbered,
    )?;
    if let Err(error) = back_up(state_dir, &source) {
        files::rollback_install(&folder.join(id.as_str()), stamp);
        return Err(error);
    }
    Ok(id)
}

/// Moves `file` into `<state dir>/legacy-backup/`, beside any earlier one
/// of the same name rather than over it.
///
/// # Errors
/// Returns an error if the backup folder or file cannot be created.
fn back_up(state_dir: &Path, file: &Path) -> io::Result<()> {
    let backup = state_dir.join(BACKUP);
    fs::create_dir_all(&backup)?;
    let name = file
        .file_name()
        .ok_or_else(|| io::Error::other(format!("not a file: {}", file.display())))?;
    for attempt in 0..1000 {
        let mut candidate = name.to_owned();
        if attempt != 0 {
            candidate.push(format!(".{attempt}"));
        }
        match files::move_file(file, &backup.join(candidate)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free backup name for {}", file.display()),
    ))
}

/// Lists the hexadecimal IDs of regular legacy files in `folder`.
fn legacy_ids(folder: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != LEGACY_EXTENSION || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let stem = path.file_stem()?.to_str()?;
            is_legacy_id(stem).then(|| stem.to_owned())
        })
        .collect()
}

/// Returns whether `value` is a nonempty hexadecimal legacy ID within the byte limit.
fn is_legacy_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_LEGACY_ID
        && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads the index at `path` if it refers to one of the files in `legacy`.
fn read_index(path: &Path, legacy: &[String]) -> Option<LegacyIndex> {
    let (text, _) = files::read(path)
        .inspect_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, path = %path.display(), "couldn't read the old index; leaving it");
            }
        })
        .ok()?;
    let index: LegacyIndex = serde_json::from_str(&text)
        .inspect_err(|error| tracing::warn!(%error, path = %path.display(), "an index.json that isn't Numero's old one; leaving it"))
        .ok()?;
    let present: HashSet<&str> = legacy.iter().map(String::as_str).collect();
    index
        .order
        .iter()
        .chain(index.last_open.iter())
        .any(|hex| present.contains(hex.as_str()))
        .then_some(index)
}

/// The index's order, then the files it doesn't list, newest id first.
fn legacy_order(legacy: &[String], index: &LegacyIndex) -> Vec<String> {
    let present: HashSet<&str> = legacy.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let listed: Vec<String> = index
        .order
        .iter()
        .filter(|hex| present.contains(hex.as_str()) && seen.insert(hex.as_str()))
        .cloned()
        .collect();
    let mut unlisted: Vec<String> = legacy
        .iter()
        .filter(|hex| !seen.contains(hex.as_str()))
        .cloned()
        .collect();
    unlisted.sort_by_cached_key(|hex| {
        let significant = hex.trim_start_matches('0');
        std::cmp::Reverse((
            significant.len(),
            significant.to_ascii_lowercase(),
            hex.clone(),
        ))
    });
    listed.into_iter().chain(unlisted).collect()
}
