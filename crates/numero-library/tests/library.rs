mod common;

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::process::Command;

use common::{Setup, id, ids};
use numero_library::{Changes, Entry, Library, scan, title};

#[test]
fn the_calculation_open_last_reopens_at_start() {
    let setup = Setup::new();
    let mut library = setup.open();
    let first = library.create("one\n1 + 1").unwrap();
    library.create("two\n2 + 2").unwrap();
    library.set_last_open(&first);

    let (opened, text) = setup.open().open_last().unwrap();

    assert_eq!((opened, text.as_str()), (first, "one\n1 + 1"));
}

#[test]
fn opening_a_missing_known_folder_keeps_its_order_and_selection() {
    let setup = Setup::new();
    let folder = setup.folder();
    let mut library = setup.open();
    let first = library.create("First").unwrap();
    let second = library.create("Second").unwrap();
    library.set_last_open(&first);
    let alias = folder.with_file_name("Alias");
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    let unavailable = folder.with_file_name("Unavailable");
    fs::rename(&folder, &unavailable).unwrap();

    let mut reopened = Library::open(&alias, &setup.state());

    assert!(!folder.exists());
    assert_eq!(reopened.ids(), [second.clone(), first.clone()]);
    assert_eq!(
        reopened.open_last().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    fs::rename(&unavailable, &folder).unwrap();
    assert!(reopened.rescan().added.is_empty());
    assert_eq!(reopened.open_last().unwrap().0, first);
    let mut restored = setup.open();
    assert_eq!(restored.ids(), [second, first.clone()]);
    assert_eq!(restored.open_last().unwrap().0, first);
}

#[test]
fn opening_a_missing_previously_empty_folder_does_not_recreate_it() {
    let setup = Setup::new();
    assert!(setup.open().is_empty());
    fs::remove_dir(setup.folder()).unwrap();

    assert!(setup.open().is_empty());
    assert!(!setup.folder().exists());
}

#[test]
fn saving_after_the_folder_disappears_fails_without_recreating_it() {
    let setup = Setup::new();
    let folder = setup.folder();
    let mut library = setup.open();
    let id = library.create("Rent").unwrap();
    let unavailable = folder.with_file_name("Unavailable");
    fs::rename(&folder, &unavailable).unwrap();

    assert_eq!(
        library.save(&id, "edited").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!folder.exists());
    assert_eq!(
        fs::read_to_string(unavailable.join(id.as_str())).unwrap(),
        "Rent"
    );

    fs::rename(&unavailable, &folder).unwrap();
    library.save(&id, "edited").unwrap();
    assert_eq!(setup.read(id.as_str()), "edited");
}

#[test]
fn saving_keeps_the_calculations_group_and_mode() {
    let setup = Setup::new();
    let mut library = setup.open();
    let id = library.create("Rent").unwrap();
    let target = setup.folder().join(id.as_str());
    let file = fs::File::open(&target).unwrap();
    let original = file.metadata().unwrap().gid();
    let groups = Command::new("id").arg("-G").output().unwrap();
    assert!(groups.status.success());
    let groups = String::from_utf8(groups.stdout).unwrap();
    let group = groups
        .split_whitespace()
        .map(|group| group.parse::<u32>().unwrap())
        .find(|group| *group != original)
        .unwrap_or(original);
    if group != original {
        rustix::fs::fchown(&file, None, Some(rustix::fs::Gid::from_raw(group))).unwrap();
    }
    file.set_permissions(fs::Permissions::from_mode(0o660))
        .unwrap();

    library.save(&id, "edited").unwrap();

    let metadata = fs::metadata(&target).unwrap();
    assert_eq!(metadata.gid(), group);
    assert_eq!(metadata.mode() & 0o777, 0o660);
    assert_eq!(setup.read(id.as_str()), "edited");
}

#[test]
fn unreadable_calculations_do_not_create_a_new_selection() {
    let setup = Setup::new();
    let mut library = setup.open();
    let selected = library.create("Selected").unwrap();
    let other = library.create("Other").unwrap();
    library.set_last_open(&selected);
    for id in [&selected, &other] {
        fs::write(setup.folder().join(id.as_str()), [0xff]).unwrap();
    }

    let mut reopened = setup.open();
    assert_eq!(
        reopened.open_last().unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(setup.listing(), ["Other.txt", "Selected.txt"]);

    setup.write_external(other.as_str(), "Other");
    setup.write_external(selected.as_str(), "Selected");
    assert_eq!(setup.open().open_last().unwrap().0, selected);
}

#[test]
fn unreadable_library_metadata_survives_selection_changes() {
    let setup = Setup::new();
    let mut library = setup.open();
    let first = library.create("First").unwrap();
    library.create("Second").unwrap();
    let metadata = setup.state().join("library.json");
    let saved = fs::read(&metadata).unwrap();
    let permissions = fs::metadata(&metadata).unwrap().permissions();
    fs::set_permissions(&metadata, fs::Permissions::from_mode(0o000)).unwrap();
    if let Err(error) = fs::read(&metadata) {
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        setup.open().set_last_open(&first);
    }
    fs::set_permissions(&metadata, permissions).unwrap();

    assert_eq!(fs::read(&metadata).unwrap(), saved);
}

#[test]
fn malformed_library_metadata_survives_selection_changes() {
    let setup = Setup::new();
    let mut library = setup.open();
    let first = library.create("First").unwrap();
    let second = library.create("Second").unwrap();
    library.set_last_open(&first);
    let metadata = setup.state().join("library.json");
    let saved = fs::read(&metadata).unwrap();
    let malformed = b"{\"folders\":";
    fs::write(&metadata, malformed).unwrap();

    let mut reopened = setup.open();
    reopened.set_last_open(&first);

    assert_eq!(fs::read(&metadata).unwrap(), malformed);
    fs::write(&metadata, &saved).unwrap();
    reopened.set_last_open(&second);
    assert_eq!(fs::read(&metadata).unwrap(), saved);
}

#[test]
fn temporarily_unavailable_metadata_target_keeps_its_symlink() {
    let setup = Setup::new();
    let mut library = setup.open();
    let first = library.create("First").unwrap();
    library.create("Second").unwrap();
    let metadata = setup.state().join("library.json");
    let offline = setup.state().join("offline.json");
    let saved = setup.state().join("saved.json");
    fs::rename(&metadata, &saved).unwrap();
    std::os::unix::fs::symlink(&offline, &metadata).unwrap();

    setup.open().set_last_open(&first);

    assert_eq!(fs::read_link(&metadata).unwrap(), offline);
    fs::rename(&saved, &offline).unwrap();
    assert_eq!(setup.open().open_last().unwrap().0, id("Second.txt"));
}

#[test]
fn persisting_library_metadata_leaves_unowned_temporary_paths_alone() {
    let setup = Setup::new();
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    let food = library.create("Food").unwrap();
    let calculation = setup.folder().join(rent.as_str());
    let stale = setup.state().join("library.json.tmp");
    std::os::unix::fs::symlink(&calculation, &stale).unwrap();

    library.set_last_open(&rent);

    assert_eq!(setup.read(rent.as_str()), "Rent");
    assert_eq!(fs::read_link(stale).unwrap(), calculation);
    let mut reopened = setup.open();
    assert_eq!(reopened.ids(), [food, rent.clone()]);
    assert_eq!(reopened.open_last().unwrap(), (rent, "Rent".into()));
}

#[test]
fn a_case_only_rename_reopens_under_the_listed_name() {
    let setup = Setup::new();
    let mut library = setup.open();
    let original = library.create("Rent\n1200").unwrap();
    let folder = setup.folder();
    fs::rename(folder.join(original.as_str()), folder.join("temp")).unwrap();
    fs::rename(folder.join("temp"), folder.join("rent.txt")).unwrap();

    let mut reopened = setup.open();
    assert_eq!(
        reopened.open_last().unwrap(),
        (id("rent.txt"), "Rent\n1200".into())
    );
    assert_eq!(reopened.ids(), [id("rent.txt")]);
}

#[test]
fn new_calculations_come_first_and_list_their_first_line() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("\n  # Rent\n1200").unwrap();
    library.create("").unwrap();

    let entries = library.entries();

    assert_eq!(library.ids(), &[id("Untitled.txt"), id("Rent.txt")]);
    assert_eq!(ids(&library), vec!["Untitled.txt", "Rent.txt"]);
    assert_eq!(entries[0].title, None);
    assert_eq!(entries[1].title.as_deref(), Some("# Rent"));
    assert_eq!(title("\n \n  x  \ny"), Some("x".to_owned()));
}

#[test]
fn delete_removes_the_file_and_its_place() {
    let setup = Setup::new();
    let mut library = setup.open();
    let gone = library.create("gone").unwrap();
    library.create("kept").unwrap();
    library.set_last_open(&gone);

    library.delete(&gone).unwrap();
    library.delete(&gone).unwrap();

    assert_eq!(ids(&library), vec!["kept.txt"]);
    assert_eq!(setup.listing(), vec!["kept.txt"]);
    assert_eq!(setup.open().open_last().unwrap().0, id("kept.txt"));
}

#[test]
fn search_ignores_case_and_an_empty_query_matches_all() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("Rent\n1200 EUR").unwrap();
    library.create("Groceries\n$40").unwrap();

    let matching = |query: &str| -> Vec<String> {
        let needle = Entry::needle(query);
        library
            .entries()
            .into_iter()
            .filter(|entry| entry.matches(&needle))
            .map(|entry| entry.id.to_string())
            .collect()
    };

    assert_eq!(matching("eur"), vec!["Rent.txt"]);
    assert_eq!(matching(" GROC "), vec!["Groceries.txt"]);
    assert_eq!(matching(""), vec!["Groceries.txt", "Rent.txt"]);
}

