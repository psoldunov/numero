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

#[cfg(test)]
mod tests {
    use super::*;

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
