//! Reading, writing and moving the files in a folder.

use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustix::fs::{CWD, Gid, Mode, OFlags, RenameFlags, fchown, open, renameat_with};
use tempfile::{NamedTempFile, TempDir};

use crate::id::CalculationId;
use crate::naming::{self, Taken};

/// Maximum size of a calculation or legacy index.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// The file identity and attributes used to skip rereading a calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub modified: SystemTime,
    changed: (i64, i64),
    len: u64,
    device: u64,
    inode: u64,
}

/// Returns the identity, size and timestamps in `metadata`, if available.
pub(crate) fn stamp(metadata: &Metadata) -> Option<Stamp> {
    Some(Stamp {
        modified: metadata.modified().ok()?,
        changed: (metadata.ctime(), metadata.ctime_nsec()),
        len: metadata.len(),
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

/// A calculation's file as the folder lists it.
#[derive(Debug)]
pub(crate) struct OnDisk {
    pub id: CalculationId,
    pub stamp: Option<Stamp>,
}

/// Lists the regular, visible calculation files in `folder`.
///
/// # Errors
/// Returns an error when the listing is incomplete. An entry that vanishes
/// after listing is treated as absent.
pub(crate) fn calculations(folder: &Path) -> io::Result<Vec<OnDisk>> {
    let mut calculations = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| CalculationId::try_from(name).ok())
        else {
            continue;
        };
        match entry.metadata() {
            Ok(metadata) if metadata.is_file() => calculations.push(OnDisk {
                id,
                stamp: stamp(&metadata),
            }),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(calculations)
}

/// Returns every entry name in `folder` that can be represented as text.
pub(crate) fn names(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Opens the regular file at `path` without following symbolic links or waiting on pipes.
///
/// # Errors
/// Returns an error if opening or checking the file fails, or if it is not regular.
fn open_regular(path: &Path) -> io::Result<File> {
    let file = File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ))
    }
}

/// Reads the UTF-8 text and initial stamp of a regular file at `path`.
///
/// # Errors
/// Returns an error for an invalid path, unreadable file, invalid UTF-8 or excess size.
pub(crate) fn read(path: &Path) -> io::Result<(String, Option<Stamp>)> {
    let file = open_regular(path)?;
    let metadata = file.metadata()?;
    let mut bytes = Vec::new();
    if metadata.len() <= MAX_FILE_BYTES {
        let count = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if count as u64 <= MAX_FILE_BYTES {
            let text = String::from_utf8(bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))?;
            return Ok((text, stamp(&metadata)));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("file exceeds the limit of {MAX_FILE_BYTES} bytes"),
    ))
}

/// Returns a unique hidden temporary file in `folder` with `text` written and
/// synced. Preserves the group and permissions in `replaced` when supplied.
/// New files use the process umask.
///
/// # Errors
/// Returns an error if the text exceeds the file size limit or staging fails.
fn staged_text(
    folder: &Path,
    text: &str,
    replaced: Option<&Metadata>,
) -> io::Result<NamedTempFile> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("calculation exceeds the limit of {MAX_FILE_BYTES} bytes"),
        ));
    }
    let mut builder = tempfile::Builder::new();
    if replaced.is_none() {
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut temporary = builder.tempfile_in(folder)?;
    let written = temporary.write_all(text.as_bytes()).and_then(|()| {
        if let Some(metadata) = replaced {
            let file = temporary.as_file();
            if file.metadata()?.gid() != metadata.gid() {
                fchown(file, None, Some(Gid::from_raw(metadata.gid())))?;
            }
            file.set_permissions(metadata.permissions())?;
        }
        temporary.as_file().sync_all()
    });
    if let Err(error) = written {
        close(temporary);
        return Err(error);
    }
    Ok(temporary)
}

