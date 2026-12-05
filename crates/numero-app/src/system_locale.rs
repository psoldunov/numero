//! What the system says about the user's locale: the language, which picks
//! the engine's vocabulary, and the number separators, which a user who
//! never chose any starts with, as Numi takes its own from `Locale.current`
//! (`docs/numi-spec-ui.md` §1.2).

use std::sync::OnceLock;

use numero_engine::Config;

/// A decimal separator, and the grouping separator beside it, if any.
pub(crate) type Separators = (char, Option<char>);

/// The system's separators, once read at start.
static SEPARATORS: OnceLock<Separators> = OnceLock::new();

/// Reads the system's separators for [`separators`] to answer with. Call it
/// once, at start, before the settings are loaded. Tests never call it, so
/// they see the engine's own.
pub(crate) fn read_separators() {
    if let Some(found) = platform::separators() {
        let _ = SEPARATORS.set(found);
    }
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

/// Returns the separators the settings offer that stand for the system's own
/// `decimal` and `grouping` strings: any space groups as a plain one, and a
/// grouping the settings don't offer is dropped. `None`, leaving the engine's
/// own, when the decimal one is neither `.` nor `,`, or when there is a point
/// and nothing to group with, as in the `C` locale.
fn offered(decimal: &str, grouping: &str) -> Option<Separators> {
    let decimal = match decimal {
        "." => '.',
        "," => ',',
        _ => return None,
    };
    let grouping = match grouping.chars().next() {
        Some(found @ ('.' | ',')) => Some(found),
        Some(found) if found.is_whitespace() => Some(' '),
        None if decimal == '.' => return None,
        Some(_) | None => None,
    };
    Some((decimal, grouping.filter(|found| *found != decimal)))
}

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

    /// Returns the current locale's separators, as [`super::offered`] takes
    /// them.
    pub(super) fn separators() -> Option<Separators> {
        let locale = NSLocale::currentLocale();
        super::offered(
            &locale.decimalSeparator().to_string(),
            &locale.groupingSeparator().to_string(),
        )
    }
}

#[cfg(target_os = "linux")]
mod platform {
    //! Linux: the language and the numeric locale the environment names.

    use std::process::Command;

    use super::Separators;

    /// Returns the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set.
    pub(super) fn language() -> Option<String> {
        super::first_set(&["LC_ALL", "LC_MESSAGES", "LANG"], |name| {
            std::env::var(name).ok()
        })
    }

    /// Returns the separators of the numeric locale in effect, as
    /// [`super::offered`] takes them, or `None` when they can't be asked for.
    ///
    /// # Remarks
    ///
    /// The `locale` program answers for the C library, which would otherwise
    /// need `unsafe` calls to ask, and applies `LC_ALL`, `LC_NUMERIC` and
    /// `LANG` itself.
    pub(super) fn separators() -> Option<Separators> {
        let output = Command::new("locale")
            .args(["decimal_point", "thousands_sep"])
            .output()
            .inspect_err(|error| tracing::warn!(%error, "couldn't ask for the numeric locale"))
            .ok()
            .filter(|output| output.status.success())?;
        let answer = String::from_utf8(output.stdout).ok()?;
        let mut lines = answer.split('\n');
        super::offered(lines.next()?, lines.next().unwrap_or_default())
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
    fn the_systems_separators_become_ones_the_settings_offer() {
        assert_eq!(offered(".", ","), Some(('.', Some(','))));
        assert_eq!(offered(",", "."), Some((',', Some('.'))));
        assert_eq!(offered(",", "\u{202f}"), Some((',', Some(' '))));
        assert_eq!(offered(".", "\u{2019}"), Some(('.', None)));
        assert_eq!(offered(",", ""), Some((',', None)));
        assert_eq!(offered(".", ""), None, "the C locale");
        assert_eq!(offered("\u{66b}", "\u{66c}"), None);
    }
}
