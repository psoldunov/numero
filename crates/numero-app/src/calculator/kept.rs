//! What outlives a calculator's window, built once per app run: the library,
//! the engine with the extensions loaded into it, the currency rates, and
//! whether the welcome sample has had its turn.
//! Linux closes the window to hide it and builds a new calculator to show
//! it again, which takes these over. Calculators watch [`Kept`] and rebuild
//! their engine when it changes.

use std::mem;
use std::path::Path;

use gpui::{App, Global, Task};
use numero_engine::{Config, Engine, Rates, locale_for_language};

use crate::library::{Library, LibraryPaths, SAMPLE};
use crate::rates;

/// The app run's own state.
#[derive(Default)]
pub(super) struct Kept {
    /// The library the last calculator left behind.
    library: Option<Library>,
    /// Whether the app has launched before, or a calculator was built in
    /// this run: the welcome sample is for neither.
    welcomed: bool,
    /// The engine the extensions ran into; `None` until they have.
    extensions: Option<Extensions>,
    /// The newest rates there are.
    rates: Option<Rates>,
    /// The vocabulary of the system's language, besides English.
    locale: Option<&'static str>,
    /// The extensions loading, once started.
    loading: Option<Task<()>>,
    /// The rates being kept fresh for as long as the app runs.
    _refreshing: Option<Task<()>>,
}

impl Global for Kept {}

/// An engine with the extensions' additions, and what loading them said.
struct Extensions {
    engine: Engine,
    log: Vec<String>,
}

/// Notes that the app has launched before, so no calculator shows the
/// welcome sample. Call it at start, before the first calculator.
pub(crate) fn keep_launched_before(cx: &mut App) {
    cx.default_global::<Kept>().welcomed = true;
}

/// Returns what a calculator built now shows when nothing is kept: the
/// welcome sample to the first one of the app's first launch, as Numi does
/// (`docs/numi-spec-ui.md` §5.3), and an empty text to every other.
pub(super) fn welcome(cx: &mut App) -> &'static str {
    if mem::replace(&mut cx.default_global::<Kept>().welcomed, true) {
        ""
    } else {
        SAMPLE
    }
}

/// The library in the folder `chosen`, or the default one under `paths`:
/// the one the last calculator left behind when it is that folder's, read
/// again for what changed meanwhile, else one opened now.
pub(super) fn library(paths: &LibraryPaths, chosen: Option<&Path>, cx: &mut App) -> Library {
    match cx.default_global::<Kept>().library.take() {
        Some(mut library) if library.folder() == paths.folder(chosen) => {
            library.rescan();
            library
        }
        _ => paths.open(chosen),
    }
}

/// Keeps `library` for the next calculator.
pub(super) fn keep_library(library: Library, cx: &mut App) {
    cx.default_global::<Kept>().library = Some(library);
}

/// Runs the extensions in `dir` into an engine on the background executor,
/// the first time it is called in an app run (`docs/numi-spec.md` §12.8).
/// Later calls, and a `dir` of `None`, do nothing.
pub(super) fn load_extensions(dir: Option<&Path>, cx: &mut App) {
    let kept = cx.default_global::<Kept>();
    let Some(dir) = dir.filter(|_| kept.loading.is_none()) else {
        return;
    };
    let dir = dir.to_owned();
    let locale = kept.locale;
    let load = cx.background_executor().spawn(async move {
        let mut engine = new_engine(Config::default(), locale);
        let log = numero_extensions::load(&dir, &mut engine).lines;
        Extensions { engine, log }
    });
    let loading = cx.spawn(async move |cx| {
        let loaded = load.await;
        for line in &loaded.log {
            tracing::info!(target: "numero::extensions", "{line}");
        }
        cx.update(|cx| cx.default_global::<Kept>().extensions = Some(loaded));
    });
    cx.default_global::<Kept>().loading = Some(loading);
}

/// An engine set to `config` with the newest rates, holding the extensions'
/// additions once they have loaded, and what loading them said.
pub(super) fn engine(config: Config, cx: &App) -> (Engine, Vec<String>) {
    let kept = cx.try_global::<Kept>();
    let (mut engine, log) = match kept.and_then(|kept| kept.extensions.as_ref()) {
        Some(loaded) => (loaded.engine.clone(), loaded.log.clone()),
        None => (
            new_engine(config.clone(), kept.and_then(|kept| kept.locale)),
            Vec::new(),
        ),
    };
    engine.set_config(config);
    if let Some(rates) = kept.and_then(|kept| kept.rates.clone()) {
        engine.set_rates(rates);
    }
    (engine, log)
}

/// Has every engine built from now on take the phrases of the language
/// `tag` names, such as `de-DE` or `pt_BR.UTF-8`, as well as English ones.
/// English alone for `None` or a language without a vocabulary. Call it at
/// start, before the first calculator.
pub(crate) fn keep_language(tag: Option<&str>, cx: &mut App) {
    cx.default_global::<Kept>().locale = tag.and_then(locale_for_language);
}

/// Returns an engine set to `config` that speaks `locale` besides English.
/// A vocabulary that can't be set is logged, and English alone stands.
fn new_engine(config: Config, locale: Option<&str>) -> Engine {
    let mut engine = Engine::new(config);
    if let Some(locale) = locale
        && let Err(error) = engine.set_locale(locale)
    {
        tracing::warn!(%error, locale, "couldn't use the language's vocabulary");
    }
    engine
}

/// Uses the cached rates at once, and fetches fresh ones in the background
/// whenever they are missing or stale, for as long as the app runs. Call it
/// once, at start.
pub(crate) fn keep_rates_fresh(cx: &mut App) {
    let cached = rates::cached();
    let refreshing = rates::keep_fresh(cached.clone(), rates::fetch_in_background, set_rates, cx);
    let kept = cx.default_global::<Kept>();
    kept.rates = cached;
    kept._refreshing = Some(refreshing);
}

/// Hands `rates` to every calculator, now and later.
fn set_rates(rates: Rates, cx: &mut App) {
    cx.default_global::<Kept>().rates = Some(rates);
}
