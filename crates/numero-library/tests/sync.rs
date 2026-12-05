mod common;

use std::fs;
use std::sync::mpsc;
use std::time::Duration;

use common::{Setup, id, ids};
use numero_library::{Changes, Saved, watch};

/// Checks that saves, creates and deletes made by the library leave the next scan empty.
#[test]
fn the_librarys_own_writes_are_never_reported() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    library.save(&rent, "Rent\n1200").unwrap();
    library.create("Food").unwrap();
    library.delete(&id("Food.txt")).unwrap();

    assert_eq!(library.rescan(), Changes::default());
    assert!(library.rescan().is_empty());
}

/// Checks that a scan reports external additions, edits and removals and persists the new order.
#[test]
fn rescan_picks_up_external_adds_modifications_and_deletions() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let food = library.create("Food").unwrap();

    setup.write_external("From the Mac.txt", "From the Mac\n5 + 5");
    setup.write_external("Rent.txt", "Rent\n1300");
    fs::remove_file(setup.folder().join("Food.txt")).unwrap();
    let changes = library.rescan();

    assert_eq!(changes.added, vec![id("From the Mac.txt")]);
    assert_eq!(changes.removed, vec![food]);
    assert_eq!(changes.modified, vec![rent.clone()]);
    assert_eq!(ids(&library), vec!["From the Mac.txt", "Rent.txt"]);
    assert_eq!(ids(&setup.open()), vec!["From the Mac.txt", "Rent.txt"]);
}

/// Checks that each external edit is reported once and that loading accepts it.
#[test]
fn an_external_change_is_reported_once_until_it_changes_again() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();

    setup.write_external("Rent.txt", "Rent\n1300");
    assert_eq!(library.rescan().modified, vec![rent.clone()]);
    assert!(library.rescan().is_empty());

    setup.write_external("Rent.txt", "Rent\n1400");
    assert_eq!(library.rescan().modified, vec![rent.clone()]);

    assert_eq!(library.load(&rent).unwrap(), "Rent\n1400");
    assert!(library.rescan().is_empty());
}

/// Saves a numbered copy on each conflicting write until a load accepts the changed text.
#[test]
fn saving_after_an_external_change_writes_a_conflict_copy() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("Older").unwrap();
    let rent = library.create("Rent").unwrap();
    library.create("Newer").unwrap();
    setup.write_external("Rent.txt", "Rent\nfrom the Mac");

    let saved = library.save(&rent, "Rent\nmine").unwrap();

    let copy = id("Rent (conflict).txt");
    assert_eq!(saved, Saved::Conflict { copy: copy.clone() });
    assert_eq!(setup.read("Rent.txt"), "Rent\nfrom the Mac");
    assert_eq!(setup.read("Rent (conflict).txt"), "Rent\nmine");
    assert_eq!(
        ids(&library),
        vec!["Newer.txt", "Rent (conflict).txt", "Rent.txt", "Older.txt"]
    );
    assert_eq!(setup.open().open_last("").unwrap().0, copy);
    assert_eq!(library.rescan().modified, vec![rent.clone()]);

    let again = library.save(&rent, "Rent\nmine again").unwrap();
    assert_eq!(
        again,
        Saved::Conflict {
            copy: id("Rent (conflict 2).txt")
        }
    );

    library.load(&rent).unwrap();
    assert_eq!(library.save(&rent, "Rent\nmerged").unwrap(), Saved::Written);
    assert_eq!(setup.read("Rent.txt"), "Rent\nmerged");
}

