//! The calculations folder as other devices change it, and choosing
//! another folder.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};

use super::saving::{notice, set_writable};
use super::{first_run_in, kept_in, library_in, open, text, type_document, with_view};
use crate::calculator::sync::follow_scan;
use crate::calculator::{Calculator, Sources};
use crate::library::{CalculationId, Entry, scan};
use crate::settings::SettingsFile;

/// Returns the id of the calculation open in `view`, read through `cx`.
///
/// # Panics
///
/// When none is open.
fn current(view: &Entity<Calculator>, cx: &mut VisualTestContext) -> CalculationId {
    view.read_with(cx, |calculator, _| calculator.current.clone().unwrap())
}

/// Returns the path of the file of calculation `id` kept under `dir`.
fn path_of(dir: &Path, id: &CalculationId) -> PathBuf {
    dir.join("calculations").join(id.as_str())
}

/// Has the calculator of `view` rescan its folder, in the window of `cx`.
fn rescan(view: &Entity<Calculator>, cx: &mut VisualTestContext) {
    with_view(view, cx, Calculator::rescan);
}

/// Lets the debounced save run.
fn let_save(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
}

#[gpui::test]
fn calculations_are_plain_text_files_named_by_their_first_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    let id = current(&view, cx);
    assert_eq!(id.as_str(), "Sample.txt");
    type_document(&view, "# Sample\n2 + 2", cx);
    let_save(cx);
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &id)).unwrap(),
        "# Sample\n2 + 2"
    );
}

#[gpui::test]
fn a_change_from_another_device_shows_when_nothing_is_unsaved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = current(&view, cx);

    std::fs::write(path_of(dir.path(), &id), "# Sample\n40 + 2").unwrap();
    rescan(&view, cx);

    assert_eq!(text(&view, cx), "# Sample\n40 + 2");
    let rows = view.read_with(cx, |calculator, _| calculator.rows.clone());
    assert_eq!(rows[0].display, "42");
}

/// The edits stay on screen through the rescan; saving then puts them in a
/// conflict copy.
#[gpui::test]
fn unsaved_edits_go_to_a_conflict_copy_instead_of_over_a_synced_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let id = current(&view, cx);

    type_document(&view, "# Sample\nmine", cx);
    std::fs::write(path_of(dir.path(), &id), "# Sample\ntheirs").unwrap();
    rescan(&view, cx);
    assert_eq!(text(&view, cx), "# Sample\nmine");

    let_save(cx);

    let copy = current(&view, cx);
    assert_ne!(copy, id);
    assert!(copy.as_str().contains("(conflict)"), "{copy}");
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &id)).unwrap(),
        "# Sample\ntheirs"
    );
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &copy)).unwrap(),
        "# Sample\nmine"
    );
    assert_eq!(text(&view, cx), "# Sample\nmine");
}

#[gpui::test]
fn a_calculation_added_elsewhere_joins_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    std::fs::write(dir.path().join("calculations/Rent.txt"), "# Rent\n1200").unwrap();
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
        calculator.rescan(window, cx);
    });

    let titles: Vec<_> = view.read_with(cx, |calculator, _| {
        calculator
            .entries
            .iter()
            .map(|entry| entry.title.clone())
            .collect()
    });
    assert!(titles.contains(&Some("# Rent".to_owned())), "{titles:?}");
}

#[gpui::test]
fn another_folder_starts_empty_and_offers_to_move_the_calculations(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("Dropbox/Numero");
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });
    assert_eq!(text(&view, cx), "");
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.calculations_folder(), Some(synced.clone()));
        assert_eq!(calculator.move_offer, Some(dir.path().join("calculations")));
    });
    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().calculations_dir,
        Some(synced.clone())
    );

    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();

    assert_eq!(moved, Ok(1));
    assert!(synced.join("Sample.txt").exists());
    assert!(library_in(dir.path()).is_empty());
    assert!(text(&view, cx).starts_with("# Sample"));
}

/// Has the calculator of `view` keep calculations in `folder`, in the window
/// of `cx`, and returns the folder it then offers to move them from.
fn choose(view: &Entity<Calculator>, folder: &Path, cx: &mut VisualTestContext) -> Option<PathBuf> {
    with_view(view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(folder.to_owned()), cx)
            .unwrap();
    });
    view.read_with(cx, |calculator, _| calculator.move_offer.clone())
}

