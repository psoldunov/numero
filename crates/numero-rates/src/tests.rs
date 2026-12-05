#![allow(clippy::unwrap_used)]

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use numero_engine::Rates;

use super::*;

const FIAT_OK: &str = include_str!("../tests/fixtures/fiat_ok.json");
const CRYPTO_OK: &str = include_str!("../tests/fixtures/crypto_ok.json");

/// Converts a fixture timestamp in Unix seconds to UTC.
///
/// # Panics
///
/// Panics if `secs` is outside Chrono's supported range.
fn ts(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap()
}

/// Checks that a USD response normalizes ticker case and drops non-positive rates.
#[test]
fn fiat_parses_and_uppercases_and_drops_bad_rates() {
    let fiat = parse_fiat(FIAT_OK).unwrap();
    assert_eq!(fiat["EUR"], 0.86);
    assert_eq!(fiat["GBP"], 0.75);
    assert_eq!(fiat["USD"], 1.0);
    assert!(!fiat.contains_key("BAD"));
    assert!(!fiat.contains_key("NEG"));
}

/// Checks that a provider error response returns a parse error.
#[test]
fn fiat_error_result_is_parse_error() {
    let body = r#"{"result":"error","error-type":"unsupported-code"}"#;
    assert!(matches!(parse_fiat(body), Err(Error::Parse(_))));
}

/// Checks that a successful response without a rate table returns a parse error.
#[test]
fn fiat_missing_rates_is_parse_error() {
    let body = r#"{"result":"success","base_code":"USD"}"#;
    assert!(matches!(parse_fiat(body), Err(Error::Parse(_))));
}

#[test]
fn fetching_rates_rejects_a_usd_only_fiat_response() {
    let result = fetch_with(
        |url| {
            Ok(if url == FIAT_URL {
                r#"{"result":"success","base_code":"USD","rates":{"usd":1,"EUR":0,"GBP":-2}}"#
            } else {
                CRYPTO_OK
            }
            .into())
        },
        || None,
        &Mutex::new(None),
    );
    assert!(matches!(result, Err(Error::Parse(_))));
}

/// Checks that a non-JSON fiat response returns a parse error.
#[test]
fn fiat_malformed_json_is_parse_error() {
    assert!(matches!(parse_fiat("<html>oops"), Err(Error::Parse(_))));
}

/// Checks that crypto prices become units per USD and invalid or missing quotes are skipped.
#[test]
fn crypto_inverts_prices_and_skips_missing_and_zero() {
    let crypto = parse_crypto(CRYPTO_OK).unwrap();
    assert_eq!(crypto["BTC"], 1.0 / 50000.0);
    assert_eq!(crypto["ETH"], 1.0 / 2000.0);
    assert!(!crypto.contains_key("DOGE"), "zero price");
    assert!(!crypto.contains_key("SOL"), "no usd field");
    assert!(!crypto.contains_key("ADA"), "missing coin");
    assert_eq!(crypto.len(), 2);
}

/// Checks that malformed crypto JSON yields a parse error.
#[test]
fn crypto_malformed_json_is_parse_error() {
    assert!(matches!(parse_crypto("not json"), Err(Error::Parse(_))));
}

/// Checks that the configured coin IDs and tickers are unique.
#[test]
fn crypto_table_has_unique_ids_and_tickers() {
    let mut ids: Vec<_> = CRYPTO_COINS.iter().map(|(id, _)| *id).collect();
    let mut tickers: Vec<_> = CRYPTO_COINS.iter().map(|(_, t)| *t).collect();
    ids.sort_unstable();
    tickers.sort_unstable();
    ids.dedup();
    tickers.dedup();
    assert_eq!(ids.len(), CRYPTO_COINS.len());
    assert_eq!(tickers.len(), CRYPTO_COINS.len());
}

/// Checks that crypto takes precedence, USD is set to one and the fetch time is retained.
#[test]
fn merge_crypto_wins_and_usd_is_one() {
    let fiat = HashMap::from([("USD".to_owned(), 1.02), ("BTC".to_owned(), 9.0)]);
    let crypto = HashMap::from([("BTC".to_owned(), 0.00002)]);
    let rates = merge(fiat, crypto, Some(ts(5)));
    assert_eq!(rates.per_usd["BTC"], 0.00002);
    assert_eq!(rates.per_usd["USD"], 1.0);
    assert_eq!(rates.fetched_at, Some(ts(5)));
}

/// Checks that merging empty tables still provides the USD base rate.
#[test]
fn merge_adds_usd_when_absent() {
    let rates = merge(HashMap::new(), HashMap::new(), None);
    assert_eq!(rates.per_usd["USD"], 1.0);
}

