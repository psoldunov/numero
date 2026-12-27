//! The app's place in the desktop: the menu-bar (tray) item, the global
//! shortcut, opening at login, staying on top, the window's saved frame, the
//! single running instance, and what the app is asked to open (files and
//! `numero://` links).
//!
//! Contract with the rest of the app: the preferences call
//! [`settings_changed`] after they save, and read and write the login item
//! through [`launch_at_login`] and [`set_launch_at_login`], which ask the
//! system rather than the settings file (the system's list keeps the
//! choice, as Numi's helper does).
//!
//! A launch the login started, in menu-bar mode, starts in the tray: the
//! window opens when the tray item, the shortcut or a second launch asks for
//! it, or at once if the tray item can't be shown.
//!
//! Threads (the tray's, the hotkey's, the single instance's) and the
//! platform's callbacks reach the UI as [`Event`]s over one channel, which a
//! task on the main thread drains.
//!
//! - `windows`: showing, hiding and opening the calculator's window.
//! - `saved_frame`: the window's size and place on disk.
//! - `window_level`: always on top, and macOS's Spaces.
//! - `tray`, `hotkey`, `login`: menu-bar mode, the global shortcut and the
//!   login item, per platform.
//! - `instance` and `opening`: the single instance and what it is asked to
//!   open.

mod hotkey;
mod instance;
mod login;
mod opening;
mod saved_frame;
mod tray;
mod window_level;
mod windows;

use std::ffi::OsString;
use std::path::PathBuf;

use async_channel::{Receiver, Sender};
use gpui::{App, Application, Global, Subscription, Task, WindowId};

pub(crate) use self::hotkey::Hotkey;
use self::opening::Link;
pub(crate) use self::opening::Opening;
pub(crate) use self::saved_frame::MIN_SIZE as MIN_WINDOW_SIZE;
use self::saved_frame::{FrameFile, SavedFrame};
use self::tray::{TrayEvent, TrayItem};
use crate::calculator::{FILE_LIMIT, main_window, read_text_file};
use crate::library::CalculationId;
use crate::menus;
use crate::settings::Settings;

/// What the app's threads and the platform ask of the UI.
#[derive(Debug)]
pub(crate) enum Event {
    /// Show the window, or hide it if it is in front: the tray's click and
    /// the global shortcut.
    Toggle,
    /// Open these, and show the window: a second launch, the OS.
    Open(Vec<Opening>),
    Tray(TrayEvent),
}

/// What a launch found before the app starts.
#[derive(Debug)]
pub(crate) struct Launch {
    openings: Vec<Opening>,
    /// The autostart entry started it, at login.
    autostarted: bool,
    instance: Option<instance::Instance>,
    events: Sender<Event>,
    received: Receiver<Event>,
}

/// Reads what the command line asks to open and hands it to the Numero
/// already running, if one is. `None` means one is, and this launch should
/// end.
pub(crate) fn launch() -> Option<Launch> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let openings = opening::from_args(args.iter().cloned(), &cwd);
    match instance::claim(&openings) {
        instance::Claim::Forwarded => {
            tracing::info!("Numero is running already; leaving it to it");
            None
        }
        instance::Claim::First(instance) => {
            login::upgrade();
            let (events, received) = async_channel::unbounded();
            Some(Launch {
                openings,
                autostarted: login::autostarted(&args),
                instance,
                events,
                received,
            })
        }
    }
}

impl Launch {
    /// Hooks up what the platform hands the app before it runs: files and
    /// links opened from Finder or the browser, and a click on the Dock
    /// icon, which shows the window (macOS).
    pub(crate) fn listen(&self, application: &Application) {
        let events = self.events.clone();
        application.on_open_urls(move |urls| {
            let openings: Vec<Opening> = urls
                .iter()
                .filter_map(|url| opening::from_platform(url))
                .collect();
            if !openings.is_empty() {
                let _gone = events.try_send(Event::Open(openings));
            }
        });
        application.on_reopen(windows::show);
    }
}