/// Installs `text` at an available `id` in `folder` and returns its stamp.
///
/// # Errors
/// Returns `AlreadyExists` if the name is taken, or an error if staging or installation fails.
pub(crate) fn write_new(
    folder: &Path,
    id: &CalculationId,
    text: &str,
) -> io::Result<Option<Stamp>> {
    let installed = install_new(staged_text(folder, text, None)?, &folder.join(id.as_str()))?;
    Ok(installed.metadata().ok().as_ref().and_then(stamp))
}

/// Replaces the calculation at `id` in `folder` with `text`. Returns its stamp
/// and, on filesystems with atomic exchange, a recovery path if the displaced
/// file cannot be verified against `expected`.
///
/// # Errors
/// Returns an error when staging, exchange or exclusive recreation fails.
pub(crate) fn replace(
    folder: &Path,
    id: &CalculationId,
    text: &str,
    expected: &str,
) -> io::Result<(Option<Stamp>, Option<PathBuf>)> {
    replace_with_exchange(folder, id, text, expected, |from, to| {
        renameat_with(CWD, from, CWD, to, RenameFlags::EXCHANGE)
    })
}

/// Stages `text` with the group and permissions of `id` in `folder` and installs
/// it using `exchange`, falling back to an ordinary rename when necessary.
/// Returns the new stamp and a recovery path if the displaced text differs from `expected`.
///
/// # Errors
/// Returns an error if checking permissions, staging or installation fails.
fn replace_with_exchange(
    folder: &Path,
    id: &CalculationId,
    text: &str,
    expected: &str,
    exchange: impl FnOnce(&Path, &Path) -> rustix::io::Result<()>,
) -> io::Result<(Option<Stamp>, Option<PathBuf>)> {
    let target = folder.join(id.as_str());
    let replaced = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata.is_file().then_some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let staging = tempfile::tempdir_in(folder)?;
    let temporary = staged_text(staging.path(), text, replaced.as_ref())?;
    let staged = staging.path().join(id.as_str());
    let file = temporary.persist(&staged).map_err(|error| {
        close(error.file);
        error.error
    })?;
    let recovery = match exchange(&staged, &target) {
        Ok(()) => {
            let staging = staging.keep();
            if read(&staged).is_ok_and(|(displaced, _)| displaced == expected) {
                remove_staged_file(&staged);
                remove_staging_directory(&staging);
                None
            } else {
                Some(staged)
            }
        }
        Err(error) => {
            let installed = match flagged_rename_error(error).kind() {
                io::ErrorKind::NotFound => rename_exclusive(&staged, &target),
                io::ErrorKind::Unsupported => fs::rename(&staged, &target),
                _ => Err(error.into()),
            };
            close_directory(staging);
            installed?;
            None
        }
    };
    Ok((file.metadata().ok().as_ref().and_then(stamp), recovery))
}

/// Classifies a flagged rename error, normalizing platform-specific errors
/// for an unavailable rename operation and preserving other errors.
fn flagged_rename_error(error: rustix::io::Errno) -> io::Error {
    use rustix::io::Errno;

    if [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&error) {
        io::Error::new(io::ErrorKind::Unsupported, error)
    } else {
        error.into()
    }
}

/// Renames `from` to an unoccupied `to`.
///
/// # Errors
/// Returns an error if the rename fails or `to` is already taken.
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    finish_exclusive_rename(
        from,
        to,
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE),
    )
}

/// Returns the result of an exclusive rename from `from` to `to`, falling back
/// to ordinary filesystem operations when the rename flag is unsupported.
///
/// # Errors
/// Returns an error if the rename or fallback fails.
fn finish_exclusive_rename(
    from: &Path,
    to: &Path,
    renamed: rustix::io::Result<()>,
) -> io::Result<()> {
    match renamed.map_err(flagged_rename_error) {
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            link_then_remove(from, to, |from, to| fs::hard_link(from, to))
        }
        result => result,
    }
}