/// Checks that initial and replacement writes round-trip and leave no temporary files.
#[test]
fn cache_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("rates.json");
    let rates = Rates {
        per_usd: HashMap::from([("USD".to_owned(), 1.0), ("EUR".to_owned(), 0.86)]),
        fetched_at: Some(ts(1_760_400_000)),
    };
    save_cache_to(&path, &rates).unwrap();
    assert_eq!(load_cached_from(&path), Some(rates.clone()));

    let newer = Rates {
        fetched_at: None,
        ..rates
    };
    save_cache_to(&path, &newer).unwrap();
    assert_eq!(load_cached_from(&path), Some(newer));
    let leftovers = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(leftovers, 1);
}

/// Checks the stored cache version, Unix timestamp and quote fields.
#[test]
fn cache_file_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rates.json");
    let rates = Rates {
        per_usd: HashMap::from([("USD".to_owned(), 1.0)]),
        fetched_at: Some(ts(42)),
    };
    save_cache_to(&path, &rates).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(value["version"], 1);
    assert_eq!(value["fetched_at"], 42);
    assert_eq!(value["per_usd"]["USD"], 1.0);
}

/// Checks that an absent cache file yields no rates.
#[test]
fn load_missing_file_is_none() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_cached_from(&dir.path().join("rates.json")), None);
}

/// Checks that malformed and unsupported cache files yield no rates.
#[test]
fn load_corrupt_or_wrong_version_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rates.json");
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(load_cached_from(&path), None);
    std::fs::write(&path, r#"{"version":99,"fetched_at":null,"per_usd":{}}"#).unwrap();
    assert_eq!(load_cached_from(&path), None);
}

/// Checks the cache age cutoff and the handling of missing and future timestamps.
#[test]
fn staleness() {
    let now = ts(1_760_400_000);
    let at = |age: Duration| Rates {
        per_usd: HashMap::new(),
        fetched_at: Some(now - age),
    };
    assert!(is_stale(&Rates::default(), now), "no timestamp");
    assert!(!is_stale(&at(Duration::hours(1)), now));
    assert!(!is_stale(&at(Duration::hours(6)), now), "exactly MAX_AGE");
    assert!(is_stale(
        &at(Duration::hours(6) + Duration::seconds(1)),
        now
    ));
    assert!(!is_stale(&at(-Duration::hours(1)), now), "future timestamp");
    assert!(
        !is_stale(&at(-Duration::hours(6)), now),
        "exactly MAX_AGE ahead"
    );
    assert!(is_stale(&at(-Duration::weeks(1)), now), "clock corrected");
}

/// Checks that a non-USD fiat table returns a parse error.
#[test]
fn rejects_a_fiat_table_in_a_different_base() {
    let foreign = FIAT_OK.replace("\"base_code\":\"USD\"", "\"base_code\":\"EUR\"");
    assert!(matches!(parse_fiat(&foreign), Err(Error::Parse(_))));
}

/// Checks that an unusable inverted quote is skipped when another coin has a usable quote.
#[test]
fn overflowing_crypto_reciprocal_leaves_a_readable_fiat_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rates.json");
    let fiat = HashMap::from([("EUR".to_owned(), 0.86)]);
    let crypto = parse_crypto(r#"{"bitcoin":{"usd":1e-310},"ethereum":{"usd":2000}}"#).unwrap();
    save_cache_to(&path, &merge(fiat, crypto, None)).unwrap();
    let cached = load_cached_from(&path).unwrap();
    assert_eq!(cached.per_usd["EUR"], 0.86);
    assert_eq!(cached.per_usd["ETH"], 0.0005);
    assert!(!cached.per_usd.contains_key("BTC"));
}

/// Checks that a crypto outage keeps the cached quotes and their timestamp.
#[test]
fn crypto_outage_keeps_cached_quotes_and_timestamp() {
    let cached = Rates {
        per_usd: HashMap::from([("BTC".into(), 0.00002), ("EUR".into(), 0.7)]),
        fetched_at: Some(ts(1)),
    };
    let rates = fetch_with(
        |url| {
            if url == FIAT_URL {
                Ok(FIAT_OK.into())
            } else {
                Err(Error::Network("429".into()))
            }
        },
        || Some(cached),
        &Mutex::new(None),
    )
    .unwrap();
    assert_eq!(rates.fetched_at, Some(ts(1)));
    assert!(is_stale(&rates, Utc::now()));
    assert_eq!(rates.per_usd["EUR"], 0.86);
    assert_eq!(rates.per_usd["BTC"], 0.00002);
}