/// The settings this module applied last.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Applied {
    menu_bar_mode: bool,
    always_on_top: bool,
    hotkey: Option<String>,
}

/// The module's state, for as long as the app runs.
struct Desktop {
    events: Sender<Event>,
    applied: Option<Applied>,
    tray: Option<tray::Tray>,
    /// Whether the desktop shows the tray item now.
    tray_shown: bool,
    /// The app started in the tray and the item isn't up yet: if it can't
    /// be shown, the window opens instead.
    waiting_for_tray: bool,
    hotkey: Option<hotkey::Binding>,
    /// The calculator's window, while it is open.
    main_window: Option<WindowId>,
    /// The window is being closed to hide it, not by the user.
    hiding: bool,
    frame_file: Option<FrameFile>,
    /// The frame seen last, not yet saved.
    unsaved_frame: Option<SavedFrame>,
    frame_save: Option<Task<()>>,
    /// The single instance's socket, removed on quitting.
    socket: Option<PathBuf>,
    _subscriptions: Vec<Subscription>,
}

impl Global for Desktop {}

/// Starts it all: listens for second launches, applies `settings`, opens
/// the window, unless the launch starts in the tray, and what the launch
/// asked to open. Call it while the app finishes launching.
///
/// # Remarks
///
/// Whether the login started the app is asked first, while macOS's launch
/// event is still the current one. Every window the app opens, the
/// preferences' too, is kept on top when that setting is on, as Numi does.
pub(crate) fn start(launch: Launch, settings: &Settings, cx: &mut App) {
    let Launch {
        openings,
        autostarted,
        instance,
        events,
        received,
    } = launch;
    let at_login = autostarted || login::launched_as_login_item();
    let socket = instance.map(|instance| instance.serve(events.clone()));
    let subscriptions = vec![
        cx.on_window_closed(windows::closed),
        cx.observe_new(|_: &mut gpui::base::Root, window, cx| {
            if let Some(window) = window
                && cx
                    .global::<Desktop>()
                    .applied
                    .as_ref()
                    .is_some_and(|applied| applied.always_on_top)
            {
                windows::keep_on_top_once_shown(window);
            }
        }),
        cx.on_app_quit(|cx| {
            flush_frame(cx);
            if let Some(socket) = &cx.global::<Desktop>().socket {
                instance::release(socket);
            }
            async {}
        }),
    ];
    cx.set_global(Desktop {
        events,
        applied: None,
        tray: None,
        tray_shown: false,
        waiting_for_tray: false,
        hotkey: None,
        main_window: None,
        hiding: false,
        frame_file: FrameFile::from_env(),
        unsaved_frame: None,
        frame_save: None,
        socket,
        _subscriptions: subscriptions,
    });
    cx.spawn(async move |cx| {
        while let Ok(event) = received.recv().await {
            cx.update(|cx| handle(event, cx));
        }
    })
    .detach();
    apply(settings, cx);
    if starts_in_tray(at_login, settings.menu_bar_mode, &openings) {
        tracing::info!("opened at login in menu-bar mode; starting in the tray");
        cx.global_mut::<Desktop>().waiting_for_tray = true;
    } else {
        windows::show(cx);
    }
    if !openings.is_empty() {
        open(openings, cx);
    }
}

/// Whether a launch leaves the window closed and waits in the tray: one
/// the login started, in menu-bar mode, with nothing to open.
const fn starts_in_tray(at_login: bool, menu_bar_mode: bool, openings: &[Opening]) -> bool {
    at_login && menu_bar_mode && openings.is_empty()
}

