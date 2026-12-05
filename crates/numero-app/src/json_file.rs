//! The app's own JSON files, the settings and the window's frame: read
//! whole, and replaced whole on saving.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The value kept in the file at `path`, or `None` when there is no file or
/// it can't be used, which is logged. A file that doesn't parse is copied
/// beside itself as `<name>.json.bad`; [`save`] won't replace it without
/// that copy.
pub(crate) fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::error!(%error, path = %path.display(), "couldn't read the file");
            return None;
        }
    };
    serde_json::from_slice(&bytes)
        .inspect_err(|error| {
            tracing::error!(%error, path = %path.display(), "the file doesn't parse; not using it");
            if let Err(error) = copy_aside(path) {
                tracing::error!(%error, path = %path.display(), "couldn't keep a copy of the unreadable file");
            }
        })
        .ok()
}

/// Copies the file at `path` to `<name>.json.bad` beside it, replacing an
/// older copy.
///
/// # Errors
///
/// When the copy can't be written.
fn copy_aside(path: &Path) -> io::Result<()> {
    let aside = path.with_extension("json.bad");
    fs::copy(path, &aside)?;
    tracing::warn!(path = %aside.display(), "kept a copy of the unreadable file");
    Ok(())
}

/// Makes sure replacing the file at `path` loses nothing: a file that is
/// there and doesn't parse as a `T` is copied aside first.
///
/// # Errors
///
/// When the file is there and can't be read, or can't be copied.
fn keep_unreadable<T: DeserializeOwned>(path: &Path) -> io::Result<()> {
    match fs::read(path) {
        Ok(bytes) if serde_json::from_slice::<T>(&bytes).is_err() => copy_aside(path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Writes `value` to the file at `path`, making its folder if needed. The
/// new file is on disk before it takes the old one's place in one step, so a
/// reader never sees half of it and a power cut leaves one of the two.
///
/// # Errors
///
/// When the folder or the file can't be written, `value` has no JSON form,
/// or the file there is unreadable and no copy of it can be kept.
pub(crate) fn save<T: Serialize + DeserializeOwned>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    keep_unreadable::<T>(path)?;
    let json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    let mut file = File::create(&temporary)?;
    file.write_all(&json)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}
