//! Every locale Numi's engine ships, as embedded phrase tables generated
//! from its `.strings` files (`data/<locale>/`). English is always merged
//! in underneath the chosen locale, as Numi does.

/// `(locale, vocab.txt, currency.txt)`.
pub const LOCALES: &[(&str, &str, &str)] = &[
    (
        "af",
        include_str!("../data/af/vocab.txt"),
        include_str!("../data/af/currency.txt"),
    ),
    (
        "bs-BA",
        include_str!("../data/bs-BA/vocab.txt"),
        include_str!("../data/bs-BA/currency.txt"),
    ),
    (
        "cs",
        include_str!("../data/cs/vocab.txt"),
        include_str!("../data/cs/currency.txt"),
    ),
    (
        "da",
        include_str!("../data/da/vocab.txt"),
        include_str!("../data/da/currency.txt"),
    ),
    (
        "de",
        include_str!("../data/de/vocab.txt"),
        include_str!("../data/de/currency.txt"),
    ),
    (
        "de-AT",
        include_str!("../data/de-AT/vocab.txt"),
        include_str!("../data/de-AT/currency.txt"),
    ),
    (
        "de-CH",
        include_str!("../data/de-CH/vocab.txt"),
        include_str!("../data/de-CH/currency.txt"),
    ),
    (
        "es",
        include_str!("../data/es/vocab.txt"),
        include_str!("../data/es/currency.txt"),
    ),
    (
        "fi",
        include_str!("../data/fi/vocab.txt"),
        include_str!("../data/fi/currency.txt"),
    ),
    (
        "fr",
        include_str!("../data/fr/vocab.txt"),
        include_str!("../data/fr/currency.txt"),
    ),
    (
        "he",
        include_str!("../data/he/vocab.txt"),
        include_str!("../data/he/currency.txt"),
    ),
    (
        "it",
        include_str!("../data/it/vocab.txt"),
        include_str!("../data/it/currency.txt"),
    ),
    (
        "ja",
        include_str!("../data/ja/vocab.txt"),
        include_str!("../data/ja/currency.txt"),
    ),
    (
        "ko",
        include_str!("../data/ko/vocab.txt"),
        include_str!("../data/ko/currency.txt"),
    ),
    (
        "nl",
        include_str!("../data/nl/vocab.txt"),
        include_str!("../data/nl/currency.txt"),
    ),
    (
        "nl-BE",
        include_str!("../data/nl-BE/vocab.txt"),
        include_str!("../data/nl-BE/currency.txt"),
    ),
    (
        "no",
        include_str!("../data/no/vocab.txt"),
        include_str!("../data/no/currency.txt"),
    ),
    (
        "pl",
        include_str!("../data/pl/vocab.txt"),
        include_str!("../data/pl/currency.txt"),
    ),
    (
        "pt-BR",
        include_str!("../data/pt-BR/vocab.txt"),
        include_str!("../data/pt-BR/currency.txt"),
    ),
    (
        "pt-PT",
        include_str!("../data/pt-PT/vocab.txt"),
        include_str!("../data/pt-PT/currency.txt"),
    ),
    (
        "ro",
        include_str!("../data/ro/vocab.txt"),
        include_str!("../data/ro/currency.txt"),
    ),
    (
        "ru",
        include_str!("../data/ru/vocab.txt"),
        include_str!("../data/ru/currency.txt"),
    ),
    (
        "sv",
        include_str!("../data/sv/vocab.txt"),
        include_str!("../data/sv/currency.txt"),
    ),
    (
        "tr",
        include_str!("../data/tr/vocab.txt"),
        include_str!("../data/tr/currency.txt"),
    ),
    (
        "uk",
        include_str!("../data/uk/vocab.txt"),
        include_str!("../data/uk/currency.txt"),
    ),
    (
        "zh-Hans",
        include_str!("../data/zh-Hans/vocab.txt"),
        include_str!("../data/zh-Hans/currency.txt"),
    ),
    (
        "zh-Hant",
        include_str!("../data/zh-Hant/vocab.txt"),
        include_str!("../data/zh-Hant/currency.txt"),
    ),
];