#[test]
fn search_folds_both_forms_of_greek_sigma() {
    let setup = Setup::new();
    let mut library = setup.open();
    let ending = library.create("Ending\nΟΣ").unwrap();
    let middle = library.create("Middle\nοσα").unwrap();
    let entries = library.entries();

    for query in ["Σ", "ς", "σ"] {
        let needle = Entry::needle(query);
        let matching: Vec<_> = entries
            .iter()
            .filter(|entry| entry.matches(&needle))
            .map(|entry| &entry.id)
            .collect();
        assert_eq!(matching, [&middle, &ending]);
    }
}

#[test]
fn hidden_files_other_files_and_folders_are_ignored() {
    let setup = Setup::new();
    setup.write_external(".Rent.txt.tmp", "half written");
    setup.write_external(".hidden.txt", "hidden");
    setup.write_external("notes.md", "markdown");
    setup.write_external("Real.txt", "real");
    fs::create_dir(setup.folder().join("Folder.txt")).unwrap();

    let library = setup.open();

    assert_eq!(ids(&library), vec!["Real.txt"]);
}

#[test]
fn unknown_files_go_on_top_newest_first_and_missing_ones_are_dropped() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("known").unwrap();
    library.create("gone").unwrap();
    fs::remove_file(setup.folder().join("gone.txt")).unwrap();
    setup.write_external("older.txt", "older");
    set_modified(&setup, "older.txt", 1_000);
    setup.write_external("newer.txt", "newer");
    set_modified(&setup, "newer.txt", 2_000);

    let library = setup.open();

    assert_eq!(ids(&library), vec!["newer.txt", "older.txt", "known.txt"]);
}

