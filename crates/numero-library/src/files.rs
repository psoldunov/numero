//! Reading, writing and moving the files in a folder.

use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustix::fs::{CWD, Mode, OFlags, RenameFlags, open, renameat_with};
use tempfile::{NamedTempFile, TempDir};

use crate::id::CalculationId;
use crate::naming::{self, Taken};

/// The file identity and attributes used to skip rereading a calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub modified: SystemTime,
    len: u64,
    device: u64,
    inode: u64,
}

/// Returns the identity, size and modification time in `metadata`, if available.
pub(crate) fn stamp(metadata: &Metadata) -> Option<Stamp> {
    Some(Stamp {
        modified: metadata.modified().ok()?,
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

/// Reads the UTF-8 text and initial metadata of the regular calculation at `path`.
///
/// # Errors
/// Returns an error if the path is invalid or the file cannot be read as UTF-8.
pub(crate) fn read(path: &Path) -> io::Result<(String, Option<Stamp>)> {
    let mut file = open_regular(path)?;
    let before = stamp(&file.metadata()?);
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok((text, before))
}

/// Writes and syncs `text` in a unique hidden temporary file in `folder`.
///
/// # Errors
/// Returns an error if staging fails.
fn staged_text(folder: &Path, text: &str) -> io::Result<NamedTempFile> {
    fs::create_dir_all(folder)?;
    let mut temporary = NamedTempFile::new_in(folder)?;
    if let Err(error) = temporary
        .write_all(text.as_bytes())
        .and_then(|()| temporary.as_file().sync_all())
    {
        close(temporary);
        return Err(error);
    }
    Ok(temporary)
}

/// Installs `text` at `id` in `folder` without replacing any file. Returns its stamp.
///
/// # Errors
/// Returns `AlreadyExists` if the name is taken, or an error if staging or installation fails.
pub(crate) fn write_new(
    folder: &Path,
    id: &CalculationId,
    text: &str,
) -> io::Result<Option<Stamp>> {
    let temporary = staged_text(folder, text)?;
    let stamp = temporary.as_file().metadata().ok().as_ref().and_then(stamp);
    temporary
        .persist_noclobber(folder.join(id.as_str()))
        .map_err(|error| {
            close(error.file);
            error.error
        })?;
    Ok(stamp)
}

/// Exchanges the calculation at `id` in `folder` with `text`. Returns the new stamp
/// and a recovery path if the displaced file cannot be verified against `expected`.
///
/// # Errors
/// Returns an error when staging, exchange or exclusive recreation fails.
/// Returns `Unsupported` when the filesystem or kernel rejects atomic exchange.
pub(crate) fn replace(
    folder: &Path,
    id: &CalculationId,
    text: &str,
    expected: &str,
) -> io::Result<(Option<Stamp>, Option<PathBuf>)> {
    let staging = tempfile::tempdir_in(folder)?;
    let temporary = staged_text(staging.path(), text)?;
    let stamp = temporary.as_file().metadata().ok().as_ref().and_then(stamp);
    let staged = staging.path().join(id.as_str());
    temporary.persist(&staged).map_err(|error| {
        close(error.file);
        error.error
    })?;
    match renameat_with(
        CWD,
        &staged,
        CWD,
        folder.join(id.as_str()),
        RenameFlags::EXCHANGE,
    ) {
        Ok(()) => {}
        Err(rustix::io::Errno::NOENT) => {
            let installed = renameat_with(
                CWD,
                &staged,
                CWD,
                folder.join(id.as_str()),
                RenameFlags::NOREPLACE,
            );
            close_directory(staging);
            installed?;
            return Ok((stamp, None));
        }
        Err(error) => {
            close_directory(staging);
            return Err(exchange_error(error));
        }
    }
    let staging = staging.keep();
    let recovery = if read(&staged).is_ok_and(|(displaced, _)| displaced == expected) {
        remove_staged_file(&staged);
        remove_staging_directory(&staging);
        None
    } else {
        Some(staged)
    };
    Ok((stamp, recovery))
}

/// Classifies an exchange syscall error, normalizing platform-specific errors
/// for an unavailable exchange operation and preserving other errors.
fn exchange_error(error: rustix::io::Errno) -> io::Error {
    use rustix::io::Errno;

    if [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP].contains(&error) {
        io::Error::new(io::ErrorKind::Unsupported, error)
    } else {
        error.into()
    }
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
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(rustix::io::Errno::XDEV) => copy_then_remove(from, to),
        result => Ok(result?),
    }
}

/// Copies `from` to an unoccupied `to` and removes the source, preserving file permissions.
///
/// # Errors
/// Returns an error if the copy, install, or source removal fails. If source
/// removal fails, rolls back the installed copy where possible.
fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    let folder = to
        .parent()
        .ok_or_else(|| io::Error::other("missing destination folder"))?;
    let mut temporary = NamedTempFile::new_in(folder)?;
    let copied = (|| {
        let mut source = open_regular(from)?;
        io::copy(&mut source, &mut temporary)?;
        temporary
            .as_file()
            .set_permissions(source.metadata()?.permissions())?;
        temporary.as_file().sync_all()
    })();
    if let Err(error) = copied {
        close(temporary);
        return Err(error);
    }
    let installed = temporary.persist_noclobber(to).map_err(|error| {
        close(error.file);
        error.error
    })?;
    if let Err(error) = fs::remove_file(from) {
        rollback_install(to, installed.metadata().ok().as_ref().and_then(stamp));
        return Err(error);
    }
    Ok(())
}

/// Rolls back an installation at the target when its stamp matches the
/// installed file. If the file changes during rollback, restores or preserves
/// the intervening version and logs the recovery path on failure.
pub(crate) fn rollback_install(target: &Path, installed: Option<Stamp>) {
    if installed.is_none()
        || installed != fs::symlink_metadata(target).ok().as_ref().and_then(stamp)
    {
        return;
    }
    if let Err(error) = rollback_matching(target, installed) {
        tracing::warn!(%error, path = %target.display(), "couldn't roll back an installed calculation");
    }
}

/// Takes the file at the target into private staging before comparing its
/// stamp with the installation. Restores it if it differs.
///
/// # Errors
/// Returns an error if staging or restoring the file fails.
fn rollback_matching(target: &Path, installed: Option<Stamp>) -> io::Result<()> {
    let folder = target
        .parent()
        .ok_or_else(|| io::Error::other("missing destination folder"))?;
    let staging = tempfile::tempdir_in(folder)?;
    let held = staging.path().join("rollback");
    renameat_with(CWD, target, CWD, &held, RenameFlags::NOREPLACE)?;
    let staging = staging.keep();
    if installed == fs::symlink_metadata(&held).ok().as_ref().and_then(stamp) {
        remove_staged_file(&held);
    } else if let Err(error) = renameat_with(CWD, &held, CWD, target, RenameFlags::NOREPLACE) {
        tracing::warn!(%error, path = %held.display(), "kept the intervening calculation for recovery");
        return Err(error.into());
    }
    remove_staging_directory(&staging);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn unsupported_exchange_errors_are_distinguished_from_permission_errors() {
        use rustix::io::Errno;

        for error in [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP] {
            assert_eq!(exchange_error(error).kind(), io::ErrorKind::Unsupported);
        }
        assert_eq!(
            exchange_error(Errno::ACCESS).kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn exchange_keeps_the_displaced_bytes_when_they_do_not_match() {
        let folder = tempfile::tempdir().unwrap();
        let id = CalculationId::try_from("Rent.txt").unwrap();
        let target = folder.path().join(id.as_str());
        for bytes in [b"newer text".as_slice(), &[0xff, 0x00]] {
            fs::write(&target, bytes).unwrap();

            let (_, recovery) =
                replace(folder.path(), &id, "local edit", "stale baseline").unwrap();

            assert_eq!(fs::read_to_string(&target).unwrap(), "local edit");
            assert_eq!(fs::read(recovery.unwrap()).unwrap(), bytes);
        }
    }

    #[test]
    fn exchange_recreates_a_calculation_removed_after_the_baseline_read() {
        let folder = tempfile::tempdir().unwrap();
        let id = CalculationId::try_from("Rent.txt").unwrap();

        let (_, recovery) = replace(folder.path(), &id, "local edit", "stale baseline").unwrap();

        assert!(recovery.is_none());
        assert_eq!(
            fs::read_to_string(folder.path().join(id.as_str())).unwrap(),
            "local edit"
        );
    }

    #[test]
    fn move_keeps_an_existing_destination_and_the_source() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source");
        let target = folder.path().join("target");
        fs::write(&source, "mine").unwrap();
        fs::write(&target, "theirs").unwrap();

        assert_eq!(
            move_file(&source, &target).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&target).unwrap(), "theirs");
    }

    #[test]
    fn rollback_leaves_a_replacement_at_the_installation_path() {
        let folder = tempfile::tempdir().unwrap();
        let id = CalculationId::try_from("Rent.txt").unwrap();
        let target = folder.path().join(id.as_str());
        let installed = write_new(folder.path(), &id, "mine").unwrap();
        let replacement = folder.path().join("replacement");
        fs::write(&replacement, "theirs").unwrap();
        fs::rename(replacement, &target).unwrap();

        rollback_install(&target, installed);

        assert_eq!(fs::read_to_string(&target).unwrap(), "theirs");
    }

    #[test]
    fn copy_rolls_back_if_it_cannot_unlink_the_source() {
        let folder = tempfile::tempdir().unwrap();
        let parent = folder.path().join("source");
        fs::create_dir(&parent).unwrap();
        let source = parent.join("Rent.txt");
        let target = folder.path().join("Rent.txt");
        fs::write(&source, "mine").unwrap();
        let original = fs::metadata(&parent).unwrap().permissions();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let result = copy_then_remove(&source, &target);
        fs::set_permissions(&parent, original).unwrap();

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
        assert!(!target.exists());
    }
}