/// Moves `from` to an unoccupied `to` using `link`. If hard links are
/// unsupported, checks the destination before a plain rename. A file created
/// by another process between that check and the rename can be overwritten.
///
/// # Errors
/// Returns an error if the destination is occupied or the move fails.
/// A failed removal rolls back the new link where possible.
fn link_then_remove(
    from: &Path,
    to: &Path,
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let source = fs::symlink_metadata(from)?;
    if let Err(error) = link(from, to) {
        use rustix::io::Errno;

        let unavailable = error
            .raw_os_error()
            .map(Errno::from_raw_os_error)
            .is_some_and(|code| {
                [Errno::PERM, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&code)
            });
        if !unavailable {
            return Err(error);
        }
        return match fs::symlink_metadata(to) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
            Err(error) => Err(error),
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        };
    }
    let installed = fs::symlink_metadata(to)
        .ok()
        .filter(|metadata| metadata.dev() == source.dev() && metadata.ino() == source.ino())
        .as_ref()
        .and_then(stamp);
    if let Err(error) = remove_source(from, &source) {
        rollback_install(to, installed);
        return Err(error);
    }
    Ok(())
}

/// Takes `from` into private staging, removes it only if its identity, text
/// attributes and permissions match `expected`, and restores a mismatch.
/// Returns an error on a changed source or failed staging or removal.
fn remove_source(from: &Path, expected: &Metadata) -> io::Result<()> {
    let folder = from
        .parent()
        .ok_or_else(|| io::Error::other("missing source folder"))?;
    let staging = tempfile::tempdir_in(folder)?;
    let held = staging.path().join("source");
    fs::rename(from, &held)?;
    let staging = staging.keep();
    let matches = fs::symlink_metadata(&held).is_ok_and(|actual| {
        actual.dev() == expected.dev()
            && actual.ino() == expected.ino()
            && actual.len() == expected.len()
            && actual.modified().ok() == expected.modified().ok()
            && actual.mode() == expected.mode()
            && actual.uid() == expected.uid()
            && actual.gid() == expected.gid()
    });
    let result = if matches {
        fs::remove_file(&held)
    } else {
        Err(io::Error::other("source calculation changed during move"))
    };
    if result.is_err()
        && let Err(error) = rename_exclusive(&held, from)
    {
        tracing::warn!(%error, path = %held.display(), "kept the intervening calculation for recovery");
        return Err(error);
    }
    remove_staging_directory(&staging);
    result
}

/// Installs `temporary` at an unoccupied `target` and returns its open file.
///
/// # Errors
/// Returns an error if the target is occupied or installation fails.
fn install_new(temporary: NamedTempFile, target: &Path) -> io::Result<File> {
    let mut temporary = temporary;
    if let Err(error) = rename_exclusive(temporary.path(), target) {
        close(temporary);
        return Err(error);
    }
    temporary.disable_cleanup(true);
    Ok(temporary.into_file())
}

/// Removes an owned temporary file and logs a cleanup failure.
fn close(temporary: NamedTempFile) {
    let path = temporary.path().to_owned();
    if let Err(error) = temporary.close() {
        tracing::warn!(%error, path = %path.display(), "couldn't remove a temporary file");
    }
}

/// Removes an owned staging directory and logs a cleanup failure.
fn close_directory(staging: TempDir) {
    let path = staging.path().to_owned();
    if let Err(error) = staging.close() {
        tracing::warn!(%error, path = %path.display(), "couldn't remove a staging directory");
    }
}

/// Removes the verified file at the staging path and logs cleanup failures.
fn remove_staged_file(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        tracing::warn!(%error, path = %path.display(), "couldn't remove a staged file");
    }
}

/// Removes the staging directory at the supplied path if empty.
pub(crate) fn remove_staging_directory(path: &Path) {
    if let Err(error) = fs::remove_dir(path) {
        tracing::warn!(%error, path = %path.display(), "couldn't remove a staging directory");
    }
}

/// Installs `text` under the first available name in `folder` based on `stem` and
/// `suffix`, updating `taken` and returning the name and stamp.
///
/// # Errors
/// Returns an error if staging or writing fails, or every candidate is taken.
pub(crate) fn create(
    folder: &Path,
    stem: &str,
    text: &str,
    taken: &mut Taken,
    suffix: impl Fn(u32) -> String,
) -> io::Result<(CalculationId, Option<Stamp>)> {
    naming::install(stem, taken, suffix, |id| write_new(folder, id, text))
}