/// Checks that saving local edits preserves invalid UTF-8 and oversized replacements.
#[test]
fn saving_after_an_unreadable_replacement_preserves_both_versions() {
    let oversized = vec![b'x'; 8 * 1024 * 1024 + 1];
    for replacement in [[0xff].as_slice(), oversized.as_slice()] {
        let setup = Setup::new();
        setup.write_external("Rent.txt", "Rent");
        let mut library = setup.open();
        let rent = id("Rent.txt");
        assert_eq!(library.load(&rent).unwrap(), "Rent");
        let path = setup.folder().join(rent.as_str());
        fs::write(&path, replacement).unwrap();
        assert_eq!(library.rescan().modified, std::slice::from_ref(&rent));

        assert_eq!(
            library.save(&rent, "Rent\nlocal edit").unwrap(),
            Saved::Conflict {
                copy: id("Rent (conflict).txt")
            }
        );
        assert_eq!(fs::read(path).unwrap(), replacement);
        assert_eq!(setup.read("Rent (conflict).txt"), "Rent\nlocal edit");
    }
}

/// Checks that saving after a case-only rename leaves independently deletable files.
#[test]
fn pending_saves_after_a_case_only_rename_do_not_alias_a_list_entry() {
    for text in ["Rent", "Rent\nlocal edit"] {
        let setup = Setup::new();
        let mut library = setup.open();
        let original = library.create("Rent").unwrap();
        let renamed = id("rent.txt");
        let folder = setup.folder();
        let old_path = folder.join(original.as_str());
        let new_path = folder.join(renamed.as_str());
        fs::rename(&old_path, folder.join("temp")).unwrap();
        fs::rename(folder.join("temp"), &new_path).unwrap();
        let changes = library.rescan();
        assert_eq!(changes.removed, std::slice::from_ref(&original));
        assert_eq!(changes.added, std::slice::from_ref(&renamed));
        let old_path_aliases_renamed = old_path.exists();

        let saved = library.save(&original, text).unwrap();

        let local = if old_path_aliases_renamed {
            let copy = id("Rent (conflict).txt");
            assert_eq!(saved, Saved::Conflict { copy: copy.clone() });
            copy
        } else {
            assert_eq!(saved, Saved::Written);
            original
        };
        assert_eq!(library.ids(), [local.clone(), renamed]);
        assert_eq!(setup.read(local.as_str()), text);
        library.delete(&local).unwrap();
        assert_eq!(fs::read_to_string(new_path).unwrap(), "Rent");
    }
}

/// Checks that saving text already on disk accepts it without creating a copy.
#[test]
fn saving_what_is_already_on_disk_is_harmless() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    setup.write_external("Rent.txt", "Rent\nsame");

    assert_eq!(library.save(&rent, "Rent\nsame").unwrap(), Saved::Written);
    assert!(library.rescan().is_empty());
    assert_eq!(setup.listing(), vec!["Rent.txt"]);
}

/// Checks that saving a deleted calculation restores its file and list entry.
#[test]
fn saving_a_file_deleted_on_disk_writes_it_back() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    fs::remove_file(setup.folder().join("Rent.txt")).unwrap();
    assert_eq!(library.rescan().removed, vec![rent.clone()]);

    assert_eq!(library.save(&rent, "Rent\nback").unwrap(), Saved::Written);

    assert_eq!(setup.read("Rent.txt"), "Rent\nback");
    assert_eq!(ids(&library), vec!["Rent.txt"]);
    assert!(library.rescan().is_empty());
}

/// Checks that saves and conflict copies leave only calculation files in the folder.
#[test]
fn nothing_but_calculations_is_ever_written_into_the_folder() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    library.save(&rent, "Rent\n1").unwrap();
    library.set_last_open(&rent);
    setup.write_external("Rent.txt", "changed");
    library.save(&rent, "conflicting").unwrap();
    library.rescan();

    assert_eq!(setup.listing(), vec!["Rent (conflict).txt", "Rent.txt"]);
}

/// Checks that a filesystem write triggers the watcher callback.
#[test]
fn the_watcher_reports_an_external_write() {
    let setup = Setup::new();
    let library = setup.open();
    let (sender, receiver) = mpsc::channel();
    let _watcher = watch(library.folder(), move || {
        let _ = sender.send(());
    })
    .unwrap();

    setup.write_external("From the Mac.txt", "hello");

    receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("no change reported within 5 s");
}

