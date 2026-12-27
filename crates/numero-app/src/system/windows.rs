//! Showing and hiding the calculator's window, as Numi's toggle does
//! (`docs/numi-spec.md` §12.4): a window in front hides, and the app the
//! user was in comes back; otherwise the window comes forward on the
//! current Space or workspace and takes the keyboard.
//!
//! macOS hides the app, which hands the front back to the app before it,
//! and keeps the window. GPUI can't hide a window on Linux, so there hiding
//! closes it, and showing opens it again on the calculation open last;
//! the calculation is saved first.
//!
//! Closing the window ends the app only on Linux, and only while no tray
//! item could bring it back. On macOS the app keeps running, as Numi does,
//! and the Dock icon or the tray shows the window again.

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Bounds, DisplayId, Pixels, Point, Window, WindowBounds, WindowId,
};

use super::Desktop;
use super::saved_frame::{self, Frame, FrameFile, SavedFrame, Screen};
use super::window_level;
use crate::calculator::main_window;

/// How long after the window last moved its frame is saved.
pub(super) const SAVE_FRAME_AFTER: Duration = Duration::from_millis(400);

/// How long an X11 window manager takes to place a new window.
const PLACED_AFTER: Duration = Duration::from_millis(250);

/// Shows the window, or hides it if it is in front.
pub(super) fn toggle(cx: &mut App) {
    let in_front = main_window::window(cx).is_some_and(|window| {
        window
            .update(cx, |_, window, _| window.is_window_active())
            .unwrap_or(false)
    });
    tracing::info!(in_front, "toggling the window");
    if in_front {
        hide(cx);
    } else {
        show(cx);
    }
}

/// Brings the window forward, opening it if it is closed.
///
/// # Remarks
///
/// The app is activated first: on macOS a window comes forward only in the
/// active app, and the tray, the shortcut and a second launch reach Numero
/// while another app is active. Activating also undoes hiding.
pub(crate) fn show(cx: &mut App) {
    cx.activate(true);
    if let Some(window) = main_window::window(cx)
        && window
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    tracing::info!("opening the window");
    open(cx);
}

/// Hides the window and hands the front back to the app before it. Off
/// macOS that closes the window, saving the calculation first: closing drops
/// the calculator with the save it had scheduled. A window whose calculation
/// can't be saved stays.
fn hide(cx: &mut App) {
    if cfg!(target_os = "macos") {
        cx.hide();
        return;
    }
    let Some(window) = main_window::window(cx) else {
        return;
    };
    if let Some(calculator) = main_window::calculator(cx)
        && !calculator.update(cx, |calculator, cx| calculator.save_now(cx))
    {
        return;
    }
    cx.global_mut::<Desktop>().hiding = true;
    let closed = window.update(cx, |_, window, _| window.remove_window());
    if closed.is_err() {
        cx.global_mut::<Desktop>().hiding = false;
    }
}

/// Opens the window where it was last, or centred at Numi's size.
fn open(cx: &mut App) {
    let desktop = cx.global::<Desktop>();
    let saved = last_frame(desktop.unsaved_frame, desktop.frame_file.as_ref());
    let main = cx.primary_display().map(|display| display.id());
    let mut displays = cx.displays();
    displays.sort_by_key(|display| Some(display.id()) != main);
    let screens: Vec<Screen> = displays
        .iter()
        .map(|display| Screen {
            id: u64::from(display.id()),
            bounds: display.bounds(),
        })
        .collect();
    let placement = saved_frame::place(saved.as_ref(), &screens);
    let display = placement.display.map(DisplayId::from);
    let bounds = match placement.frame {
        Frame::At(bounds) => bounds,
        Frame::Centered(size) => Bounds::centered(display, size, cx),
    };
    let bounds = if placement.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let Some(window) = crate::app::open_window(bounds, display, cx) else {
        return;
    };
    if let Frame::At(saved) = placement.frame
        && !placement.maximized
    {
        put_back_once_placed(window, saved.origin, cx);
    }
    let placed = window.update(cx, |_, window, _| {
        #[cfg(target_os = "macos")]
        window_level::follow_active_space(window);
        window.window_handle().window_id()
    });
    if let Ok(id) = placed {
        cx.global_mut::<Desktop>().main_window = Some(id);
    }
}

/// Where the window was last: `unsaved`, a frame still waiting to be
/// written, before the one in `file`. Returns `None` when there is neither.
fn last_frame(unsaved: Option<SavedFrame>, file: Option<&FrameFile>) -> Option<SavedFrame> {
    unsaved.or_else(|| file.and_then(FrameFile::load))
}

/// Moves the window back to `origin` once the window manager has placed
/// it: KWin and other X11 window managers place a new window themselves,
/// whatever place it asked for. Nothing to do elsewhere: Wayland has no
/// places, and macOS keeps the one asked for.
fn put_back_once_placed(window: AnyWindowHandle, origin: Point<Pixels>, cx: &mut App) {
    if !cfg!(target_os = "linux") {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(PLACED_AFTER).await;
        let _closed = window.update(cx, |_, window, _| window_level::move_to(window, origin));
    })
    .detach();
}

/// Keeps `window` on top once the window manager has it: X11 window
/// managers ignore the request for a window not yet mapped.
pub(super) fn keep_on_top_once_shown(window: &mut Window) {
    window.on_next_frame(|window, _| window_level::keep_on_top(window, true));
}

/// Keeps every window of the app above the others, or not: the
/// calculator's and the preferences', as Numi does.
pub(super) fn set_always_on_top(on: bool, cx: &mut App) {
    for window in cx.windows() {
        let applied = window.update(cx, |_, window, _| window_level::keep_on_top(window, on));
        if let Err(error) = applied {
            tracing::debug!(%error, "a window closed before it could stay on top");
        }
    }
}

