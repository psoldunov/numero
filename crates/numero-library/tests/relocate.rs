mod common;

use std::fs;

use common::{Setup, id, ids, listing};
use numero_library::{Library, Saved};

/// Moves the files, ordering, last-open selection and save baseline together.
#[test]
fn move_into_carries_files_order_and_last_open_over() {
    let setup = Setup::new();
    let target = setup.folder().with_file_name("iCloud").join("Numero");
    let mut library = setup.open();
    let rent = library.create("Rent").unwrap();
    library.create("Food").unwrap();
    library.set_last_open(&rent);

    let mut moved = library.move_into(&target).unwrap();

    assert!(moved.rescan().is_empty());
    assert_eq!(moved.folder(), target);
    assert_eq!(setup.listing(), Vec::<String>::new());
    assert_eq!(listing(&target), vec!["Food.txt", "Rent.txt"]);
    assert_eq!(ids(&moved), vec!["Food.txt", "Rent.txt"]);
    assert_eq!(moved.open_last("").unwrap().0, rent);
    let reopened = Library::open(&target, &setup.state());
    assert_eq!(ids(&reopened), vec!["Food.txt", "Rent.txt"]);
    assert_eq!(moved.save(&rent, "Rent\n2").unwrap(), Saved::Written);
}

/// Checks that name collisions are resolved with a suffix and moved files appear first.
#[test]
fn move_into_never_overwrites_and_lists_moved_files_first() {
    let setup = Setup::new();
    let target = setup.folder().with_file_name("Shared");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("rent.txt"), "theirs").unwrap();
    let mut library = setup.open();
    library.create("Rent\nmine").unwrap();

    let moved = library.move_into(&target).unwrap();

    assert_eq!(
        fs::read_to_string(target.join("rent.txt")).unwrap(),
        "theirs"
    );
    assert_eq!(
        fs::read_to_string(target.join("Rent 2.txt")).unwrap(),
        "Rent\nmine"
    );
    assert_eq!(ids(&moved), vec!["Rent 2.txt", "rent.txt"]);
    assert_eq!(
        moved.entries().first().map(|entry| entry.id.clone()),
        Some(id("Rent 2.txt"))
    );
}

/// Checks that a move into the current folder leaves the files and order intact.
#[test]
fn moving_into_the_same_folder_changes_nothing() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("Rent").unwrap();

    let same = library.move_into(&setup.folder()).unwrap();

    assert_eq!(ids(&same), vec!["Rent.txt"]);
    assert_eq!(setup.listing(), vec!["Rent.txt"]);
}

/// Checks that moving a whitespace-only filename gives it the Untitled name.
#[test]
fn moving_a_whitespace_only_name_gives_it_a_title() {
    let setup = Setup::new();
    setup.write_external(" .txt", "text");
    let target = setup.folder().with_file_name("Shared");

    let moved = setup.open().move_into(&target).unwrap();

    assert_eq!(ids(&moved), ["Untitled.txt"]);
    assert_eq!(
        fs::read_to_string(target.join("Untitled.txt")).unwrap(),
        "text"
    );
}

/// Checks that a read-only destination leaves all calculations and their order at the source.
#[test]
fn move_into_stops_at_an_error_and_keeps_the_rest() {
    use std::os::unix::fs::PermissionsExt;

    let setup = Setup::new();
    let mut library = setup.open();
    library.create("Rent").unwrap();
    library.create("Food").unwrap();
    let target = setup.folder().with_file_name("Read only");
    fs::create_dir(&target).unwrap();
    let original = fs::metadata(&target).unwrap().permissions();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o500)).unwrap();
    let result = library.move_into(&target);
    fs::set_permissions(&target, original).unwrap();

    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(listing(&target).is_empty());
    assert_eq!(ids(&setup.open()), ["Food.txt", "Rent.txt"]);
}

#[test]
fn moving_from_an_unavailable_folder_fails() {
    let setup = Setup::new();
    let mut library = setup.open();
    library.create("Rent").unwrap();
    let target = setup.folder().with_file_name("Target");
    let offline = setup.folder().with_file_name("Offline");
    fs::rename(setup.folder(), &offline).unwrap();
    assert_eq!(
        library.move_into(&target).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(listing(&target).is_empty());
    assert_eq!(
        fs::read_to_string(offline.join("Rent.txt")).unwrap(),
        "Rent"
    );
}
