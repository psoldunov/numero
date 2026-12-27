//! Starting the app: gpui-component, the theme, the shortcuts and the
//! calculator's window.
//!
//! One Numero runs at a time: a second launch hands what it was asked to
//! open to the first and exits (`system`). Ctrl+Q or ⌘Q ends the app, once
//! the open calculation is saved; closing the window ends it only on Linux,
//! and only while no tray item could bring the window back. Editing keys
//! (copy, paste, undo, select all) come from gpui-component's editor, which
//! binds them with Ctrl on Linux and ⌘ on macOS.

use gpui::{
    Action, AnyWindowHandle, App, AppContext as _, DisplayId, KeyBinding, QuitMode,
    TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowOptions, actions,
};
use gpui_component::Theme;

use crate::calculator::{
    Calculator, Sources, keep_language, keep_launched_before, keep_rates_fresh, main_window,
};
use crate::settings::SettingsFile;
use crate::system::{self, Launch};
use crate::{frame, menus, system_locale, title_bar};

actions!(numero, [Quit, ZoomIn, ZoomOut, ResetZoom]);

const TITLE: &str = "Numero";
/// The app's id: its Wayland app id, its tray item's, its autostart entry's
/// and its single instance's socket's name.
/// Reverse-DNS, as the XDG GlobalShortcuts portal requires; also the Wayland
/// app id, so the installed desktop file is `dev.soldunov.numero.desktop`.
pub(crate) const APP_ID: &str = "dev.soldunov.numero";
/// The icon theme name the packages install the app icon under.
#[cfg(target_os = "linux")]
pub(crate) const ICON_NAME: &str = "numero";

/// Runs the app until the user quits, unless Numero runs already: then
/// this launch shows it, hands it what to open, and returns.
///
/// Closing the window doesn't end the app by itself: `system` decides.
pub(crate) fn run() {
    let Some(launch) = system::launch() else {
        return;
    };
    let application = gpui::application()
        .with_assets(crate::assets::Assets)
        .with_quit_mode(QuitMode::Explicit);
    launch.listen(&application);
    application.run(move |cx| start(launch, cx));
}

/// Sets up the starting app `cx`: gpui-component, the theme, the shortcuts,
/// the menus and the system's language and separators. Then makes the
/// settings file if there is none, and hands `launch` and the saved settings
/// to `system`, which opens the window at its saved frame.
///
/// The frame's plugins go either side of gpui-component's own, which would
/// otherwise wrap the window in its square border.
fn start(launch: Launch, cx: &mut App) {
    frame::register_capture(cx);
    gpui::init(cx);
    frame::register_frame(cx);
    Theme::sync_system_appearance(None, cx);
    crate::ui_font::apply(cx);
    cx.bind_keys(key_bindings(cx));
    menus::init(cx);
    cx.on_action(|_: &Quit, cx| cx.defer(|cx| quit_once_saved(|cx| cx.quit(), cx)));
    if cfg!(target_os = "macos") {
        menus::set(cx);
    }
    system_locale::read_formats();
    keep_language(system_locale::language().as_deref(), cx);
    keep_rates_fresh(cx);
    let settings = SettingsFile::from_env()
        .map(|file| {
            if !file.create_if_missing() {
                keep_launched_before(cx);
            }
            file.load()
        })
        .unwrap_or_default();
    system::start(launch, &settings, cx);
}

/// Ends the app by calling `end`, once the open calculation is saved. When
/// it can't be, the app stays, comes to the front and says so in the footer,
/// so that quitting never drops edits.
pub(crate) fn quit_once_saved(end: impl FnOnce(&mut App), cx: &mut App) {
    if main_window::save(cx) {
        end(cx);
    } else {
        cx.activate(true);
    }
}

/// An app-wide binding of the chord `keys` to `action`, with `secondary`
/// resolved for the platform `cx` runs on.
///
/// `KeyBinding::new` takes no app, so it refuses `secondary`.
///
/// # Panics
///
/// On a chord GPUI can't parse.
pub(crate) fn binding(keys: &str, action: impl Action, cx: &App) -> KeyBinding {
    KeyBinding::load(keys, Box::new(action), None, false, None, cx)
        .unwrap_or_else(|error| panic!("{keys}: {error}"))
}

/// The app's own shortcuts, for the platform `cx` runs on: `secondary` is ⌘
/// on macOS and Ctrl elsewhere.
pub(crate) fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    vec![
        binding("secondary-q", Quit, cx),
        binding("secondary-=", ZoomIn, cx),
        binding("secondary-+", ZoomIn, cx),
        binding("secondary-shift-=", ZoomIn, cx),
        binding("secondary--", ZoomOut, cx),
        binding("secondary-0", ResetZoom, cx),
    ]
}

/// Opens the calculator's window at `bounds` on `display`, on the
/// calculation open last. Returns the window's handle; if it can't be
/// opened, logs why, quits through `cx` and returns `None`.
///
/// The frame joins the window before the view is built, so the first frame
/// knows whether the desktop blurs.
pub(crate) fn open_window(
    bounds: WindowBounds,
    display: Option<DisplayId>,
    cx: &mut App,
) -> Option<AnyWindowHandle> {
    let sources = Sources::from_env();
    let options = WindowOptions {
        window_bounds: Some(bounds),
        display_id: display,
        ..window_options()
    };
    let opened = gpui::open_window(options, cx, |window, cx| {
        crate::blur::connect(window, cx);
        cx.new(|cx| {
            let calculator = Calculator::new(sources, window, cx);
            cx.observe_window_bounds(window, |_, window, cx| system::frame_changed(window, cx))
                .detach();
            calculator
        })
    });
    match opened {
        Ok((window, _)) => Some(window),
        Err(error) => {
            tracing::error!(%error, "couldn't open the window");
            cx.quit();
            None
        }
    }
}

/// The calculator window's options: its minimum size and app id, on top of
/// the platform's. Returns them without bounds or a display.
fn window_options() -> WindowOptions {
    WindowOptions {
        window_min_size: Some(system::MIN_WINDOW_SIZE),
        app_id: Some(APP_ID.to_owned()),
        ..platform_window_options(TITLE, title_bar::HEIGHT)
    }
}

/// The window draws its own title bar and rounded frame, so it looks the
/// same on every desktop, GNOME included, which draws none. The surface is
/// transparent: the frame paints the translucent background, and asks the
/// compositor to blur behind it where it can (`KWin` on Wayland). Returns
/// the options every window of the app shares, with `title` as its title;
/// `_bar_height` is the app's title bar's, which only macOS places things by.
#[cfg(not(target_os = "macos"))]
pub(crate) fn platform_window_options(title: &'static str, _bar_height: f32) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..TitlebarOptions::default()
        }),
        window_decorations: Some(gpui::WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        app_owns_titlebar_drag: true,
        ..WindowOptions::default()
    }
}

/// AppKit draws the frame, its corners and shadow, and the traffic lights,
/// which sit in the app's own title bar (concierge's ADR 0063). The window
/// is transparent and the window server blurs behind it. The title bar
/// moves the window and answers a double click itself, as on Linux. Returns
/// the options every window of the app shares, with `title` as its title and
/// the traffic lights centred in a title bar `bar_height` high.
#[cfg(target_os = "macos")]
pub(crate) fn platform_window_options(title: &'static str, bar_height: f32) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: Some(title_bar::traffic_lights(bar_height)),
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        app_owns_titlebar_drag: true,
        ..WindowOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn every_shortcut_parses(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| assert_eq!(key_bindings(cx).len(), 6));
    }
}
