//! The user's settings: how results are formatted, the text size, light or
//! dark, the result column's width and the window's place in the desktop.
//! Kept in `<config dir>/numero/settings.json` and applied as they change.
//!
//! Every value read from the file is checked, so a hand-edited file can't
//! break the engine or the window: a field that is missing or out of range
//! takes its default. A file that doesn't parse, a field of the wrong type
//! or with an unknown value included, gives every default, and is copied to
//! `settings.json.bad` first, so a later save can't destroy it.
//!
//! The number separators decide how saved calculations read, so an update
//! must never change them. The file's `version` says which rule is in
//! force. An install made before Numero followed the system's separators
//! (no `version`, or a calculations list and no settings file) is version 1:
//! its separators are `.` and `,` until the user picks others, and are
//! always written. A fresh install is version 2: it follows the system's,
//! and writes separators only when they differ from them.
//!
//! A file that doesn't parse still gives its `version`. A deleted one gives
//! none, and nothing tells it from an older install's missing one: a fresh
//! install whose settings file is deleted keeps `.` and `,` once it has a
//! calculations list. That is accepted.

use std::path::{Path, PathBuf};
use std::{fs, io};

use numero_engine::Config;
use serde::{Deserialize, Deserializer, Serialize};

use crate::system_locale::Separators;
use crate::{json_file, system_locale};

const FILE: &str = "numero/settings.json";

/// The library's list in its state folder, which every earlier install of
/// Numero wrote on its first start.
const LIBRARY_LIST: &str = "library.json";

/// The `version` of a settings file whose separators stay as they are.
const KEPT_SEPARATORS: u32 = 1;
/// The `version` of a settings file whose missing separators are the
/// system's.
const SYSTEM_SEPARATORS: u32 = 2;

/// The text never gets smaller or larger than this, zoomed or not.
pub(crate) const MIN_FONT_SIZE: f32 = 10.;
pub(crate) const MAX_FONT_SIZE: f32 = 36.;
/// How far zooming may move the text from its font size's.
pub(crate) const MIN_ZOOM: f32 = -4.;
pub(crate) const MAX_ZOOM: f32 = 24.;
pub(crate) const MAX_PRECISION: usize = 10;

/// Numi's result column is 120 px wide to begin with
/// (`docs/numi-spec-ui.md` §1.4).
pub(crate) const DEFAULT_RESULT_PANE_WIDTH: f32 = 120.;
const MIN_RESULT_PANE_WIDTH: f32 = 40.;
const MAX_RESULT_PANE_WIDTH: f32 = 2000.;

/// The characters a number may group its thousands with on any system.
pub(crate) const GROUPINGS: [Option<char>; 4] = [None, Some(','), Some('.'), Some(' ')];

/// The grouping characters some systems use besides [`GROUPINGS`]: the
/// no-break spaces and the apostrophes. The engine reads the narrow space
/// and the apostrophes inside a number only when set to that exact one.
pub(crate) const SYSTEM_GROUPINGS: [char; 4] = ['\u{a0}', '\u{202f}', '\'', '\u{2019}'];

/// Light or dark. Numi starts in its night theme (`nightTheme` defaults to
/// true, `docs/numi-spec.md` §12.2), so Numero does too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Appearance {
    /// As the desktop is.
    System,
    Light,
    #[default]
    Dark,
}

/// Numi's font size choice (`docs/numi-spec-ui.md` §1.3): three fixed
/// sizes, or Dynamic, which grows with the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FontSize {
    #[default]
    Dynamic,
    Small,
    Medium,
    Large,
}

impl FontSize {
    pub(crate) const ALL: [Self; 4] = [Self::Dynamic, Self::Small, Self::Medium, Self::Large];