/// Checks that saving after removal and reappearance still compares against the editor baseline.
#[test]
fn reappearing_open_file_keeps_the_editor_baseline() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent\noriginal").unwrap();

    fs::remove_file(setup.folder().join(rent.as_str())).unwrap();
    assert_eq!(library.rescan().removed, vec![rent.clone()]);
    setup.write_external(rent.as_str(), "Rent\nremote");
    assert_eq!(library.rescan().added, vec![rent.clone()]);

    assert!(matches!(
        library.save(&rent, "Rent\nlocal").unwrap(),
        Saved::Conflict { .. }
    ));
    assert_eq!(setup.read(rent.as_str()), "Rent\nremote");
}

/// Checks that a failed directory listing preserves the previous list and selection.
#[test]
fn failed_listing_does_not_remove_known_calculations() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let elsewhere = setup.folder().with_file_name("offline");
    fs::rename(setup.folder(), &elsewhere).unwrap();

    assert!(library.rescan().is_empty());
    assert!(!library.is_empty());

    fs::rename(elsewhere, setup.folder()).unwrap();
    assert!(library.rescan().is_empty());
    assert_eq!(setup.open().open_last("").unwrap().0, rent);
}

/// Checks that a file becoming readable is reported once.
#[test]
fn a_file_becoming_readable_is_reported_once() {
    let setup = Setup::new();
    setup.write_external("Rent.txt", "");
    fs::write(setup.folder().join("Rent.txt"), [0xff]).unwrap();
    let mut library = setup.open();

    setup.write_external("Rent.txt", "Rent");
    assert_eq!(library.rescan().modified, vec![id("Rent.txt")]);
    assert!(library.rescan().is_empty());
}

#[test]
fn unreadable_calculation_disappears_and_recovers_in_the_list() {
    let setup = Setup::new();
    setup.write_external("Rent.txt", "Rent");
    let mut library = setup.open();
    let rent = id("Rent.txt");
    fs::write(setup.folder().join(rent.as_str()), [0xff]).unwrap();

    assert_eq!(
        library.rescan().modified.as_slice(),
        std::slice::from_ref(&rent)
    );
    assert!(library.entry(&rent).is_err());
    assert!(library.rescan().is_empty());

    setup.write_external(rent.as_str(), "Rent");
    assert_eq!(
        library.rescan().modified.as_slice(),
        std::slice::from_ref(&rent)
    );
    assert_eq!(library.entry(&rent).unwrap().text, "Rent");
    assert!(library.rescan().is_empty());
}