#[gpui::test]
fn the_offer_to_move_stays_while_another_empty_folder_is_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let kept = Some(dir.path().join("calculations"));
    let (view, cx) = open(cx, kept_in(dir.path()));

    assert_eq!(choose(&view, &dir.path().join("first"), cx), kept);
    assert_eq!(choose(&view, &dir.path().join("first"), cx), kept, "again");
    assert_eq!(choose(&view, &dir.path().join("second"), cx), kept);
    assert_eq!(choose(&view, &dir.path().join("calculations"), cx), None);
}

#[gpui::test]
fn a_calculation_gone_before_it_could_move_is_not_counted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "gone", cx);
    choose(&view, &dir.path().join("synced"), cx);
    let gone = path_of(dir.path(), &second);

    let moved = view.update(cx, |calculator, cx| {
        calculator.move_calculations_with(
            |source, target| {
                std::fs::remove_file(&gone).unwrap();
                source.move_into(target)
            },
            cx,
        )
    });
    cx.run_until_parked();

    assert_eq!(moved, Ok(1));
}

#[gpui::test]
fn a_move_out_of_a_folder_gone_missing_fails_and_stays_offered(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("calculations");
    let (view, cx) = open(cx, kept_in(dir.path()));
    choose(&view, &dir.path().join("synced"), cx);
    std::fs::rename(&kept, dir.path().join("away")).unwrap();

    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();

    assert!(moved.is_err(), "{moved:?}");
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.move_offer.clone()),
        Some(kept)
    );
}

/// Starts a second calculation holding `text` and saves it, so it is the
/// open one. Returns the first calculation's id and the second's.
fn two_calculations(
    view: &Entity<Calculator>,
    text: &str,
    cx: &mut VisualTestContext,
) -> (CalculationId, CalculationId) {
    let first = current(view, cx);
    with_view(view, cx, Calculator::new_calculation);
    type_document(view, text, cx);
    let_save(cx);
    (first, current(view, cx))
}

#[gpui::test]
fn a_saved_calculation_deleted_elsewhere_stays_deleted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "gone", cx);

    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert!(!path_of(dir.path(), &second).exists());
    assert_eq!(current(&view, cx), first);
    assert!(text(&view, cx).starts_with("# Sample"));
}

#[gpui::test]
fn an_unsaved_calculation_deleted_elsewhere_is_written_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "kept", cx);

    type_document(&view, "kept and edited", cx);
    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &second)).unwrap(),
        "kept and edited"
    );
    assert_eq!(current(&view, cx), second);
}

#[gpui::test]
fn a_calculation_removed_and_restored_by_sync_keeps_the_restored_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "before", cx);

    type_document(&view, "mine", cx);
    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    std::fs::write(path_of(dir.path(), &second), "theirs").unwrap();
    rescan(&view, cx);
    let_save(cx);

    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &second)).unwrap(),
        "theirs"
    );
    let copy = current(&view, cx);
    assert_eq!(
        std::fs::read_to_string(path_of(dir.path(), &copy)).unwrap(),
        "mine"
    );
}

#[gpui::test]
fn a_synced_change_leaves_the_keyboard_in_the_search_field(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "before", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });
    let search = view.read_with(cx, |calculator, _| calculator.search.clone());
    let search_focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| search.focus_handle(cx).is_focused(window))
    };

    std::fs::write(path_of(dir.path(), &second), "after").unwrap();
    rescan(&view, cx);
    assert_eq!(text(&view, cx), "after");
    assert!(search_focused(cx), "after a change");

    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);
    assert!(search_focused(cx), "after a removal");
}

#[gpui::test]
fn the_list_is_not_read_while_it_is_closed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    std::fs::write(dir.path().join("calculations/Rent.txt"), "# Rent\n1200").unwrap();
    rescan(&view, cx);

    assert!(view.read_with(cx, |calculator, _| calculator.entries.is_empty()));
}