/// After a window closed: the calculator's, closed by the user, ends the
/// app on Linux unless the tray item could bring it back.
pub(super) fn closed(cx: &mut App, id: WindowId) {
    let desktop = cx.global_mut::<Desktop>();
    if desktop.main_window != Some(id) {
        return;
    }
    desktop.main_window = None;
    if std::mem::take(&mut desktop.hiding) {
        return;
    }
    let quit = cfg!(not(target_os = "macos")) && !desktop.tray_shown;
    if quit {
        tracing::info!("the window closed; quitting");
        cx.quit();
    }
}

/// The frame of `window` as it is kept: its place only where the platform
/// reports one.
///
/// Each platform reports the size a window was opened at differently: X11
/// grows the window by its shadow (the client inset) and reports that as
/// its bounds, the size asked for being the inner bounds; Wayland reports
/// the size asked for as the bounds, and its inner bounds are smaller
/// still. The place is the outer corner on X11, where alone it is known.
///
/// X11 also reports a maximized or fullscreen window's screen-sized
/// rectangle as the one it goes back to, so the size and place there are
/// those of the frame file.
///
/// # Remarks
///
/// X11 may report a window's new size before it says the window is
/// maximized or fullscreen, so the frame still waiting to be written can be
/// screen-sized. Only a frame that lasted [`SAVE_FRAME_AFTER`] reaches the
/// file, whatever its size.
pub(super) fn frame_of(window: &Window, cx: &App) -> SavedFrame {
    let (bounds, maximized) = unpack(window.window_bounds());
    let size = if window_level::is_x11(window) {
        unpack(window.inner_window_bounds()).0.size
    } else {
        bounds.size
    };
    let positioned = window_level::knows_position(window);
    let live = SavedFrame {
        width: size.width.as_f32(),
        height: size.height.as_f32(),
        x: positioned.then(|| bounds.origin.x.as_f32()),
        y: positioned.then(|| bounds.origin.y.as_f32()),
        display: window.display(cx).map(|display| u64::from(display.id())),
        maximized,
    };
    // shortcut: a resize less than `SAVE_FRAME_AFTER` before maximizing or fullscreen is lost, keep the last confirmed frame in `Desktop` if noticed
    let file = cx
        .try_global::<Desktop>()
        .and_then(|desktop| desktop.frame_file.as_ref());
    kept_frame(
        live,
        window_level::is_x11(window),
        window.is_fullscreen(),
        file,
    )
}

/// The frame to keep for a window that reports `live` and `fullscreen`, on
/// X11 or not as `x11` says: an X11 window that is maximized or fullscreen
/// goes back to the frame kept in `file`. Returns `live` for any other.
fn kept_frame(
    live: SavedFrame,
    x11: bool,
    fullscreen: bool,
    file: Option<&FrameFile>,
) -> SavedFrame {
    if x11 && (live.maximized || fullscreen) {
        going_back_to(live, file)
    } else {
        live
    }
}

/// The frame `live` with the size and place the window goes back
/// to: those kept in `file`. Returns `live` as it is when `file` is `None`
/// or holds no frame.
fn going_back_to(live: SavedFrame, file: Option<&FrameFile>) -> SavedFrame {
    file.and_then(FrameFile::load)
        .map_or(live, |normal| SavedFrame {
            width: normal.width,
            height: normal.height,
            x: normal.x,
            y: normal.y,
            ..live
        })
}

/// The rectangle inside `bounds`, and whether the window is maximized.
fn unpack(bounds: WindowBounds) -> (Bounds<Pixels>, bool) {
    match bounds {
        WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame `width` wide.
    fn frame(width: f32) -> SavedFrame {
        SavedFrame {
            width,
            height: 420.,
            x: None,
            y: None,
            display: None,
            maximized: false,
        }
    }

    #[test]
    fn a_frame_not_yet_written_wins_over_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = FrameFile::in_dir(dir.path());
        file.save(&frame(500.)).unwrap();

        assert_eq!(
            last_frame(Some(frame(700.)), Some(&file)),
            Some(frame(700.))
        );
        assert_eq!(last_frame(None, Some(&file)), Some(frame(500.)));
    }

    #[test]
    fn an_x11_fullscreen_window_keeps_the_size_and_place_it_goes_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let file = FrameFile::in_dir(dir.path());
        let normal = SavedFrame {
            x: Some(40.),
            y: Some(80.),
            ..frame(600.)
        };
        file.save(&normal).unwrap();
        let screen = SavedFrame {
            height: 1080.,
            x: Some(0.),
            y: Some(0.),
            ..frame(1920.)
        };

        assert_eq!(kept_frame(screen, true, true, Some(&file)), normal);
        assert_eq!(kept_frame(screen, true, false, Some(&file)), screen);
        assert_eq!(kept_frame(screen, false, true, Some(&file)), screen);
    }

    #[test]
    fn a_maximized_window_keeps_the_size_it_goes_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let file = FrameFile::in_dir(dir.path());
        let live = SavedFrame {
            height: 1080.,
            maximized: true,
            ..frame(1920.)
        };
        assert_eq!(going_back_to(live, Some(&file)), live);

        let nearly = SavedFrame {
            height: 1040.,
            ..frame(1880.)
        };
        file.save(&nearly).unwrap();

        let kept = going_back_to(live, Some(&file));

        assert_eq!(
            kept,
            SavedFrame {
                maximized: true,
                ..nearly
            }
        );
        file.save(&kept).unwrap();
        assert_eq!(going_back_to(live, Some(&file)), kept);
    }
}
