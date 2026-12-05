//! Currency and crypto rates for Numero: fetched from free public sources,
//! cached on disk so the app starts with the last known rates offline.
//!
//! Contract used by `numero-app` and `numero-cli`:
//! - [`load_cached`] is instant and never touches the network.
//! - [`fetch`] blocks on the network; call it off the UI thread, then
//!   [`save_cache`] the result.

mod cache;
mod parse;

use std::sync::{Mutex, PoisonError};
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

/// The latest result returned by this process, even if saving it failed.
static LATEST_FETCH: Mutex<Option<Rates>> = Mutex::new(None);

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

/// Fetches rates synchronously. A failed crypto refresh keeps the last known
/// crypto quotes and their timestamp, preferring the latest in-process result.
///
/// # Errors
/// Returns an error when the fiat request fails or its response is invalid.
pub fn fetch() -> Result<Rates, Error> {
    let agent = agent();
    fetch_with(|url| get(&agent, url), load_cached, &LATEST_FETCH)
}

/// Fetches provider responses with `get` and records the result in `latest`.
/// If crypto fails, keeps quotes and their timestamp from `latest`, or from
/// `cached` if no in-process result exists.
///
/// # Errors
/// Returns an error when the fiat request fails or its response is invalid.
fn fetch_with(
    mut get: impl FnMut(&str) -> Result<String, Error>,
    cached: impl FnOnce() -> Option<Rates>,
    latest: &Mutex<Option<Rates>>,
) -> Result<Rates, Error> {
    let fiat = parse_fiat(&get(FIAT_URL)?)?;
    let crypto_url = format!("{CRYPTO_URL}?ids={}&vs_currencies=usd", parse::crypto_ids());
    let crypto = get(&crypto_url).and_then(|body| parse_crypto(&body));
    let needs_disk = crypto.is_err()
        && latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none();
    let disk = if needs_disk { cached() } else { None };

    let mut latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
    let rates = match crypto {
        Ok(quotes) => merge(fiat, quotes, Some(Utc::now())),
        Err(_) => {
            let previous = latest.as_ref().or(disk.as_ref());
            let quotes = CRYPTO_COINS
                .iter()
                .filter_map(|(_, ticker)| {
                    let &rate = previous?.per_usd.get(*ticker)?;
                    parse::usable(rate).then(|| ((*ticker).to_owned(), rate))
                })
                .collect();
            merge(fiat, quotes, previous.and_then(|rates| rates.fetched_at))
        }
    };
    *latest = Some(rates.clone());
    Ok(rates)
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