#[gpui::test]
fn a_folder_that_takes_no_files_is_refused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    set_writable(&locked, false);
    let (view, cx) = open(cx, kept_in(dir.path()));

    let switched = view.update(cx, |calculator, cx| {
        calculator.set_calculations_dir(Some(locked.clone()), cx)
    });
    cx.run_until_parked();
    set_writable(&locked, true);

    assert!(switched.is_err());
    view.read_with(cx, |calculator, _| {
        assert_eq!(
            calculator.calculations_folder(),
            Some(dir.path().join("calculations"))
        );
    });
    assert_eq!(
        SettingsFile::in_dir(dir.path()).load().calculations_dir,
        None
    );
}

#[gpui::test]
fn a_failed_move_can_be_tried_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("synced");
    let (view, cx) = open(cx, kept_in(dir.path()));
    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });

    set_writable(&synced, false);
    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();
    assert!(moved.is_err());
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.move_offer.clone()),
        Some(dir.path().join("calculations"))
    );

    set_writable(&synced, true);
    let moved = view.update(cx, |calculator, cx| calculator.move_calculations_here(cx));
    cx.run_until_parked();
    assert_eq!(moved, Ok(1));
    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.move_offer.clone()),
        None
    );
}

/// The text the open list of `view` holds for the calculation `id`.
fn listed(view: &Entity<Calculator>, id: &CalculationId, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |calculator, _| {
        calculator
            .entries
            .iter()
            .find(|entry| entry.id == *id)
            .map(|entry| entry.text.clone())
            .unwrap_or_default()
    })
}

#[gpui::test]
fn a_synced_change_reads_only_the_changed_calculations_into_the_open_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "second", cx);
    with_view(&view, cx, Calculator::new_calculation);
    type_document(&view, "third", cx);
    let third = current(&view, cx);
    with_view(&view, cx, Calculator::new_calculation);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });
    view.update(cx, |calculator, _| {
        let held = calculator
            .entries
            .iter_mut()
            .find(|entry| entry.id == third);
        *held.unwrap() = Entry::new(third.clone(), "as held".to_owned());
    });
    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(path_of(dir.path(), &first), locked).unwrap();

    std::fs::write(path_of(dir.path(), &second), "changed elsewhere").unwrap();
    rescan(&view, cx);

    assert_eq!(listed(&view, &second, cx), "changed elsewhere");
    assert_eq!(listed(&view, &first, cx), "", "unreadable, so dropped");
    assert_eq!(listed(&view, &third, cx), "as held", "not read again");
}

#[gpui::test]
fn a_change_taken_back_elsewhere_shows_in_the_open_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, _) = two_calculations(&view, "second", cx);
    let original = std::fs::read_to_string(path_of(dir.path(), &first)).unwrap();
    std::fs::write(path_of(dir.path(), &first), "changed while closed").unwrap();
    rescan(&view, cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });
    assert_eq!(listed(&view, &first, cx), "changed while closed");

    std::fs::write(path_of(dir.path(), &first), &original).unwrap();
    rescan(&view, cx);

    assert_eq!(listed(&view, &first, cx), original);
}

#[gpui::test]
fn a_new_calculation_joins_the_open_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_new_with("# Linked", window, cx);
    });

    let id = current(&view, cx);
    assert_eq!(listed(&view, &id, cx), "# Linked");
}

#[gpui::test]
fn checking_a_folder_leaves_every_file_in_it_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("synced");
    std::fs::create_dir(&synced).unwrap();
    let theirs = synced.join(format!(".numero-probe-{}", std::process::id()));
    std::fs::write(&theirs, "keep me").unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });

    assert_eq!(std::fs::read_to_string(theirs).unwrap(), "keep me");
    let left: Vec<_> = std::fs::read_dir(&synced).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[gpui::test]
fn a_folder_whose_choice_cannot_be_saved_is_not_switched_to(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir(&config).unwrap();
    set_writable(&config, false);
    let sources = Sources {
        settings: Some(SettingsFile::in_dir(&config)),
        ..kept_in(dir.path())
    };
    let (view, cx) = open(cx, sources);

    let switched = view.update(cx, |calculator, cx| {
        calculator.set_calculations_dir(Some(dir.path().join("synced")), cx)
    });
    cx.run_until_parked();
    set_writable(&config, true);

    assert!(switched.is_err());
    view.read_with(cx, |calculator, _| {
        assert_eq!(
            calculator.calculations_folder(),
            Some(dir.path().join("calculations"))
        );
        assert_eq!(calculator.settings.calculations_dir, None);
        assert_eq!(calculator.move_offer, None);
    });
}

