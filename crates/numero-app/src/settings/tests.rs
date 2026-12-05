use std::fs;
use std::path::Path;

use super::*;

#[test]
fn saved_settings_load_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    let settings = Settings {
        precision: 4,
        decimal_separator: ',',
        grouping_separator: Some('.'),
        appearance: Appearance::Light,
        text_size: FontSize::Large,
        zoom: 4.,
        result_pane_width: 180.,
        menu_bar_mode: true,
        always_on_top: true,
        hotkey: Some("ctrl-alt-space".into()),
        calculations_dir: Some(dir.path().join("synced")),
        ..Settings::default()
    };

    file.save(&settings).unwrap();

    assert_eq!(file.load(), settings);
}

#[test]
fn the_result_pane_width_is_kept_under_numis_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    let settings = Settings {
        result_pane_width: 150.,
        ..Settings::default()
    };

    file.save(&settings).unwrap();

    let json = fs::read_to_string(dir.path().join(FILE)).unwrap();
    assert!(json.contains("\"resultPaneWidth\": 150.0"), "{json}");
}

#[test]
fn missing_or_broken_settings_are_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    assert_eq!(file.load(), Settings::default());

    fs::create_dir_all(dir.path().join("numero")).unwrap();
    fs::write(dir.path().join(FILE), "{ nope").unwrap();
    assert_eq!(file.load(), Settings::default());
}

#[test]
fn a_file_that_doesnt_parse_is_copied_aside_before_a_save_can_replace_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    fs::create_dir_all(dir.path().join("numero")).unwrap();
    let written = r#"{"calculations_dir": "/synced", "precision": -1}"#;
    fs::write(dir.path().join(FILE), written).unwrap();

    assert_eq!(file.load(), Settings::default());
    file.save(&Settings::default()).unwrap();

    let kept = fs::read_to_string(dir.path().join("numero/settings.json.bad")).unwrap();
    assert_eq!(kept, written);
}

#[test]
fn a_file_that_couldnt_be_copied_aside_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    fs::create_dir_all(dir.path().join("numero/settings.json.bad")).unwrap();
    let written = r#"{"calculations_dir": "/synced", "precision": -1}"#;
    fs::write(dir.path().join(FILE), written).unwrap();

    assert_eq!(file.load(), Settings::default());
    assert!(file.save(&Settings::default()).is_err());

    assert_eq!(fs::read_to_string(dir.path().join(FILE)).unwrap(), written);
}

#[test]
fn a_partial_file_keeps_the_rest_at_their_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    fs::create_dir_all(dir.path().join("numero")).unwrap();
    fs::write(dir.path().join(FILE), r#"{"precision": 5}"#).unwrap();

    let settings = file.load();

    assert_eq!(settings.precision, 5);
    assert_eq!(settings.ppi, Settings::default().ppi);
    assert_eq!(settings.text_size, FontSize::Dynamic);
    assert_eq!(settings.result_pane_width, DEFAULT_RESULT_PANE_WIDTH);
}

#[test]
fn numis_defaults_hold() {
    let settings = Settings::default();
    assert_eq!(settings.precision, 2);
    assert_eq!(settings.text_size, FontSize::Dynamic);
    assert_eq!(settings.appearance, Appearance::Dark);
    assert_eq!(settings.result_pane_width, 120.);
    assert!(!settings.menu_bar_mode && !settings.always_on_top);
    assert_eq!(settings.hotkey, None);
}

#[test]
fn values_out_of_range_take_their_defaults() {
    let settings = Settings {
        precision: 99,
        decimal_separator: 'x',
        grouping_separator: Some('.'),
        ppi: -3.,
        em_px: f64::NAN,
        zoom: 300.,
        result_pane_width: f32::INFINITY,
        appearance: Appearance::Light,
        hotkey: Some("  ".into()),
        calculations_dir: Some("relative/folder".into()),
        ..Settings::default()
    }
    .checked();

    assert_eq!(settings.precision, MAX_PRECISION);
    assert_eq!(settings.decimal_separator, '.');
    assert_eq!(
        settings.grouping_separator, None,
        "equal to the decimal separator, so dropped"
    );
    assert_eq!(settings.ppi, Settings::default().ppi);
    assert_eq!(settings.em_px, Settings::default().em_px);
    assert_eq!(settings.zoom, MAX_ZOOM);
    assert_eq!(settings.result_pane_width, DEFAULT_RESULT_PANE_WIDTH);
    assert_eq!(settings.hotkey, None);
    assert_eq!(settings.calculations_dir, None);
}

#[test]
fn the_engine_gets_the_formatting_settings() {
    let settings = Settings {
        precision: 3,
        ..Settings::default()
    };
    assert_eq!(settings.config().precision, 3);
}

#[test]
fn dynamic_text_grows_with_the_window_as_numis_does() {
    let sizes: Vec<f32> = [370., 400., 401., 601., 801.]
        .into_iter()
        .map(|width| FontSize::Dynamic.points(width))
        .collect();
    assert_eq!(sizes, [13., 13., 14., 15., 17.]);
    assert_eq!(FontSize::Small.points(900.), 13.);
    assert_eq!(FontSize::Medium.points(300.), 15.);
    assert_eq!(FontSize::Large.points(300.), 17.);
}