/// Returns the shipped phrase-table ID for a POSIX or BCP-47 language tag.
/// Prefers the region variant, then the script variant and bare language.
/// For Chinese tags without a script, CN and SG select Simplified Chinese,
/// and TW, HK and MO select Traditional Chinese.
/// Norwegian Bokmål and Nynorsk select the shared Norwegian table.
/// English, C, POSIX and unsupported tags return `None`.
pub fn locale_for_language(tag: &str) -> Option<&'static str> {
    let mut parts = tag.trim().split(['.', '@']).next()?.split(['-', '_']);
    let language = parts.next()?;
    let language = if ["nb", "nn"]
        .iter()
        .any(|alias| alias.eq_ignore_ascii_case(language))
    {
        "no"
    } else {
        language
    };
    let qualifier = parts.next();
    let script = qualifier.filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()));
    let region = if script.is_some() {
        parts.next()
    } else {
        qualifier
    };
    let shipped = |variant: Option<&str>| {
        LOCALES.iter().find_map(|&(id, _, _)| {
            let (base, suffix) = id
                .split_once('-')
                .map_or((id, None), |(base, suffix)| (base, Some(suffix)));
            (base.eq_ignore_ascii_case(language)
                && match (variant, suffix) {
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    (None, None) => true,
                    _ => false,
                })
            .then_some(id)
        })
    };
    region
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .and_then(|region| shipped(Some(region)))
        .or_else(|| script.and_then(|script| shipped(Some(script))))
        .or_else(|| {
            if !language.eq_ignore_ascii_case("zh") || script.is_some() {
                return None;
            }
            match region?.to_ascii_uppercase().as_str() {
                "CN" | "SG" => shipped(Some("Hans")),
                "TW" | "HK" | "MO" => shipped(Some("Hant")),
                _ => None,
            }
        })
        .or_else(|| shipped(None))
}

/// Return the OS separators for a numeric locale tag, with a fallback for
/// unavailable locales or separator pairs outside the supported alphabet.
pub fn number_separators(tag: &str) -> (char, char) {
    system_separators(tag).unwrap_or_else(|| fallback_separators(tag))
}

/// Returns the platform decimal and grouping characters for an installed locale.
/// Returns no pair if the locale utility or a supported separator is unavailable.
fn system_separators(tag: &str) -> Option<(char, char)> {
    let output = std::process::Command::new("locale")
        .args(["decimal_point", "thousands_sep"])
        .env("LC_ALL", tag)
        .output()
        .ok()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return None;
    }
    let mut lines = str::from_utf8(&output.stdout).ok()?.lines();
    let decimal = lines.next()?.parse::<char>().ok()?;
    let grouping = lines.next()?.parse::<char>().ok()?;
    (decimal != grouping
        && matches!(decimal, '.' | ',')
        && matches!(
            grouping,
            '.' | ',' | ' ' | '\u{a0}' | '\u{202f}' | '\'' | '’'
        ))
    .then_some((decimal, grouping))
}

/// Returns the fallback number separators for a POSIX or BCP-47 locale tag.
fn fallback_separators(tag: &str) -> (char, char) {
    let Some(base) = tag.split(['.', '@']).next() else {
        return ('.', ',');
    };
    let base = base.to_ascii_lowercase().replace('_', "-");
    match (locale_for_language(tag), base.as_str()) {
        (
            _,
            "es-419" | "es-cu" | "es-do" | "es-gt" | "es-hn" | "es-mx" | "es-ni" | "es-pa"
            | "es-pe" | "es-pr" | "es-sv" | "es-us",
        ) => ('.', ','),
        (_, "es-cr" | "fr-ca") => (',', '\u{a0}'),
        (Some("af" | "cs" | "de-AT" | "fi" | "no" | "pl" | "pt-PT" | "ru" | "sv" | "uk"), _) => {
            (',', '\u{a0}')
        }
        (Some("fr"), _) => (',', '\u{202f}'),
        (Some("bs-BA" | "da" | "de" | "es" | "it" | "nl" | "nl-BE" | "pt-BR" | "ro" | "tr"), _) => {
            (',', '.')
        }
        (Some("de-CH"), _) => ('.', '’'),
        _ => ('.', ','),
    }
}