#[gpui::test]
fn the_folder_is_read_again_every_minute(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    type_document(&view, "before", cx);
    let_save(cx);
    let id = current(&view, cx);

    std::fs::write(path_of(dir.path(), &id), "after, from another machine").unwrap();
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "after, from another machine");
}

#[gpui::test]
fn closing_the_list_drops_what_it_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    two_calculations(&view, "second", cx);

    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
        calculator.set_list_open(false, window, cx);
    });

    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.entries.capacity(), 0);
        assert_eq!(calculator.visible_count(), 0);
    });
}

#[gpui::test]
fn a_calculation_turned_unreadable_leaves_the_open_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, _) = two_calculations(&view, "second", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    std::fs::write(path_of(dir.path(), &first), [0xff, 0xfe, 0x00]).unwrap();
    rescan(&view, cx);

    assert_eq!(listed(&view, &first, cx), "");
}

#[gpui::test]
fn a_delete_armed_before_the_file_changed_elsewhere_is_disarmed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, _) = two_calculations(&view, "second", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
        calculator.delete_pressed(&first, window, cx);
    });

    std::fs::write(path_of(dir.path(), &first), "replaced by sync").unwrap();
    rescan(&view, cx);

    assert_eq!(
        view.read_with(cx, |calculator, _| calculator.pending_delete.clone()),
        None
    );
}

#[gpui::test]
fn a_confirmed_delete_leaves_a_file_replaced_since_it_was_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "second", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    for id in [first, second] {
        with_view(&view, cx, |calculator, window, cx| {
            calculator.delete_pressed(&id, window, cx);
        });
        std::fs::write(path_of(dir.path(), &id), "replaced by sync").unwrap();
        with_view(&view, cx, |calculator, window, cx| {
            calculator.delete_pressed(&id, window, cx);
        });

        let kept = std::fs::read_to_string(path_of(dir.path(), &id)).unwrap();
        assert_eq!(kept, "replaced by sync", "{id}");
    }
}

#[gpui::test]
fn a_confirmed_delete_checks_the_file_when_the_folder_cant_be_listed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "second", cx);
    let folder = dir.path().join("calculations");
    let allow = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
    });

    for id in [first, second] {
        with_view(&view, cx, |calculator, window, cx| {
            calculator.delete_pressed(&id, window, cx);
        });
        std::fs::write(path_of(dir.path(), &id), "replaced by sync").unwrap();
        allow(0o300);
        with_view(&view, cx, |calculator, window, cx| {
            calculator.delete_pressed(&id, window, cx);
        });
        allow(0o700);

        let kept = std::fs::read_to_string(path_of(dir.path(), &id)).unwrap();
        assert_eq!(kept, "replaced by sync", "{id}");
    }
}

#[gpui::test]
fn the_apps_own_writes_are_not_changes_in_the_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let folder = dir.path().join("calculations");
    let differs = |view: &Entity<Calculator>, cx: &mut VisualTestContext| {
        let listed = scan(&folder).unwrap();
        view.read_with(cx, |calculator, _| {
            calculator.library.as_ref().unwrap().differs(&listed)
        })
    };
    assert!(!differs(&view, cx));

    let (first, _) = two_calculations(&view, "second", cx);
    assert!(!differs(&view, cx), "after saving");
    with_view(&view, cx, |calculator, window, cx| {
        calculator.delete_pressed(&first, window, cx);
        calculator.delete_pressed(&first, window, cx);
    });
    assert!(!differs(&view, cx), "after deleting");

    std::fs::write(folder.join("Rent.txt"), "# Rent").unwrap();
    assert!(differs(&view, cx), "a change elsewhere");
}

#[gpui::test]
fn a_listing_made_while_the_app_wrote_is_dropped(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let folder = dir.path().join("calculations");
    let before = view.read_with(cx, |calculator, _| calculator.library_changes);
    std::fs::write(folder.join("Rent.txt"), "# Rent").unwrap();
    let listed = scan(&folder);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.open_new_with("made after the listing", window, cx);
    });
    let made = current(&view, cx);
    let held = view.read_with(cx, |calculator, _| calculator.calculation_ids().to_vec());

    let weak = view.downgrade();
    cx.update(|window, cx| follow_scan(window.window_handle(), &weak, before, listed, cx));
    cx.run_until_parked();

    assert_eq!(current(&view, cx), made);
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.calculation_ids(), held);
    });
}

