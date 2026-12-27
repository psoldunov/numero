use std::os::unix::fs::PermissionsExt;

use super::*;

#[test]
fn staged_removal_restores_a_mismatch_and_reports_it_was_not_removed() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("target.txt");
    fs::write(&target, "theirs").unwrap();
    assert!(!remove_matching(&target, |_| false).unwrap());
    assert_eq!(fs::read_to_string(&target).unwrap(), "theirs");
    assert_eq!(names(folder.path()), ["target.txt"]);
}

#[test]
fn copied_mode_keeps_permissions_when_the_group_is_kept() {
    assert_eq!(copied_mode(0o6754, true), 0o6754);
}

#[test]
fn copied_mode_removes_only_group_access_when_the_group_is_refused() {
    assert_eq!(copied_mode(0o6754, false), 0o6704);
    assert_eq!(copied_mode(0o640, false), 0o600);
}

#[test]
fn linking_moves_an_in_place_edit_with_its_inode() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source.txt");
    let target = folder.path().join("target.txt");
    fs::write(&source, "original").unwrap();
    link_then_remove(&source, &target, |from, to| {
        fs::hard_link(from, to)?;
        fs::write(from, "edited in place")
    })
    .unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read_to_string(&target).unwrap(), "edited in place");
    assert_eq!(names(folder.path()), ["target.txt"]);
}

#[test]
fn copying_keeps_the_sources_group() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source.txt");
    let target_folder = folder.path().join("destination");
    fs::create_dir(&target_folder).unwrap();
    fs::write(&source, "private calculation").unwrap();
    let file = File::open(&source).unwrap();
    let destination_gid = fs::metadata(&target_folder).unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    assert!(groups.status.success());
    let groups = String::from_utf8(groups.stdout).unwrap();
    let Some(group) = groups
        .split_whitespace()
        .map(|g| g.parse::<u32>().unwrap())
        .find(|g| *g != destination_gid)
    else {
        eprintln!("group preservation requires two groups; not exercised on this host");
        return;
    };
    fchown(&file, None, Some(Gid::from_raw(group))).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o640))
        .unwrap();
    let target = target_folder.join("target.txt");
    copy_then_remove(&source, &target).unwrap();
    assert_eq!(fs::metadata(target).unwrap().gid(), group);
}

#[test]
fn copying_preserves_a_changed_source() {
    for replace in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source.txt");
        let target = folder.path().join("target.txt");
        fs::write(&source, "original").unwrap();
        let result = copy_then_remove_with(&source, &target, || {
            if replace {
                let replacement = folder.path().join("replacement");
                fs::write(&replacement, "theirs").unwrap();
                fs::rename(replacement, &source).unwrap();
            } else {
                fs::write(&source, "edited in place").unwrap();
            }
        });
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(&source).unwrap(),
            if replace { "theirs" } else { "edited in place" }
        );
        assert!(!target.exists());
    }
}

#[test]
fn linking_preserves_a_replaced_source() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source.txt");
    let target = folder.path().join("target.txt");
    fs::write(&source, "original").unwrap();
    let result = link_then_remove(&source, &target, |from, to| {
        fs::hard_link(from, to)?;
        let replacement = folder.path().join("replacement");
        fs::write(&replacement, "theirs")?;
        fs::rename(replacement, from)
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&source).unwrap(), "theirs");
    assert!(!target.exists());
}

#[test]
fn oversized_calculation_cannot_replace_the_existing_file() {
    let folder = tempfile::tempdir().unwrap();
    let id = CalculationId::try_from("Rent.txt").unwrap();
    let target = folder.path().join(id.as_str());
    fs::write(&target, "old").unwrap();
    let too_large = "x".repeat(8 * 1024 * 1024 + 1);

    assert_eq!(
        replace(folder.path(), &id, &too_large, "old")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    assert_eq!(names(folder.path()), ["Rent.txt"]);
}

#[test]
fn replace_without_exchange_overwrites_the_target() {
    let folder = tempfile::tempdir().unwrap();
    let id = CalculationId::try_from("Rent.txt").unwrap();
    let target = folder.path().join(id.as_str());
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();

    for (before, after) in [("old", "first edit"), ("first edit", "second edit")] {
        let (installed, recovery) =
            replace_with_exchange(folder.path(), &id, after, before, |_, _| {
                Err(rustix::io::Errno::INVAL)
            })
            .unwrap();
        assert!(recovery.is_none());
        assert_eq!(fs::read_to_string(&target).unwrap(), after);
        let metadata = fs::metadata(&target).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o644);
        assert_eq!(installed, stamp(&metadata));
        assert_eq!(names(folder.path()), ["Rent.txt"]);
    }
}

#[test]
fn exclusive_rename_without_rename_flags_links_only_an_unoccupied_target() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source");
    let target = folder.path().join("target");
    fs::write(&source, "mine").unwrap();
    fs::write(&target, "theirs").unwrap();
    let rejected = Err(rustix::io::Errno::NOTSUP);

    assert_eq!(
        finish_exclusive_rename(&source, &target, rejected)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
    assert_eq!(fs::read_to_string(&target).unwrap(), "theirs");

    fs::remove_file(&target).unwrap();
    let inode = fs::metadata(&source).unwrap().ino();
    finish_exclusive_rename(&source, &target, rejected).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    assert_eq!(fs::metadata(&target).unwrap().ino(), inode);
    assert!(!source.exists());
}

#[test]
fn exclusive_rename_without_flags_or_links_renames_only_an_unoccupied_target() {
    use rustix::io::Errno;

    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source");
    let target = folder.path().join("target");
    for error in [Errno::PERM, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP] {
        let link = |_: &Path, _: &Path| Err(io::Error::from(error));
        fs::write(&source, "mine").unwrap();
        std::os::unix::fs::symlink("missing", &target).unwrap();
        assert_eq!(
            link_then_remove(&source, &target, link).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_link(&target).unwrap(), Path::new("missing"));
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
        fs::remove_file(&target).unwrap();

        link_then_remove(&source, &target, link).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
        assert!(!source.exists());
        fs::remove_file(&target).unwrap();
    }
}

#[test]
fn unsupported_exchange_errors_are_distinguished_from_permission_errors() {
    use rustix::io::Errno;

    for error in [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP] {
        assert_eq!(
            flagged_rename_error(error).kind(),
            io::ErrorKind::Unsupported
        );
    }
    assert_eq!(
        flagged_rename_error(Errno::ACCESS).kind(),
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

        let (_, recovery) = replace(folder.path(), &id, "local edit", "stale baseline").unwrap();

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
fn copy_or_link_rolls_back_if_it_cannot_unlink_the_source() {
    let folder = tempfile::tempdir().unwrap();
    let parent = folder.path().join("source");
    fs::create_dir(&parent).unwrap();
    let source = parent.join("Rent.txt");
    let target = folder.path().join("Rent.txt");
    fs::write(&source, "mine").unwrap();
    let original = fs::metadata(&parent).unwrap().permissions();
    for move_file in [copy_then_remove, |from: &Path, to: &Path| {
        link_then_remove(from, to, |from, to| fs::hard_link(from, to))
    }] {
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let result = move_file(&source, &target);
        fs::set_permissions(&parent, original.clone()).unwrap();

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&source).unwrap(), "mine");
        assert!(!target.exists());
    }
}