#[test]
fn the_metadata_lives_outside_the_folder_keyed_by_folder() {
    let setup = Setup::new();
    let other = setup.folder().with_file_name("Other");
    let mut library = setup.open();
    library.create("a").unwrap();
    library.create("b").unwrap();
    library.set_last_open(&id("a.txt"));
    let mut elsewhere = Library::open(&other, &setup.state());
    elsewhere.create("z").unwrap();

    assert_eq!(setup.listing(), vec!["a.txt", "b.txt"]);
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.state().join("library.json")).unwrap())
            .unwrap();
    let folders = json["folders"].as_object().unwrap();
    assert_eq!(folders.len(), 2);
    let key = fs::canonicalize(setup.folder()).unwrap();
    let ours = &folders[key.to_str().unwrap()];
    assert_eq!(ours["order"], serde_json::json!(["b.txt", "a.txt"]));
    assert_eq!(ours["last_open"], "a.txt");
    assert_eq!(ids(&setup.open()), vec!["b.txt", "a.txt"]);
    assert_eq!(ids(&Library::open(&other, &setup.state())), vec!["z.txt"]);
}

#[test]
fn a_hand_edited_metadata_file_cannot_name_files_outside_the_folder() {
    let setup = Setup::new();
    setup.open().create("safe").unwrap();
    fs::write(setup.folder().with_file_name("secret.txt"), "secret").unwrap();
    let key = fs::canonicalize(setup.folder()).unwrap();
    let json = serde_json::json!({
        "version": 1,
        "folders": { key.to_str().unwrap(): {
            "order": ["../secret.txt", "safe.txt"],
            "last_open": "../secret.txt"
        }}
    });
    fs::write(setup.state().join("library.json"), json.to_string()).unwrap();

    let mut library = setup.open();

    assert_eq!(ids(&library), vec!["safe.txt"]);
    assert_eq!(library.open_last().unwrap().0, id("safe.txt"));
}

