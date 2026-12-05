//! The app's own JSON files, the settings and the window's frame: read
//! whole, and replaced whole on saving. [`replace`] writes the app's other
//! files, exports and the autostart entry, the same way.

use std::fs::{self, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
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
    replace(
        &aside,
        &fs::read(path)?,
        Some(fs::metadata(path)?.permissions()),
    )?;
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
    replace(path, &json, None)
}

/// Puts a file holding `bytes` at `path`, in the place of whatever has that
/// name, a link included. It is written under a new name of its own beside
/// `path`, with `permissions` or else those of any new file, and is on disk
/// before it is renamed.
///
/// # Errors
///
/// When the file can't be written or renamed.
pub(crate) fn replace(
    path: &Path,
    bytes: &[u8],
    permissions: Option<Permissions>,
) -> io::Result<()> {
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(folder)?;
    temporary.write_all(bytes)?;
    if let Some(permissions) = permissions {
        temporary.as_file().set_permissions(permissions)?;
    }
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn saving_leaves_what_a_stale_temporary_name_points_to() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        fs::write(&other, "keep me").unwrap();
        symlink(&other, dir.path().join("settings.json.tmp")).unwrap();
        let path = dir.path().join("settings.json");

        save(&path, &1_u32).unwrap();

        assert_eq!(fs::read_to_string(&other).unwrap(), "keep me");
        assert_eq!(load::<u32>(&path), Some(1));
    }

    #[test]
    fn keeping_a_bad_file_leaves_what_an_old_copys_name_points_to() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        fs::write(&other, "keep me").unwrap();
        let aside = dir.path().join("settings.json.bad");
        symlink(&other, &aside).unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "not json").unwrap();

        assert_eq!(load::<u32>(&path), None);

        assert_eq!(fs::read_to_string(&other).unwrap(), "keep me");
        assert_eq!(fs::read_to_string(&aside).unwrap(), "not json");
    }
}