/// Acts on `event` from the desktop: toggles the window, opens what was
/// asked for, runs a tray command, or tracks whether the tray item shows. A
/// launch waiting for a tray that isn't available opens the window.
fn handle(event: Event, cx: &mut App) {
    match event {
        Event::Toggle | Event::Tray(TrayEvent::Toggle) => windows::toggle(cx),
        Event::Open(openings) => open(openings, cx),
        Event::Tray(TrayEvent::Shown) => {
            let desktop = cx.global_mut::<Desktop>();
            desktop.tray_shown = true;
            desktop.waiting_for_tray = false;
        }
        Event::Tray(TrayEvent::Unavailable(reason)) => {
            tracing::info!(%reason, "the tray item isn't shown");
            let desktop = cx.global_mut::<Desktop>();
            desktop.tray_shown = false;
            if std::mem::take(&mut desktop.waiting_for_tray) && desktop.main_window.is_none() {
                tracing::info!("no tray to start in; opening the window");
                windows::show(cx);
            }
        }
        Event::Tray(TrayEvent::Chose(item)) => choose(item, cx),
    }
}

/// Applies the parts of `new`, the settings after a change, that this module
/// owns: menu-bar mode, always on top and the global shortcut.
pub(crate) fn settings_changed(new: &Settings, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        apply(new, cx);
    }
}

/// Applies what changed since the settings applied last, or everything the
/// first time.
fn apply(settings: &Settings, cx: &mut App) {
    let wanted = Applied {
        menu_bar_mode: settings.menu_bar_mode,
        always_on_top: settings.always_on_top,
        hotkey: settings.hotkey.clone(),
    };
    let before = cx.global::<Desktop>().applied.clone();
    if before.as_ref().map(|applied| applied.menu_bar_mode) != Some(wanted.menu_bar_mode) {
        set_menu_bar_mode(wanted.menu_bar_mode, cx);
    }
    if before.as_ref().map(|applied| applied.always_on_top) != Some(wanted.always_on_top) {
        windows::set_always_on_top(wanted.always_on_top, cx);
    }
    if before.as_ref().map(|applied| &applied.hotkey) != Some(&wanted.hotkey) {
        set_hotkey(wanted.hotkey.as_deref(), cx);
    }
    cx.global_mut::<Desktop>().applied = Some(wanted);
}

/// Puts the tray item up or takes it down, and on macOS hides the Dock icon
/// while it is up, as Numi switches to the accessory activation policy.
fn set_menu_bar_mode(on: bool, cx: &mut App) {
    let desktop = cx.global_mut::<Desktop>();
    desktop.tray = None;
    desktop.tray_shown = false;
    if on {
        let events = desktop.events.clone();
        let tray = tray::Tray::start(events, cx);
        cx.global_mut::<Desktop>().tray = Some(tray);
    }
    #[cfg(target_os = "macos")]
    {
        use gpui::ActivationPolicy;
        if on {
            cx.set_activation_policy(ActivationPolicy::Accessory);
        } else {
            cx.set_activation_policy(ActivationPolicy::Regular);
            if cx.global::<Desktop>().main_window.is_some() {
                cx.activate(true);
            }
        }
    }
    tracing::info!(on, "menu-bar mode");
}

/// Binds the global shortcut `keystroke`, or unbinds it with `None`. Keys
/// that can't be bound leave the shortcut bound before in place, and say so
/// in the log.
fn set_hotkey(keystroke: Option<&str>, cx: &mut App) {
    let Some(keystroke) = keystroke else {
        cx.global_mut::<Desktop>().hotkey = None;
        tracing::info!("no global shortcut");
        return;
    };
    drop(register_hotkey(keystroke, cx));
}

/// Asks the desktop for the global shortcut `keystroke`, keeping the one
/// bound before until it has the new one. Returns whether it took the keys,
/// or why not.
fn register_hotkey(keystroke: &str, cx: &mut App) -> Task<Result<(), String>> {
    let parsed = match Hotkey::parse(keystroke) {
        Ok(parsed) => parsed,
        Err(reason) => {
            tracing::warn!(%reason, keystroke, "can't bind the global shortcut");
            return Task::ready(Err(reason));
        }
    };
    let desktop = cx.global_mut::<Desktop>();
    let previous = desktop.hotkey.take();
    let events = desktop.events.clone();
    let (binding, outcome) = hotkey::Binding::bind(parsed, previous, events, cx);
    cx.global_mut::<Desktop>().hotkey = binding;
    outcome
}