#[gpui::test]
fn a_change_made_before_the_first_listing_is_still_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let sources = kept_in(dir.path());
    let id = library_in(dir.path()).ids()[0].clone();
    let path = path_of(dir.path(), &id);
    cx.update(gpui_component::init);

    let (view, cx) = cx.add_window_view(|window, cx| {
        let calculator = Calculator::new(sources, window, cx);
        std::fs::write(&path, "changed as it opened").unwrap();
        calculator
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();

    assert_eq!(text(&view, cx), "changed as it opened");
}

#[gpui::test]
fn a_folder_that_cant_be_listed_empties_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "second", cx);
    let held = view.read_with(cx, |calculator, _| calculator.calculation_ids().to_vec());

    std::fs::rename(dir.path().join("calculations"), dir.path().join("away")).unwrap();
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();

    assert_eq!(current(&view, cx), second);
    assert_eq!(text(&view, cx), "second");
    view.read_with(cx, |calculator, _| {
        assert_eq!(calculator.calculation_ids(), held);
    });
}

#[gpui::test]
fn a_delete_armed_over_unsaved_edits_survives_their_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (_, second) = two_calculations(&view, "second", cx);
    type_document(&view, "second, edited", cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.set_list_open(true, window, cx);
        calculator.delete_pressed(&second, window, cx);
    });

    let_save(cx);
    with_view(&view, cx, |calculator, window, cx| {
        calculator.delete_pressed(&second, window, cx);
    });

    assert!(!path_of(dir.path(), &second).exists());
}

/// Bytes that aren't UTF-8 text, which no calculation can be read from.
const UNREADABLE: [u8; 2] = [0xff, 0xfe];

/// Returns what every file in `folder` holds, sorted.
fn contents(folder: &Path) -> Vec<Vec<u8>> {
    let mut held: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
        .collect();
    held.sort();
    held
}

/// Checks that `view` shows an empty calculation with no file and says none
/// could be opened, then that typing saves only the new text, adding it to
/// what `folder` held.
fn shows_nothing_and_saves_only_what_is_typed(
    view: &Entity<Calculator>,
    folder: &Path,
    cx: &mut VisualTestContext,
) {
    assert_eq!(text(view, cx), "");
    assert_eq!(notice(view, cx), "Couldn't open a calculation");
    view.read_with(cx, |calculator, _| assert_eq!(calculator.current, None));
    let mut expected = contents(folder);
    expected.push(b"1".to_vec());
    expected.sort();

    type_document(view, "1", cx);
    let_save(cx);

    assert_eq!(contents(folder), expected);
}

#[gpui::test]
fn a_start_with_nothing_readable_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("calculations");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("Bad.txt"), UNREADABLE).unwrap();

    let (view, cx) = open(cx, first_run_in(dir.path()));

    shows_nothing_and_saves_only_what_is_typed(&view, &folder, cx);
}

#[gpui::test]
fn a_folder_with_nothing_readable_gets_none_of_the_old_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let synced = dir.path().join("synced");
    std::fs::create_dir(&synced).unwrap();
    std::fs::write(synced.join("Bad.txt"), UNREADABLE).unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));

    with_view(&view, cx, |calculator, _, cx| {
        calculator
            .set_calculations_dir(Some(synced.clone()), cx)
            .unwrap();
    });

    shows_nothing_and_saves_only_what_is_typed(&view, &synced, cx);
}

#[gpui::test]
fn a_deletion_leaving_nothing_readable_stays_deleted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, kept_in(dir.path()));
    let (first, second) = two_calculations(&view, "gone", cx);

    std::fs::write(path_of(dir.path(), &first), UNREADABLE).unwrap();
    std::fs::remove_file(path_of(dir.path(), &second)).unwrap();
    rescan(&view, cx);

    shows_nothing_and_saves_only_what_is_typed(&view, &dir.path().join("calculations"), cx);
    assert!(!path_of(dir.path(), &second).exists());
}