#[allow(clippy::unwrap_used)]
/// Sets the modification time of the named fixture file to the given seconds since the Unix epoch.
///
/// # Panics
/// Panics if opening the file or setting its timestamp fails.
fn set_modified(setup: &Setup, name: &str, seconds: u64) {
    let file = fs::File::options()
        .write(true)
        .open(setup.folder().join(name))
        .unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    file.set_modified(time).unwrap();
}

#[test]
fn a_scan_made_apart_differs_until_it_is_applied_as_taken() {
    let setup = Setup::new();
    let mut library = setup.open();
    let id = library.create("one").unwrap();
    assert!(!library.differs(&scan(&setup.folder()).unwrap()));

    setup.write_external(id.as_str(), "one, changed elsewhere");
    let taken = scan(&setup.folder()).unwrap();
    setup.write_external("Late.txt", "listed too late");

    assert!(library.differs(&taken));
    let changes = library.apply(taken);
    assert_eq!(
        changes,
        Changes {
            modified: vec![id.clone()],
            ..Changes::default()
        }
    );
    assert_eq!(library.ids(), [id]);

    let newer = scan(&setup.folder()).unwrap();
    assert!(library.differs(&newer), "the late file");
    assert_eq!(library.apply(newer).added.len(), 1);
    assert!(!library.differs(&scan(&setup.folder()).unwrap()));
    assert!(scan(&setup.folder().join("missing")).is_err());
}

#[test]
fn opening_a_folder_keeps_unrelated_files() {
    let setup = Setup::new();
    let index = r#"{"order":["ab"]}"#;
    setup.write_external("index.json", index);
    setup.write_external("ab.numi", "Rent");
    setup.write_external("Rent.txt", "Current");
    let library = setup.open();
    assert_eq!(library.ids(), [id("Rent.txt")]);
    assert_eq!(setup.read("index.json"), index);
    assert_eq!(setup.read("ab.numi"), "Rent");
    assert_eq!(setup.listing(), ["Rent.txt", "ab.numi", "index.json"]);
}
