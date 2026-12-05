//! Currency and crypto rates for Numero: fetched from free public sources,
//! cached on disk so the app starts with the last known rates offline.
//!
//! Contract used by `numero-app` and `numero-cli`:
//! - [`load_cached`] is instant and never touches the network.
//! - [`fetch`] blocks on the network; call it off the UI thread, then
//!   [`save_cache`] the result.

mod cache;
mod parse;

use std::time::Duration;

use chrono::{DateTime, Utc};
use numero_engine::Rates;

use cache::{cache_path, load_cached_from, save_cache_to};
use parse::{CRYPTO_COINS, merge, parse_crypto, parse_fiat};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Network(String),
    #[error("bad response: {0}")]
    Parse(String),
    #[error("cache: {0}")]
    Io(#[from] std::io::Error),
}

/// How old cached rates may get before the app refetches them: Numi's
/// `currencyRefreshRate`, six hours.
pub const MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);

const FIAT_URL: &str = "https://open.er-api.com/v6/latest/USD";
const CRYPTO_URL: &str = "https://api.coingecko.com/api/v3/simple/price";
const TIMEOUT: Duration = Duration::from_secs(10);

/// The last rates saved to disk, if any.
pub fn load_cached() -> Option<Rates> {
    load_cached_from(&cache_path()?)
}

/// Saves `rates` to the on-disk cache.
///
/// # Errors
///
/// Returns an I/O error when the cache directory is unavailable or the write fails.
pub fn save_cache(rates: &Rates) -> Result<(), Error> {
    let path = cache_path()
        .ok_or_else(|| Error::Io(std::io::Error::other("no cache directory on this platform")))?;
    save_cache_to(&path, rates)
}

/// Whether `rates` are older than [`MAX_AGE`] at `now`. Rates with no
/// fetch time count as stale; a timestamp in the future counts as fresh.
pub fn is_stale(rates: &Rates, now: DateTime<Utc>) -> bool {
    match rates.fetched_at {
        None => true,
        Some(at) => now
            .signed_duration_since(at)
            .to_std()
            .is_ok_and(|age| age > MAX_AGE),
    }
}

/// Fetches rates synchronously, keeping cached quotes for coins absent from the refresh.
///
/// # Errors
///
/// Returns an error when the fiat request fails or its response is invalid.
pub fn fetch() -> Result<Rates, Error> {
    let agent = agent();
    fetch_with(|url| get(&agent, url), load_cached)
}

/// Fetches provider responses with `get` and fills missing crypto quotes with `cached`.
///
/// # Errors
///
/// Returns an error when the fiat request fails or its response is invalid.
fn fetch_with(
    mut get: impl FnMut(&str) -> Result<String, Error>,
    cached: impl FnOnce() -> Option<Rates>,
) -> Result<Rates, Error> {
    let fiat = parse_fiat(&get(FIAT_URL)?)?;
    let crypto_url = format!("{CRYPTO_URL}?ids={}&vs_currencies=usd", parse::crypto_ids());
    let mut crypto = get(&crypto_url)
        .map(|body| parse_crypto(&body))
        .unwrap_or_default();
    if crypto.len() < CRYPTO_COINS.len()
        && let Some(cached) = cached()
    {
        for (_, ticker) in CRYPTO_COINS {
            if let Some(&rate) = cached.per_usd.get(*ticker)
                && parse::usable(rate)
            {
                crypto.entry((*ticker).to_owned()).or_insert(rate);
            }
        }
    }
    Ok(merge(fiat, crypto, Some(Utc::now())))
}

/// Creates the HTTP agent with Numero's user agent and one deadline per request.
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("numero/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Returns the response text for `url` using `agent`.
///
/// # Errors
///
/// Returns a network error on request or body-read failure.
fn get(agent: &ureq::Agent, url: &str) -> Result<String, Error> {
    let mut response = agent
        .get(url)
        .call()
        .map_err(|e| Error::Network(e.to_string()))?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| Error::Network(e.to_string()))
}

#[cfg(test)]
mod tests;
