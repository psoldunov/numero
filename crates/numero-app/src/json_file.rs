//! The app's own JSON files, the settings and the window's frame: read
//! whole, and replaced whole on saving.

use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The value kept in the file at `path`, or `None` when there is no file or
/// it can't be used, which is logged. A file that doesn't parse is first
/// copied beside itself as `<name>.json.bad`, so the next save can't destroy
/// what it held.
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
            copy_aside(path);
        })
        .ok()
}

/// Copies the file at `path` to `<name>.json.bad` beside it, replacing an
/// older copy. A failure is only logged.
fn copy_aside(path: &Path) {
    let aside = path.with_extension("json.bad");
    match fs::copy(path, &aside) {
        Ok(_) => tracing::warn!(path = %aside.display(), "kept a copy of the unreadable file"),
        Err(error) => {
            tracing::error!(%error, path = %aside.display(), "couldn't keep a copy of the unreadable file");
        }
    }
}

/// Writes `value` to the file at `path`, making its folder if needed. The
/// new file takes the old one's place in one step, so a reader never sees
/// half of it.
///
/// # Errors
///
/// When the folder or the file can't be written, or `value` has no JSON form.
pub(crate) fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, json)?;
    fs::rename(&temporary, path)
}
