//! Currency rates for the engine: the cached ones at once, fresh ones from
//! the network in the background whenever those are missing or old.
//!
//! The network is never touched on the UI thread. A failed fetch only logs:
//! the document keeps evaluating with whatever rates it had.

use std::time::Duration;

use chrono::Utc;
use gpui::{App, Task};
use numero_engine::Rates;

/// How often the rates' age is looked at: soon enough to try again after a
/// failed fetch, and to notice rates that went stale while the machine
/// slept, when timers stand still.
const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);

/// How long after a fetch that left the rates stale the next one waits: a
/// source that never answers keeps its old time, and asking every
/// [`CHECK_EVERY`] would only get the other source to refuse.
const RETRY_STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// The rates saved last time, if any. Instant.
pub(crate) fn cached() -> Option<Rates> {
    let rates = numero_rates::load_cached();
    match &rates {
        Some(rates) => tracing::info!(
            currencies = rates.per_usd.len(),
            fetched_at = ?rates.fetched_at,
            "loaded cached rates"
        ),
        None => tracing::info!("no cached rates"),
    }
    rates
}

/// For as long as the returned task is kept, calls `fetch` whenever the
/// newest rates, `current` to begin with, are missing or older than
/// [`numero_rates::MAX_AGE`], and hands what it brings to `publish`. A failed
/// fetch publishes nothing, so the last good rates stay, and is tried again
/// after [`CHECK_EVERY`]; one that brings rates still stale is published and
/// tried again after [`RETRY_STALE_AFTER`].
pub(crate) fn keep_fresh(
    current: Option<Rates>,
    fetch: impl Fn(&App) -> Task<Option<Rates>> + 'static,
    publish: impl Fn(Rates, &mut App) + 'static,
    cx: &App,
) -> Task<()> {
    cx.spawn(async move |cx| {
        let mut current = current;
        loop {
            let mut wait = CHECK_EVERY;
            if current
                .as_ref()
                .is_none_or(|rates| numero_rates::is_stale(rates, Utc::now()))
            {
                let fetching = cx.update(|cx| fetch(cx));
                if let Some(rates) = fetching.await {
                    if numero_rates::is_stale(&rates, Utc::now()) {
                        wait = RETRY_STALE_AFTER;
                    }
                    current = Some(rates.clone());
                    cx.update(|cx| publish(rates, cx));
                }
            }
            cx.background_executor().timer(wait).await;
        }
    })
}

/// Fetches fresh rates on the background executor of `cx` and saves them to
/// the cache. Resolves to `None` when the fetch fails.
pub(crate) fn fetch_in_background(cx: &App) -> Task<Option<Rates>> {
    cx.background_executor().spawn(async move {
        let rates = match numero_rates::fetch() {
            Ok(rates) => rates,
            Err(error) => {
                tracing::warn!(%error, "couldn't fetch currency rates");
                return None;
            }
        };
        if let Err(error) = numero_rates::save_cache(&rates) {
            tracing::warn!(%error, "couldn't cache currency rates");
        }
        tracing::info!(currencies = rates.per_usd.len(), "fetched currency rates");
        Some(rates)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};
    use std::rc::Rc;

    use chrono::{DateTime, TimeDelta};
    use gpui::TestAppContext;

    use super::*;

    /// Rates fetched at `at`.
    fn fetched(at: DateTime<Utc>) -> Rates {
        Rates {
            per_usd: HashMap::from([("EUR".to_owned(), 0.9)]),
            fetched_at: Some(at),
        }
    }

    /// Runs [`keep_fresh`] from no rates against a fetch that answers with
    /// `answers` in turn, then fails. Returns how often it fetched and what
    /// it published, after the start and after each of `checks` more looks.
    fn fetches_and_publications(
        answers: Vec<Option<Rates>>,
        checks: usize,
        cx: &mut TestAppContext,
    ) -> Vec<(usize, usize)> {
        let answers = RefCell::new(VecDeque::from(answers));
        let fetches = Rc::new(Cell::new(0));
        let published = Rc::new(Cell::new(0));
        let (counted, collected) = (fetches.clone(), published.clone());
        let _task = cx.update(|cx| {
            keep_fresh(
                None,
                move |_| {
                    counted.set(counted.get() + 1);
                    Task::ready(answers.borrow_mut().pop_front().flatten())
                },
                move |_, _| collected.set(collected.get() + 1),
                cx,
            )
        });
        (0..=checks)
            .map(|check| {
                if check > 0 {
                    cx.executor().advance_clock(CHECK_EVERY);
                }
                cx.run_until_parked();
                (fetches.get(), published.get())
            })
            .collect()
    }

    #[gpui::test]
    fn a_failed_fetch_is_tried_again(cx: &mut TestAppContext) {
        let seen = fetches_and_publications(vec![None, Some(fetched(Utc::now()))], 2, cx);
        assert_eq!(seen, [(1, 0), (2, 1), (2, 1)]);
    }

    #[gpui::test]
    fn a_fetch_that_leaves_rates_stale_waits_an_hour(cx: &mut TestAppContext) {
        let max_age = TimeDelta::from_std(numero_rates::MAX_AGE).unwrap();
        let stale = fetched(Utc::now() - max_age - TimeDelta::minutes(1));
        let checks = usize::try_from(RETRY_STALE_AFTER.as_secs() / CHECK_EVERY.as_secs()).unwrap();
        let seen =
            fetches_and_publications(vec![Some(stale), Some(fetched(Utc::now()))], checks + 1, cx);
        assert!(seen[..checks].iter().all(|&seen| seen == (1, 1)));
        assert_eq!(seen[checks..], [(2, 2), (2, 2)]);
    }
}