    /// The name of the size as the preferences show it.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Dynamic => "Dynamic",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    /// The text size, in points, in a window `window_width` wide.
    pub(crate) fn points(self, window_width: f32) -> f32 {
        match self {
            Self::Small => 13.,
            Self::Medium => 15.,
            Self::Large => 17.,
            Self::Dynamic if window_width > 800. => 17.,
            Self::Dynamic if window_width > 600. => 15.,
            Self::Dynamic if window_width > 400. => 14.,
            Self::Dynamic => 13.,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub precision: usize,
    #[serde(skip)]
    pub decimal_separator: char,
    #[serde(skip)]
    pub grouping_separator: Option<char>,
    /// Whether the separators are written even when they are the system's:
    /// the install is older than following the system's.
    #[serde(skip)]
    pub keeps_separators: bool,
    pub ppi: f64,
    pub em_px: f64,
    pub text_size: FontSize,
    /// What the zoom shortcuts added to the font size's text size, in px.
    pub zoom: f32,
    pub appearance: Appearance,
    /// The result column's width before the window's bounds clamp it, under
    /// Numi's own key.
    #[serde(rename = "resultPaneWidth")]
    pub result_pane_width: f32,
    /// Numi's "Show in menu bar": a tray / status item, no dock icon on
    /// macOS, and the window toggles from the item.
    pub menu_bar_mode: bool,
    /// Keep the window above others.
    pub always_on_top: bool,
    /// The global shortcut that shows and hides the window, as a GPUI
    /// keystroke (`ctrl-alt-space`). Numi ships none.
    pub hotkey: Option<String>,
    /// Where the calculations are kept, one `.txt` file each; `None` is the
    /// default folder under the data directory.
    pub calculations_dir: Option<PathBuf>,
}

/// A ppi or em size stays below this.
const SIZE_LIMIT: f64 = 10_000.;

/// Whether `value` is a ppi or em size the settings keep: positive and below
/// [`SIZE_LIMIT`].
pub(crate) fn is_size(value: f64) -> bool {
    value > 0. && value < SIZE_LIMIT
}

impl Default for Settings {
    /// The engine's default precision and units, the system's separators,
    /// which are followed, and the app's own defaults for the rest.
    fn default() -> Self {
        let config = Config::default();
        let (decimal_separator, grouping_separator) = system_locale::separators();
        Self {
            precision: config.precision,
            decimal_separator,
            grouping_separator,
            keeps_separators: false,
            ppi: config.ppi,
            em_px: config.em_px,
            text_size: FontSize::default(),
            zoom: 0.,
            appearance: Appearance::default(),
            result_pane_width: DEFAULT_RESULT_PANE_WIDTH,
            menu_bar_mode: false,
            always_on_top: false,
            hotkey: None,
            calculations_dir: None,
        }
    }
}

impl Settings {
    /// Returns the settings an install older than following the system's
    /// separators starts from: the defaults, with the engine's separators,
    /// which are kept.
    fn older_install() -> Self {
        let config = Config::default();
        Self {
            decimal_separator: config.decimal_separator,
            grouping_separator: config.grouping_separator,
            keeps_separators: true,
            ..Self::default()
        }
    }

    /// The settings with every value in range: anything out of it takes its
    /// default, and a grouping separator equal to the decimal one is
    /// dropped, since `1.234` would read two ways. An older install's
    /// default decimal separator is the engine's.
    pub(crate) fn checked(self) -> Self {
        let default = if self.keeps_separators {
            Self::older_install()
        } else {
            Self::default()
        };
        let sized = |value: f64, fallback: f64| if is_size(value) { value } else { fallback };
        let decimal_separator = if matches!(self.decimal_separator, '.' | ',') {
            self.decimal_separator
        } else {
            default.decimal_separator
        };
        let grouping_separator = self
            .grouping_separator
            .filter(|grouping| {
                GROUPINGS.contains(&Some(*grouping)) || SYSTEM_GROUPINGS.contains(grouping)
            })
            .filter(|grouping| *grouping != decimal_separator);
        Self {
            precision: self.precision.min(MAX_PRECISION),
            decimal_separator,
            grouping_separator,
            keeps_separators: self.keeps_separators,
            ppi: sized(self.ppi, default.ppi),
            em_px: sized(self.em_px, default.em_px),
            text_size: self.text_size,
            zoom: clamp_or(self.zoom, MIN_ZOOM, MAX_ZOOM, default.zoom),
            appearance: self.appearance,
            result_pane_width: clamp_or(
                self.result_pane_width,
                MIN_RESULT_PANE_WIDTH,
                MAX_RESULT_PANE_WIDTH,
                default.result_pane_width,
            ),
            menu_bar_mode: self.menu_bar_mode,
            always_on_top: self.always_on_top,
            hotkey: self.hotkey.filter(|hotkey| !hotkey.trim().is_empty()),
            calculations_dir: self.calculations_dir.filter(|dir| dir.is_absolute()),
        }
    }

    /// The engine's part of the settings, with the system's date and time
    /// formats, which have no setting.
    pub(crate) fn config(&self) -> Config {
        Config {
            precision: self.precision,
            decimal_separator: self.decimal_separator,
            grouping_separator: self.grouping_separator,
            ppi: self.ppi,
            em_px: self.em_px,
            date_time: system_locale::date_time(),
        }
    }

    /// The text size in a window `window_width` wide: the font size's,
    /// zoomed, within the limits.
    pub(crate) fn points(&self, window_width: f32) -> f32 {
        (self.text_size.points(window_width) + self.zoom).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    }
}

/// `value` within `min..=max`, or `fallback` when it isn't a number.
fn clamp_or(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

/// The settings as the file holds them: the rule the separators follow, the
/// separators when they are written, and the rest.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decimal_separator: Option<char>,
    /// `Some(None)` is a written `null`: no grouping.
    #[serde(
        default,
        deserialize_with = "written",
        skip_serializing_if = "Option::is_none"
    )]
    grouping_separator: Option<Option<char>>,
    #[serde(flatten)]
    rest: Settings,
}

impl Stored {
    /// Returns the file form of `settings` where the system's separators are
    /// `system`: separators that are followed and are the system's are left
    /// out.
    fn of(settings: &Settings, system: Separators) -> Self {
        let chosen = (settings.decimal_separator, settings.grouping_separator);
        let written = settings.keeps_separators || chosen != system;
        Self {
            version: Some(if settings.keeps_separators {
                KEPT_SEPARATORS
            } else {
                SYSTEM_SEPARATORS
            }),
            decimal_separator: written.then_some(settings.decimal_separator),
            grouping_separator: written.then_some(settings.grouping_separator),
            rest: settings.clone(),
        }
    }