/// Binds `keystroke`, a shortcut not yet in the settings. Returns the
/// desktop's answer; once it is `Ok`, saving `keystroke` in the settings
/// binds nothing anew. Without a desktop to ask, as in tests, the answer is
/// `Ok`.
pub(crate) fn bind_hotkey(keystroke: String, cx: &mut App) -> Task<Result<(), String>> {
    if !cx.has_global::<Desktop>() {
        return Task::ready(Ok(()));
    }
    let outcome = register_hotkey(&keystroke, cx);
    cx.spawn(async move |cx| {
        outcome.await?;
        cx.update(|cx| {
            if let Some(applied) = &mut cx.global_mut::<Desktop>().applied {
                applied.hotkey = Some(keystroke);
            }
        });
        Ok(())
    })
}

/// Gives the global shortcut back to the desktop, one it hasn't answered for
/// yet included. `cx` is the app.
pub(crate) fn unbind_hotkey(cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    set_hotkey(None, cx);
    if let Some(applied) = &mut cx.global_mut::<Desktop>().applied {
        applied.hotkey = None;
    }
}

/// Lets the global shortcut go while a recording listens (`suspended`), so
/// its own keys reach the recorder, and registers the one applied last again
/// afterwards. `cx` is the app.
///
/// # Remarks
///
/// macOS only: elsewhere asking the desktop again may prompt the user.
pub(crate) fn suspend_hotkey(suspended: bool, cx: &mut App) {
    if !cfg!(target_os = "macos") || !cx.has_global::<Desktop>() {
        return;
    }
    if suspended {
        cx.global_mut::<Desktop>().hotkey = None;
        return;
    }
    let applied = cx.global::<Desktop>().applied.as_ref();
    if let Some(keys) = applied.and_then(|applied| applied.hotkey.clone()) {
        set_hotkey(Some(&keys), cx);
    }
}

/// Opens the calculator's window or brings it forward, where there is a
/// desktop to do it.
pub(crate) fn show_window(cx: &mut App) {
    if cx.has_global::<Desktop>() {
        windows::show(cx);
    }
}

/// Runs the command `item` stands for: the same actions the menus run.
/// Every item but Quit shows the calculator's window first: import, export,
/// copy and docs act on the calculator, and Preferences needs one to exist.
fn choose(item: TrayItem, cx: &mut App) {
    match item {
        TrayItem::Quit => cx.dispatch_action(&crate::app::Quit),
        TrayItem::Preferences => on_calculator(&menus::OpenPreferences, cx),
        TrayItem::Import => on_calculator(&menus::ImportFile, cx),
        TrayItem::Export => on_calculator(&menus::ExportFile, cx),
        TrayItem::CopyToClipboard => on_calculator(&menus::CopyToClipboard, cx),
        TrayItem::Docs => on_calculator(&menus::OpenDocs, cx),
    }
}

/// Shows the window, then dispatches `action` to it.
fn on_calculator(action: &dyn gpui::Action, cx: &mut App) {
    windows::show(cx);
    cx.dispatch_action(action);
}

/// Opens what a launch, a second launch or the OS asked for, and shows the
/// window.
fn open(openings: Vec<Opening>, cx: &mut App) {
    windows::show(cx);
    for opening in openings {
        match opening {
            Opening::File(path) => match read_text_file(&path, FILE_LIMIT) {
                Ok(text) => {
                    tracing::info!(path = %path.display(), "opening a file as a new calculation");
                    open_new_with(text, cx);
                }
                Err(error) => {
                    tracing::warn!(%error, "couldn't open the file");
                    notify(error, cx);
                }
            },
            Opening::Link(Link::New { text }) => open_new_with(text, cx),
            Opening::Link(Link::Open { name }) => open_named(name, cx),
            Opening::Link(Link::Show) => {}
        }
    }
}

