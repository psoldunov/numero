//! What the system says about the user's locale: the language, which picks
//! the engine's vocabulary, the regional date and time formats, and the
//! number separators, which a user who never chose any starts with, as Numi
//! takes its own from `Locale.current` (`docs/numi-spec-ui.md` §1.2).

use std::sync::OnceLock;

use chrono::Locale;
use numero_engine::{Config, date_time_locale};

use crate::settings::{GROUPINGS, SYSTEM_GROUPINGS};

/// A decimal separator, and the grouping separator beside it, if any.
pub(crate) type Separators = (char, Option<char>);

/// The system's separators, once read at start.
static SEPARATORS: OnceLock<Separators> = OnceLock::new();

/// The system's date and time formats, once read at start.
static DATE_TIME: OnceLock<Option<Locale>> = OnceLock::new();

/// Reads the system's number, date and time formats for [`separators`] and
/// [`date_time`] to answer with. Call it once, at start, before the settings
/// are loaded. Tests never call it, so they see the engine's own.
pub(crate) fn read_formats() {
    if let Some(found) = platform::separators() {
        let _ = SEPARATORS.set(found);
    }
    let _ = DATE_TIME.set(platform::time_tag().as_deref().and_then(date_time_locale));
}

/// Returns the locale dates and times are written in: the system's, when it
/// was read and is one the engine knows, else `None`, the engine's own.
pub(crate) fn date_time() -> Option<Locale> {
    DATE_TIME.get().copied().flatten()
}

/// Returns the separators a user who never chose any starts with: the
/// system's, when they were read, else the engine's.
pub(crate) fn separators() -> Separators {
    SEPARATORS.get().copied().unwrap_or_else(|| {
        let config = Config::default();
        (config.decimal_separator, config.grouping_separator)
    })
}

/// Returns the user's language tag, such as `de-DE` or `pt_BR.UTF-8`, if
/// the system names one.
pub(crate) fn language() -> Option<String> {
    platform::language()
}

/// Returns the separators the settings keep that stand for the system's own
/// `decimal` and `grouping` strings: a grouping the engine reads is passed
/// through, any other space groups as a plain one, and the rest is dropped.
/// `None`, leaving the engine's own, when the decimal one is neither `.` nor
/// `,`, or when there is a point and nothing to group with, as in the `C`
/// locale.
fn offered(decimal: &str, grouping: &str) -> Option<Separators> {
    let decimal = match decimal {
        "." => '.',
        "," => ',',
        _ => return None,
    };
    let grouping = match grouping.chars().next() {
        Some(found) if GROUPINGS.contains(&Some(found)) || SYSTEM_GROUPINGS.contains(&found) => {
            Some(found)
        }
        Some(found) if found.is_whitespace() => Some(' '),
        None if decimal == '.' => return None,
        Some(_) | None => None,
    };
    Some((decimal, grouping.filter(|found| *found != decimal)))
}

/// The variables that name Linux's date and time locale, first set wins.
#[cfg(any(target_os = "linux", test))]
const TIME_VARIABLES: [&str; 3] = ["LC_ALL", "LC_TIME", "LANG"];

/// Returns the first of the environment variables `names` that `variable`
/// reads as set and not empty.
#[cfg(any(target_os = "linux", test))]
fn first_set(names: &[&str], variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    names
        .iter()
        .filter_map(|name| variable(name))
        .find(|value| !value.is_empty())
}

#[cfg(target_os = "macos")]
mod platform {
    //! macOS: the preferred languages and the current region's separators.

    use objc2_foundation::NSLocale;

    use super::Separators;

    /// Returns the first of the user's preferred languages.
    pub(super) fn language() -> Option<String> {
        NSLocale::preferredLanguages()
            .firstObject()
            .map(|tag| tag.to_string())
    }

    /// Returns the tag of the current region's locale, which dates and times
    /// follow.
    pub(super) fn time_tag() -> Option<String> {
        Some(NSLocale::currentLocale().localeIdentifier().to_string())
    }

    /// Returns the current locale's separators, as [`super::offered`] takes
    /// them.
    pub(super) fn separators() -> Option<Separators> {
        let locale = NSLocale::currentLocale();
        super::offered(
            &locale.decimalSeparator().to_string(),
            &locale.groupingSeparator().to_string(),
        )
        .or_else(|| {
            let (decimal, grouping) =
                numero_engine::number_separators(&locale.localeIdentifier().to_string());
            super::offered(&decimal.to_string(), &grouping.to_string())
        })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    //! Linux: the language and the numeric locale the environment names.

    use super::Separators;

    /// Returns the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set.
    pub(super) fn language() -> Option<String> {
        super::first_set(&["LC_ALL", "LC_MESSAGES", "LANG"], |name| {
            std::env::var(name).ok()
        })
    }

    /// Returns the first of `LC_ALL`, `LC_TIME` and `LANG` that is set.
    pub(super) fn time_tag() -> Option<String> {
        super::first_set(&super::TIME_VARIABLES, |name| std::env::var(name).ok())
    }

    /// Return the separators for the first nonempty numeric locale variable.
    pub(super) fn separators() -> Option<Separators> {
        let tag = super::first_set(&["LC_ALL", "LC_NUMERIC", "LANG"], |name| {
            std::env::var(name).ok()
        })?;
        let (decimal, grouping) = numero_engine::number_separators(&tag);
        super::offered(&decimal.to_string(), &grouping.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_variable_that_is_set_names_the_language() {
        let names = ["LC_ALL", "LC_MESSAGES", "LANG"];
        let of = |set: &[(&str, &str)]| {
            first_set(&names, |name| {
                set.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };

        assert_eq!(
            of(&[("LANG", "fr_FR"), ("LC_MESSAGES", "de_DE.UTF-8")]),
            Some("de_DE.UTF-8".to_owned())
        );
        assert_eq!(
            of(&[("LC_ALL", ""), ("LANG", "pt_BR.UTF-8")]),
            Some("pt_BR.UTF-8".to_owned())
        );
        assert_eq!(of(&[]), None);
    }

    #[test]
    fn linux_takes_its_date_formats_from_the_time_variables() {
        let of = |name: &str| match name {
            "LC_TIME" => Some("en_GB.UTF-8".to_owned()),
            "LANG" => Some("de_DE.UTF-8".to_owned()),
            _ => None,
        };

        let found = first_set(&TIME_VARIABLES, of).and_then(|tag| date_time_locale(&tag));

        assert_eq!(found, Some(Locale::en_GB));
    }

    #[test]
    fn the_systems_separators_become_ones_the_settings_offer() {
        assert_eq!(offered(".", ","), Some(('.', Some(','))));
        assert_eq!(offered(",", "."), Some((',', Some('.'))));
        for kept in ["\u{a0}", "\u{202f}", "'", "\u{2019}"] {
            assert_eq!(offered(",", kept), Some((',', kept.chars().next())));
        }
        assert_eq!(offered(",", "\u{2009}"), Some((',', Some(' '))));
        assert_eq!(offered(",", ""), Some((',', None)));
        assert_eq!(offered(".", ""), None, "the C locale");
        assert_eq!(offered("\u{66b}", "\u{66c}"), None);
    }
}