/// Moves the file at `from` to an unoccupied `to`, across file systems too.
///
/// # Errors
/// Returns an error if the move fails or `to` is already taken.
pub(crate) fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    match rename_exclusive(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(from, to),
        result => result,
    }
}

/// Copies `from` to an unoccupied `to` and removes the source, preserving file permissions.
///
/// # Errors
/// Returns an error if the copy, install, or source removal fails. If source
/// removal fails, rolls back the installed copy where possible.
fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    copy_then_remove_with(from, to, || {})
}

/// Copies `from` to `to`, calls `installed_hook` after installation, and removes
/// the source. Returns an error when copying, installation or removal fails.
fn copy_then_remove_with(from: &Path, to: &Path, installed_hook: impl FnOnce()) -> io::Result<()> {
    let folder = to
        .parent()
        .ok_or_else(|| io::Error::other("missing destination folder"))?;
    let mut temporary = NamedTempFile::new_in(folder)?;
    let mut source = open_regular(from)?;
    let original = source.metadata()?;
    let copied = (|| {
        io::copy(&mut source, &mut temporary)?;
        let file = temporary.as_file();
        if file.metadata()?.gid() != original.gid() {
            fchown(file, None, Some(Gid::from_raw(original.gid())))?;
        }
        file.set_permissions(original.permissions())?;
        temporary.as_file().sync_all()
    })();
    if let Err(error) = copied {
        close(temporary);
        return Err(error);
    }
    let installed = install_new(temporary, to)?
        .metadata()
        .ok()
        .as_ref()
        .and_then(stamp);
    installed_hook();
    let unchanged = fs::symlink_metadata(from).ok().as_ref().and_then(stamp) == stamp(&original);
    let removed = if unchanged {
        remove_source(from, &original)
    } else {
        Err(io::Error::other("source calculation changed during move"))
    };
    if let Err(error) = removed {
        rollback_install(to, installed);
        return Err(error);
    }
    Ok(())
}

/// Rolls back an installation at the target when its stamp matches the
/// installed file. If the file changes during rollback, restores or preserves
/// the intervening version and logs the recovery path on failure.
pub(crate) fn rollback_install(target: &Path, installed: Option<Stamp>) {
    let Some(installed) = installed else {
        return;
    };
    if Some(installed) != fs::symlink_metadata(target).ok().as_ref().and_then(stamp) {
        return;
    }
    if let Err(error) = rollback_matching(target, installed) {
        tracing::warn!(%error, path = %target.display(), "couldn't roll back an installed calculation");
    }
}

/// Takes the file at `target` into private staging and checks that its inode,
/// size and mtime match `installed`. The rename itself can change ctime.
/// Restores the staged file if it differs.
///
/// # Errors
/// Returns an error if staging or restoring the file fails.
fn rollback_matching(target: &Path, installed: Stamp) -> io::Result<()> {
    let folder = target
        .parent()
        .ok_or_else(|| io::Error::other("missing destination folder"))?;
    let staging = tempfile::tempdir_in(folder)?;
    let held = staging.path().join("rollback");
    fs::rename(target, &held)?;
    let staging = staging.keep();
    let matches_installation = fs::symlink_metadata(&held)
        .ok()
        .as_ref()
        .and_then(stamp)
        .is_some_and(|held| {
            held.device == installed.device
                && held.inode == installed.inode
                && held.len == installed.len
                && held.modified == installed.modified
        });
    if matches_installation {
        remove_staged_file(&held);
    } else if let Err(error) = rename_exclusive(&held, target) {
        tracing::warn!(%error, path = %held.display(), "kept the intervening calculation for recovery");
        return Err(error);
    }
    remove_staging_directory(&staging);
    Ok(())
}

#[cfg(test)]
mod tests;