/// Opens a new calculation holding `text` in the main window.
fn open_new_with(text: String, cx: &mut App) {
    main_window::with_calculator(cx, move |calculator, window, cx| {
        calculator.open_new_with(&text, window, cx);
    });
}

/// Says `message` in the footer of the main window.
fn notify(message: String, cx: &mut App) {
    main_window::with_calculator(cx, move |calculator, _, cx| {
        calculator.show_notice(message, cx);
    });
}

/// Opens the calculation [`named`] `name`, or says there is none.
fn open_named(name: String, cx: &mut App) {
    main_window::with_calculator(cx, move |calculator, window, cx| {
        let ids = calculator.calculation_ids().iter();
        match named(ids, &name).cloned() {
            Some(id) => calculator.open_calculation(&id, window, cx),
            None => {
                tracing::warn!(name, "numero://open: no calculation of that name");
                calculator.show_notice(format!("No calculation named “{name}”"), cx);
            }
        }
    });
}

/// The one of `ids` that `name` means: the file called exactly that, else
/// the one called that without its `.txt`, else either of the two ignoring
/// ASCII case. Among equals, the first in `ids`.
fn named<'a>(
    ids: impl Iterator<Item = &'a CalculationId> + Clone,
    name: &str,
) -> Option<&'a CalculationId> {
    ids.clone()
        .find(|id| id.as_str() == name)
        .or_else(|| ids.clone().find(|id| id.stem() == name))
        .or_else(|| {
            ids.clone()
                .find(|id| id.as_str().eq_ignore_ascii_case(name))
        })
        .or_else(|| ids.clone().find(|id| id.stem().eq_ignore_ascii_case(name)))
}

/// Notes the frame of `window` after it moved or changed size, and saves it
/// a moment later.
pub(crate) fn frame_changed(window: &gpui::Window, cx: &mut App) {
    let frame = windows::frame_of(window, cx);
    let desktop = cx.global_mut::<Desktop>();
    if desktop.unsaved_frame == Some(frame) {
        return;
    }
    desktop.unsaved_frame = Some(frame);
    let save = cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(windows::SAVE_FRAME_AFTER)
            .await;
        cx.update(|cx| save_frame(cx.global_mut::<Desktop>()));
    });
    cx.global_mut::<Desktop>().frame_save = Some(save);
}

/// Writes the frame not yet saved, which stays pending until it is written.
///
/// # Remarks
///
/// The file is a few lines, written here on the main thread, so that
/// quitting can't fall between taking a frame and writing it.
fn save_frame(desktop: &mut Desktop) {
    let (Some(frame), Some(file)) = (desktop.unsaved_frame, &desktop.frame_file) else {
        return;
    };
    match file.save(&frame) {
        Ok(()) => desktop.unsaved_frame = None,
        Err(error) => tracing::warn!(%error, "couldn't save the window's frame"),
    }
}

/// Saves the frame not yet saved, at once, and drops the save scheduled for
/// it: on quitting.
fn flush_frame(cx: &mut App) {
    let desktop = cx.global_mut::<Desktop>();
    desktop.frame_save = None;
    save_frame(desktop);
}

/// Whether Numero opens when the user logs in.
pub(crate) fn launch_at_login() -> bool {
    login::is_on()
}