    /// Returns the checked settings the file means, where the system's
    /// separators are `system`.
    fn settings(self, system: Separators) -> Settings {
        let keeps_separators = self.version.unwrap_or(KEPT_SEPARATORS) < SYSTEM_SEPARATORS;
        let (decimal_separator, grouping_separator) = if keeps_separators {
            let older = Settings::older_install();
            (older.decimal_separator, older.grouping_separator)
        } else {
            system
        };
        Settings {
            decimal_separator: self.decimal_separator.unwrap_or(decimal_separator),
            grouping_separator: self.grouping_separator.unwrap_or(grouping_separator),
            keeps_separators,
            ..self.rest
        }
        .checked()
    }
}

/// Reads a value that is in the file, `null` included, from `deserializer`,
/// as `Some`, so it differs from one left out.
///
/// # Errors
///
/// When the value isn't a character or `null`.
fn written<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<char>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// Returns the number the settings file's `text` gives as its `version`: the
/// top-level one where the text is JSON. Broken JSON is searched for the
/// first `"version"`, so a file broken elsewhere still says it.
fn written_version(text: &str) -> Option<u32> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
        return u32::try_from(json.get("version")?.as_u64()?).ok();
    }
    let (_, after) = text.split_once("\"version\"")?;
    let value = after.trim_start().strip_prefix(':')?.trim_start();
    let digits = value
        .find(|found: char| !found.is_ascii_digit())
        .unwrap_or(value.len());
    value[..digits].parse().ok()
}

/// Where the settings are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsFile {
    path: PathBuf,
    /// The library's list, which tells an older install from a fresh one
    /// while there is no settings file.
    library_list: Option<PathBuf>,
}

impl SettingsFile {
    /// The settings file under the user's config directory, or `None` where
    /// the system names none.
    pub(crate) fn from_env() -> Option<Self> {
        dirs::config_dir().map(|dir| Self {
            library_list: numero_library::state_dir().map(|state| state.join(LIBRARY_LIST)),
            ..Self::in_dir(&dir)
        })
    }

    /// The settings file inside `dir`, with the library's list kept in `dir`
    /// too, as tests keep them.
    pub(crate) fn in_dir(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE),
            library_list: Some(dir.join(LIBRARY_LIST)),
        }
    }

    /// The saved settings, checked, or the defaults when there are none or
    /// they can't be used. A file that doesn't parse still decides by its
    /// `version` which separators they take; without one, an older install's
    /// when the library has a list.
    pub(crate) fn load(&self) -> Settings {
        self.load_where(system_locale::separators())
    }

    /// Returns what [`SettingsFile::load`] does where the system's
    /// separators are `system`.
    fn load_where(&self, system: Separators) -> Settings {
        json_file::load::<Stored>(&self.path)
            .map_or_else(|| self.unread(system), |stored| stored.settings(system))
    }

    /// Returns the settings where the file gives none and the system's
    /// separators are `system`: the defaults, with the separators of the
    /// file's `version`, or of an older install when it names none and the
    /// library has a list.
    fn unread(&self, system: Separators) -> Settings {
        let version = fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| written_version(&text));
        let version = version.or_else(|| self.has_library_list().then_some(KEPT_SEPARATORS));
        Stored {
            version: Some(version.unwrap_or(SYSTEM_SEPARATORS)),
            decimal_separator: None,
            grouping_separator: None,
            rest: Settings::default(),
        }
        .settings(system)
    }

    /// Whether the library has written its list, as every install that has
    /// kept a calculation has.
    fn has_library_list(&self) -> bool {
        self.library_list.as_ref().is_some_and(|list| list.exists())
    }

    /// Writes the settings file when there is none yet, so that which rule
    /// the separators follow is decided once, before the first start of a
    /// fresh install gives the library a list. Call it at start, before the
    /// library is opened. A file that can't be written is logged. Returns
    /// whether this is the app's first launch: there was neither a settings
    /// file nor a calculations list.
    pub(crate) fn create_if_missing(&self) -> bool {
        if !matches!(self.path.try_exists(), Ok(false)) {
            return false;
        }
        let first_launch = !self.has_library_list();
        if let Err(error) = self.save(&self.load()) {
            tracing::error!(%error, "couldn't create the settings file");
        }
        first_launch
    }

    /// Writes `settings` to the file.
    ///
    /// # Errors
    ///
    /// When the file or its folder can't be written.
    pub(crate) fn save(&self, settings: &Settings) -> io::Result<()> {
        self.save_where(settings, system_locale::separators())
    }

    /// Does what [`SettingsFile::save`] does where the system's separators
    /// are `system`.
    ///
    /// # Errors
    ///
    /// When the file or its folder can't be written.
    fn save_where(&self, settings: &Settings, system: Separators) -> io::Result<()> {
        json_file::save(&self.path, &Stored::of(settings, system))
    }
}

#[cfg(test)]
mod tests;