#[test]
fn zoom_moves_the_text_size_within_its_limits() {
    let zoomed = |text_size, zoom| {
        Settings {
            text_size,
            zoom,
            ..Settings::default()
        }
        .points(370.)
    };
    assert_eq!(zoomed(FontSize::Small, 4.), 17.);
    assert_eq!(zoomed(FontSize::Small, -4.), MIN_FONT_SIZE);
    assert_eq!(zoomed(FontSize::Large, MAX_ZOOM), MAX_FONT_SIZE);
}

/// The separators of a German system.
const GERMAN: (char, Option<char>) = (',', Some('.'));
/// The separators of a system in the United States.
const AMERICAN: (char, Option<char>) = ('.', Some(','));

/// Returns the settings file's text under `dir`.
fn written_in(dir: &Path) -> String {
    fs::read_to_string(dir.join(FILE)).unwrap()
}

/// Writes `json` as the settings file under `dir`.
fn write_in(dir: &Path, json: &str) {
    fs::create_dir_all(dir.join("numero")).unwrap();
    fs::write(dir.join(FILE), json).unwrap();
}

/// Returns the separators of `settings`.
fn separators(settings: &Settings) -> (char, Option<char>) {
    (settings.decimal_separator, settings.grouping_separator)
}

#[test]
fn a_fresh_install_follows_the_system_and_writes_no_separators() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    let fresh = file.load_where(GERMAN);
    assert_eq!(separators(&fresh), GERMAN);

    let zoomed = Settings { zoom: 2., ..fresh };
    file.save_where(&zoomed, GERMAN).unwrap();

    let json = written_in(dir.path());
    assert!(!json.contains("separator"), "{json}");
    assert_eq!(separators(&file.load_where(AMERICAN)), AMERICAN);
}

#[test]
fn separators_that_differ_from_the_systems_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    let chosen = Settings {
        decimal_separator: ',',
        grouping_separator: None,
        ..file.load_where(AMERICAN)
    };

    file.save_where(&chosen, AMERICAN).unwrap();

    assert_eq!(separators(&file.load_where(GERMAN)), (',', None));
}

#[test]
fn settings_from_before_keep_the_point_on_every_system() {
    for before in [
        r#"{"precision": 4}"#,
        r#"{"decimal_separator": ".", "grouping_separator": ","}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = SettingsFile::in_dir(dir.path());
        write_in(dir.path(), before);

        let upgraded = file.load_where(GERMAN);
        assert_eq!(separators(&upgraded), AMERICAN, "{before}");
        file.save_where(&upgraded, AMERICAN).unwrap();

        assert_eq!(separators(&file.load_where(GERMAN)), AMERICAN, "{before}");
    }
}

#[test]
fn an_install_with_calculations_and_no_settings_keeps_the_point() {
    let dir = tempfile::tempdir().unwrap();
    let paths = crate::library::LibraryPaths::in_dir(dir.path());
    paths.open(None).create("1.5 + 1").unwrap();
    let file = SettingsFile::in_dir(dir.path());

    let upgraded = file.load_where(GERMAN);
    assert_eq!(separators(&upgraded), AMERICAN);
    file.save_where(&upgraded, GERMAN).unwrap();

    assert_eq!(separators(&file.load_where(GERMAN)), AMERICAN);
}

#[test]
fn a_fresh_install_stays_one_once_it_has_calculations() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());

    assert!(file.create_if_missing(), "the first launch");
    let paths = crate::library::LibraryPaths::in_dir(dir.path());
    paths.open(None).create("1,5 + 1").unwrap();

    assert!(!file.load().keeps_separators);
    assert!(!file.create_if_missing(), "a later one");
    fs::remove_file(dir.path().join(FILE)).unwrap();
    assert!(!file.create_if_missing(), "it has calculations");
}

#[test]
fn creating_the_settings_file_leaves_one_that_is_there_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = SettingsFile::in_dir(dir.path());
    write_in(dir.path(), "{ nope");

    file.create_if_missing();

    assert_eq!(written_in(dir.path()), "{ nope");
}

#[test]
fn a_file_that_doesnt_parse_still_says_which_rule_its_separators_follow() {
    for (broken, expected) in [
        (r#"{"version":2,"precision":"4"}"#, GERMAN),
        (r#"{"version": 2, "precision": 4,}"#, GERMAN),
        (r#"{"version":1,"precision":"4"}"#, AMERICAN),
        (
            r#"{"extra":{"version":1},"version":2,"precision":"4"}"#,
            GERMAN,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = SettingsFile::in_dir(dir.path());
        if expected == GERMAN {
            crate::library::LibraryPaths::in_dir(dir.path())
                .open(None)
                .create("2,5 * 2")
                .unwrap();
        }
        write_in(dir.path(), broken);

        assert_eq!(separators(&file.load_where(GERMAN)), expected, "{broken}");
    }
}

#[test]
fn the_systems_own_grouping_character_is_kept_and_read_back() {
    for grouping in ['\u{a0}', '\u{202f}', '\'', '\u{2019}'] {
        let settings = Settings {
            decimal_separator: ',',
            grouping_separator: Some(grouping),
            ..Settings::default()
        }
        .checked();
        assert_eq!(settings.grouping_separator, Some(grouping));

        let engine = numero_engine::Engine::new(settings.config());
        let shown = engine.evaluate(&format!("1{grouping}234,5 + 1"));
        assert_eq!(shown[0].display, Some(format!("1{grouping}235,5")));
    }
}