/// Add Numero to, or remove it from, the programs that open at login.
pub(crate) fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    login::set(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop with nothing up, keeping the window's frame in `frame_file`.
    fn desktop(frame_file: FrameFile) -> Desktop {
        Desktop {
            events: async_channel::unbounded().0,
            applied: None,
            tray: None,
            tray_shown: false,
            waiting_for_tray: false,
            hotkey: None,
            main_window: None,
            hiding: false,
            frame_file: Some(frame_file),
            unsaved_frame: None,
            frame_save: None,
            socket: None,
            _subscriptions: Vec::new(),
        }
    }

    #[test]
    fn a_frame_stays_pending_until_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let in_the_way = dir.path().join("config");
        std::fs::write(&in_the_way, "").unwrap();
        let frame = SavedFrame {
            width: 500.,
            height: 420.,
            x: None,
            y: None,
            display: None,
            maximized: false,
        };
        let mut desktop = desktop(FrameFile::in_dir(&in_the_way));
        desktop.unsaved_frame = Some(frame);

        save_frame(&mut desktop);
        assert_eq!(desktop.unsaved_frame, Some(frame));

        std::fs::remove_file(&in_the_way).unwrap();
        save_frame(&mut desktop);
        assert_eq!(desktop.unsaved_frame, None);
        assert_eq!(FrameFile::in_dir(&in_the_way).load(), Some(frame));
    }

    #[gpui::test]
    fn an_open_the_system_asks_for_that_fails_says_so(cx: &mut gpui::TestAppContext) {
        use crate::calculator::{Calculator, Sources};

        cx.update(gpui_component::init);
        let (view, cx) =
            cx.add_window_view(|window, cx| Calculator::new(Sources::default(), window, cx));
        cx.run_until_parked();
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("picture.numi");
        std::fs::write(&picture, [0xff, 0x00]).unwrap();
        let said = |opening| {
            cx.cx.update(|cx| open(vec![opening], cx));
            cx.run_until_parked();
            view.read_with(cx, |calculator, _| calculator.notice.clone())
        };

        assert_eq!(
            said(Opening::File(picture)),
            Some("picture.numi isn't a text file".into())
        );
        assert_eq!(
            said(Opening::Link(Link::Open {
                name: "Taxes".to_owned()
            })),
            Some("No calculation named “Taxes”".into())
        );
    }

    #[gpui::test]
    fn an_import_read_after_the_window_closed_opens_it_again(cx: &mut gpui::TestAppContext) {
        use crate::calculator::{Calculator, Sources, main_window};

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("budget.numi");
        std::fs::write(&file, "1200 + 300").unwrap();
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_global(desktop(FrameFile::in_dir(dir.path()))));
        let (view, window) =
            cx.add_window_view(|window, cx| Calculator::new(Sources::default(), window, cx));
        window.update(|window, cx| {
            view.update(cx, |calculator, cx| calculator.import_file(cx));
            window.remove_window();
        });
        drop(view);
        window.run_until_parked();

        window.simulate_path_prompt_response(|_| Some(vec![file]));
        window.run_until_parked();

        let text = window.cx.update(|cx| {
            main_window::calculator(cx).map(|calculator| calculator.read(cx).text(cx))
        });
        assert_eq!(text.as_deref(), Some("1200 + 300"));
    }

    #[test]
    fn a_whole_file_name_wins_over_a_stem_and_case_comes_last() {
        let ids: Vec<CalculationId> = ["Trip.txt.txt", "trip.txt", "Trip.txt", "Rent.txt"]
            .into_iter()
            .map(|name| CalculationId::try_from(name.to_owned()).unwrap())
            .collect();
        let found = |name| named(ids.iter(), name).map(CalculationId::as_str);

        assert_eq!(found("Trip.txt"), Some("Trip.txt"));
        assert_eq!(found("Trip"), Some("Trip.txt"));
        assert_eq!(found("TRIP.TXT"), Some("trip.txt"));
        assert_eq!(found("rent"), Some("Rent.txt"));
        assert_eq!(found("Taxes"), None);
    }

    #[test]
    fn only_a_launch_at_login_in_menu_bar_mode_starts_in_the_tray() {
        assert!(starts_in_tray(true, true, &[]));
        assert!(!starts_in_tray(true, false, &[]));
        assert!(!starts_in_tray(false, true, &[]));
        assert!(
            !starts_in_tray(true, true, &[Opening::Link(Link::Show)]),
            "what the launch asks to open needs the window"
        );
    }
}
