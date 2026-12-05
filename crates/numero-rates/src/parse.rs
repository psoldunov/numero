//! Pure parsing and merging of the two rate sources. No I/O.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use numero_engine::Rates;
use serde::Deserialize;

use crate::Error;

/// CoinGecko id → ticker, the top coins by market cap.
pub(super) const CRYPTO_COINS: &[(&str, &str)] = &[
    ("bitcoin", "BTC"),
    ("ethereum", "ETH"),
    ("tether", "USDT"),
    ("binancecoin", "BNB"),
    ("solana", "SOL"),
    ("ripple", "XRP"),
    ("usd-coin", "USDC"),
    ("cardano", "ADA"),
    ("dogecoin", "DOGE"),
    ("tron", "TRX"),
    ("the-open-network", "TON"),
    ("avalanche-2", "AVAX"),
    ("shiba-inu", "SHIB"),
    ("polkadot", "DOT"),
    ("chainlink", "LINK"),
    ("bitcoin-cash", "BCH"),
    ("litecoin", "LTC"),
    ("near", "NEAR"),
    ("uniswap", "UNI"),
    ("stellar", "XLM"),
    ("monero", "XMR"),
    ("ethereum-classic", "ETC"),
];

#[derive(Deserialize)]
struct FiatResponse {
    result: Option<String>,
    base_code: Option<String>,
    rates: Option<HashMap<String, f64>>,
}

/// Returns whether `rate` is finite and positive.
pub(super) fn usable(rate: f64) -> bool {
    rate.is_finite() && rate > 0.0
}

/// Parses USD-based fiat quotes from the provider response `body`.
///
/// # Errors
///
/// Rejects failed or malformed responses, non-USD bases and tables without a usable non-USD rate.
pub(super) fn parse_fiat(body: &str) -> Result<HashMap<String, f64>, Error> {
    let response: FiatResponse =
        serde_json::from_str(body).map_err(|e| Error::Parse(e.to_string()))?;
    if response.result.as_deref() != Some("success") {
        return Err(Error::Parse(format!(
            "result was {:?}, expected \"success\"",
            response.result
        )));
    }
    if response.base_code.as_deref() != Some("USD") {
        return Err(Error::Parse("expected a USD base".into()));
    }
    let rates = response
        .rates
        .ok_or_else(|| Error::Parse("missing rates".into()))?;
    let per_usd: HashMap<String, f64> = rates
        .into_iter()
        .filter(|(_, rate)| usable(*rate))
        .map(|(code, rate)| (code.to_uppercase(), rate))
        .collect();
    if !per_usd.keys().any(|code| code != "USD") {
        return Err(Error::Parse("no usable non-USD rates".into()));
    }
    Ok(per_usd)
}

/// Parses CoinGecko's `body` into ticker → units per USD, skipping unusable quotes.
///
/// # Errors
/// Returns a parse error for invalid JSON, a provider error response or a
/// response with requested coins and no usable quotes.
pub(super) fn parse_crypto(body: &str) -> Result<HashMap<String, f64>, Error> {
    let quotes: HashMap<String, serde_json::Value> =
        serde_json::from_str(body).map_err(|error| Error::Parse(error.to_string()))?;
    if quotes.contains_key("status") || quotes.contains_key("error") {
        return Err(Error::Parse("CoinGecko returned an error response".into()));
    }
    let per_usd: HashMap<String, f64> = CRYPTO_COINS
        .iter()
        .filter_map(|(id, ticker)| {
            let price = quotes.get(*id)?.get("usd")?.as_f64()?;
            let rate = price.recip();
            usable(rate).then(|| ((*ticker).to_owned(), rate))
        })
        .collect();
    if per_usd.is_empty() && CRYPTO_COINS.iter().any(|(id, _)| quotes.contains_key(*id)) {
        return Err(Error::Parse("CoinGecko returned no usable quotes".into()));
    }
    Ok(per_usd)
}

/// Combines `fiat` and `crypto` with the supplied fetch time. Crypto takes
/// precedence and USD is always 1.
pub(super) fn merge(
    fiat: HashMap<String, f64>,
    crypto: HashMap<String, f64>,
    fetched_at: Option<DateTime<Utc>>,
) -> Rates {
    let mut per_usd = fiat;
    per_usd.extend(crypto);
    per_usd.insert("USD".to_owned(), 1.0);
    Rates {
        per_usd,
        fetched_at,
    }
}

/// The CoinGecko ids joined for the `ids=` query parameter.
pub(super) fn crypto_ids() -> String {
    CRYPTO_COINS
        .iter()
        .map(|(id, _)| *id)
        .collect::<Vec<_>>()
        .join(",")
}