/// Match a POSIX or BCP-47 tag to Chrono's date and time locale data.
///
/// A language-only tag uses the usual region for that language. The C
/// locale and unrecognized tags use the engine's default formatting.
pub fn date_time_locale(tag: &str) -> Option<chrono::Locale> {
    let (base, modifier) = tag.split_once('@').unwrap_or((tag, ""));
    let base = base.split('.').next()?.replace('-', "_");
    let mut parts = base.split('_');
    let language = parts.next()?.to_ascii_lowercase();
    let language = if language == "no" { "nb" } else { &language };
    let qualifier = parts.next();
    let (script, region) = match qualifier {
        Some(part) if part.len() == 4 => (Some(part), parts.next()),
        other => (None, other),
    };
    let default_region = match language {
        "af" => "ZA",
        "ar" => "SA",
        "bs" => "BA",
        "cs" => "CZ",
        "da" => "DK",
        "en" => "US",
        "el" => "GR",
        "ja" => "JP",
        "ko" => "KR",
        "nb" | "nn" => "NO",
        "sv" => "SE",
        "uk" => "UA",
        "zh" if script.is_some_and(|s| s.eq_ignore_ascii_case("Hant")) => "TW",
        "zh" => "CN",
        _ => language,
    };
    let base = format!(
        "{language}_{}",
        region.unwrap_or(default_region).to_ascii_uppercase()
    );
    if !modifier.is_empty()
        && let Ok(locale) = format!("{base}@{modifier}").parse()
    {
        return Some(locale);
    }
    base.parse()
        .or_else(|_| format!("{language}_{}", default_region.to_ascii_uppercase()).parse())
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_time_tags_keep_regions_and_accept_norwegian_aliases() {
        assert_eq!(date_time_locale("en-GB"), Some(chrono::Locale::en_GB));
        assert_eq!(date_time_locale("no_NO.UTF-8"), Some(chrono::Locale::nb_NO));
        assert_eq!(date_time_locale("C.UTF-8"), None);
    }

    /// Checks POSIX and BCP-47 tags against the shipped phrase-table IDs.
    #[test]
    fn language_tags_select_shipped_locales() {
        for (tag, id) in [
            ("de_DE.UTF-8", Some("de")),
            ("de-AT", Some("de-AT")),
            ("de-Latn-CH", Some("de-CH")),
            ("PT_br", Some("pt-BR")),
            ("pt-PT-u-nu-latn", Some("pt-PT")),
            ("zh-Hans-CN", Some("zh-Hans")),
            ("zh_CN.UTF-8", Some("zh-Hans")),
            ("zh-CN", Some("zh-Hans")),
            ("zh-SG", Some("zh-Hans")),
            ("zh-TW", Some("zh-Hant")),
            ("zh-hk", Some("zh-Hant")),
            ("zh-MO", Some("zh-Hant")),
            ("zh-Hant-CN", Some("zh-Hant")),
            ("zh-Hans-TW", Some("zh-Hans")),
            ("zh_Hant_TW.UTF-8", Some("zh-Hant")),
            ("ja_JP.UTF-8@calendar", Some("ja")),
            ("nb_NO.UTF-8", Some("no")),
            ("nb-NO", Some("no")),
            ("nn_NO", Some("no")),
            ("pt", None),
            ("en-US", None),
            ("C.UTF-8", None),
            ("POSIX", None),
            ("xx-YY", None),
            ("", None),
        ] {
            assert_eq!(locale_for_language(tag), id, "{tag}");
        }
    }
}