#[test]
fn saving_preserves_the_calculations_permission_bits() {
    use std::os::unix::fs::PermissionsExt;

    let setup = Setup::new();
    setup.write_external("Rent.txt", "Rent");
    let path = setup.folder().join("Rent.txt");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut library = setup.open();

    assert_eq!(
        library.save(&id("Rent.txt"), "Rent\n1200").unwrap(),
        Saved::Written
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

/// Checks that new calculations and conflict copies use the same mode as a plain file write.
#[test]
fn new_calculations_and_conflict_copies_use_the_normal_creation_mode() {
    use std::os::unix::fs::PermissionsExt;

    let setup = Setup::new();
    setup.write_external("Reference.txt", "reference");
    let mode = |name| {
        fs::metadata(setup.folder().join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    assert_eq!(mode(rent.as_str()), mode("Reference.txt"));

    setup.write_external(rent.as_str(), "external change");
    let Saved::Conflict { copy } = library.save(&rent, "local edit").unwrap() else {
        panic!("expected a conflict copy");
    };
    assert_eq!(mode(copy.as_str()), mode("Reference.txt"));
}

/// Checks that loading and listing reject a symlink substituted for a calculation.
#[test]
fn load_refuses_a_symbolic_link_that_replaced_a_calculation() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let secret = setup.folder().with_file_name("secret");
    fs::write(&secret, "private").unwrap();
    let calculation = setup.folder().join(rent.as_str());
    fs::remove_file(&calculation).unwrap();
    std::os::unix::fs::symlink(secret, calculation).unwrap();

    assert!(library.load(&rent).is_err());
    assert!(library.entries().is_empty());
}

/// Checks that reading a watched file does not trigger the Linux watcher callback.
#[cfg(target_os = "linux")]
#[test]
fn reading_a_watched_calculation_does_not_trigger_a_change() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let (sender, receiver) = mpsc::channel();
    let _watcher = watch(library.folder(), move || {
        let _ = sender.send(());
    })
    .unwrap();

    assert_eq!(library.load(&rent).unwrap(), "Rent");
    assert_eq!(
        receiver.recv_timeout(Duration::from_millis(500)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
}

/// Checks that saving leaves a pre-existing temporary symlink and its target untouched.
#[test]
fn saving_leaves_an_unowned_temporary_symlink_alone() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let secret = setup.folder().with_file_name("secret");
    fs::write(&secret, "private").unwrap();
    let old_temp_name = setup.folder().join(".Rent.txt.tmp");
    std::os::unix::fs::symlink(&secret, &old_temp_name).unwrap();

    assert_eq!(library.save(&rent, "Rent\n1200").unwrap(), Saved::Written);
    assert_eq!(fs::read_to_string(&secret).unwrap(), "private");
    assert_eq!(fs::read_link(old_temp_name).unwrap(), secret);
}

/// Checks that loading a FIFO fails promptly without a writer.
#[test]
fn loading_a_calculation_rejects_a_pipe_without_waiting_for_a_writer() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let path = setup.folder().join(rent.as_str());
    fs::remove_file(&path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(library.load(&rent));
    });
    let result = receiver.recv_timeout(Duration::from_secs(2)).unwrap();

    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn same_length_rewrite_with_restored_mtime_is_reported() {
    let setup = Setup::new();
    setup.write_external("Rent.txt", "Rent\n1200");
    let path = setup.folder().join("Rent.txt");
    let file = fs::File::options().write(true).open(&path).unwrap();
    let before = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    file.set_modified(before).unwrap();
    let mut library = setup.open();

    fs::write(&path, "Rent\n1300").unwrap();
    file.set_modified(before).unwrap();

    assert_eq!(library.rescan().modified, [id("Rent.txt")]);
    assert!(library.rescan().is_empty());
}

#[test]
fn returning_to_the_baseline_is_reported_once() {
    let setup = Setup::new();
    setup.write_external("Rent.txt", "Rent");
    let mut library = setup.open();
    setup.write_external("Rent.txt", "External edit");
    assert_eq!(library.rescan().modified, [id("Rent.txt")]);

    setup.write_external("Rent.txt", "Rent");

    assert_eq!(library.rescan().modified, [id("Rent.txt")]);
    assert!(library.rescan().is_empty());
}

#[test]
fn loading_rejects_calculations_over_eight_mebibytes() {
    const LIMIT: usize = 8 * 1024 * 1024;
    let setup = Setup::new();
    setup.write_external("Rent.txt", &"x".repeat(LIMIT));
    let mut library = setup.open();
    let rent = id("Rent.txt");
    assert_eq!(library.load(&rent).unwrap().len(), LIMIT);

    let mut file = fs::File::options()
        .append(true)
        .open(setup.folder().join(rent.as_str()))
        .unwrap();
    std::io::Write::write_all(&mut file, b"x").unwrap();
    assert!(setup.open().entries().is_empty());
    let error = library.load(&rent).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("8388608 bytes"));
}

#[cfg(target_os = "linux")]
#[test]
fn closing_a_file_opened_for_writing_triggers_the_watcher() {
    let setup = Setup::new();
    setup.write_external("Rent.txt", "Rent");
    let (sender, receiver) = mpsc::channel();
    let _watcher = watch(&setup.folder(), move || {
        let _ = sender.send(());
    })
    .unwrap();

    let file = fs::File::options()
        .write(true)
        .open(setup.folder().join("Rent.txt"))
        .unwrap();
    drop(file);

    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
}