/// Checks that a malformed crypto response retains the stale disk quote for retry.
#[test]
fn malformed_crypto_response_keeps_cached_quote_and_timestamp() {
    let rates = fetch_with(
        |url| Ok(if url == FIAT_URL { FIAT_OK } else { "<html>" }.into()),
        || {
            Some(Rates {
                per_usd: HashMap::from([("BTC".into(), 0.00002)]),
                fetched_at: Some(ts(1)),
            })
        },
        &Mutex::new(None),
    )
    .unwrap();
    assert_eq!(rates.per_usd["BTC"], 0.00002);
    assert_eq!(rates.fetched_at, Some(ts(1)));
}

/// Checks that a response with only an unusable known quote keeps cached crypto stale.
#[test]
fn unusable_crypto_response_keeps_cached_quote_and_timestamp() {
    let rates = fetch_with(
        |url| {
            Ok(if url == FIAT_URL {
                FIAT_OK
            } else {
                r#"{"bitcoin":{"usd":null}}"#
            }
            .into())
        },
        || {
            Some(Rates {
                per_usd: HashMap::from([("BTC".into(), 0.00002)]),
                fetched_at: Some(ts(1)),
            })
        },
        &Mutex::new(None),
    )
    .unwrap();
    assert_eq!(rates.per_usd.get("BTC"), Some(&0.00002));
    assert_eq!(rates.fetched_at, Some(ts(1)));
    assert_eq!(rates.per_usd["EUR"], 0.86);
}

/// Checks that a successful crypto response replaces its quotes and drops omitted coins.
#[test]
fn successful_crypto_refresh_drops_omitted_coins() {
    let cached = Rates {
        per_usd: HashMap::from([("BTC".into(), 0.1), ("LTC".into(), 0.2)]),
        fetched_at: None,
    };
    let rates = fetch_with(
        |url| Ok(if url == FIAT_URL { FIAT_OK } else { CRYPTO_OK }.into()),
        || Some(cached),
        &Mutex::new(None),
    )
    .unwrap();
    assert_eq!(rates.per_usd["BTC"], 0.00002);
    assert!(!rates.per_usd.contains_key("LTC"));
    assert!(!is_stale(&rates, Utc::now()));
}

/// Checks that an empty quote object clears old crypto without making the refresh stale.
#[test]
fn empty_crypto_response_drops_all_cached_coins() {
    let rates = fetch_with(
        |url| Ok(if url == FIAT_URL { FIAT_OK } else { "{}" }.into()),
        || {
            Some(Rates {
                per_usd: HashMap::from([("BTC".into(), 0.00002)]),
                fetched_at: Some(ts(1)),
            })
        },
        &Mutex::new(None),
    )
    .unwrap();
    assert!(!rates.per_usd.contains_key("BTC"));
    assert!(!is_stale(&rates, Utc::now()));
}

/// Checks that an outage after a refresh keeps the in-memory quotes ahead of stale disk quotes.
#[test]
fn crypto_outage_prefers_last_fetch_over_disk() {
    let latest = Mutex::new(None);
    let fresh = fetch_with(
        |url| Ok(if url == FIAT_URL { FIAT_OK } else { CRYPTO_OK }.into()),
        || None,
        &latest,
    )
    .unwrap();

    let rates = fetch_with(
        |url| {
            if url == FIAT_URL {
                Ok(FIAT_OK.replace("0.86", "0.91"))
            } else {
                Err(Error::Network("429".into()))
            }
        },
        || {
            Some(Rates {
                per_usd: HashMap::from([("BTC".into(), 0.1), ("LTC".into(), 0.2)]),
                fetched_at: Some(ts(1)),
            })
        },
        &latest,
    )
    .unwrap();
    assert_eq!(rates.per_usd["BTC"], 0.00002);
    assert_eq!(rates.per_usd["EUR"], 0.91);
    assert!(!rates.per_usd.contains_key("LTC"));
    assert_eq!(rates.fetched_at, fresh.fetched_at);
}

/// Checks that concurrent writes leave one complete cache version and no temporary files.
#[test]
fn concurrent_cache_writers_leave_one_complete_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rates.json");
    let older = Rates {
        per_usd: HashMap::from([("EUR".into(), 0.8)]),
        fetched_at: Some(ts(1)),
    };
    let newer = Rates {
        per_usd: HashMap::from([("EUR".into(), 0.9)]),
        fetched_at: Some(ts(2)),
    };
    let start = std::sync::Barrier::new(2);
    let write = |rates: &Rates| {
        start.wait();
        save_cache_to(&path, rates).unwrap();
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(|| write(&older));
        write(&newer);
        other.join().unwrap();
    });
    let cached = load_cached_from(&path).unwrap();
    assert!(cached == older || cached == newer);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
