//! The menu-bar item on macOS: an `NSStatusItem` through `tray-icon`, as
//! concierge's (`crates/concierge-app/src/tray/macos.rs`). The glyph is a
//! template image, so AppKit draws it in the menu bar's own colour. A left
//! click shows or hides the window and a right click opens the menu, as
//! Numi's `StatusItemButton` does.
//!
//! AppKit owns the status item, so it is made on the main thread and lives
//! in the app's state until menu-bar mode is turned off.
//!
//! `muda` and `tray-icon` each take one event handler per process and ignore
//! every later one, so the handlers are installed once and an item of the
//! menu is told by its id, which is the same every time the menu is built.

use std::sync::Once;

use async_channel::Sender;
use gpui::App;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{MENU, TITLE, TrayEvent, TrayItem, glyph, send};
use crate::system::Event;

/// The icon's side in pixels: the menu bar's 22 points at twice the scale.
const ICON_SIZE: u32 = 44;

/// How much of the side the glyph leaves clear on every side, so it stands
/// about 16 points tall, the weight of the system's own items.
const ICON_MARGIN: f64 = 3. / 22.;

/// The status item, shown for as long as this lives.
pub(in crate::system) struct Tray {
    _item: Option<TrayIcon>,
}

impl std::fmt::Debug for Tray {
    /// Writes only the type's name: the item has nothing to show. Takes the
    /// formatter and returns what writing to it gave.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Tray")
    }
}

impl Tray {
    /// Puts the item in the menu bar with [`MENU`] and reports to `events`
    /// whether it shows and what the user does with it. Returns the item,
    /// which stays up until it is dropped. Call it on the main thread.
    pub(in crate::system) fn start(events: Sender<Event>, _cx: &App) -> Self {
        listen(&events);
        match build() {
            Ok(item) => {
                tracing::info!("the menu-bar item is up");
                send(&events, TrayEvent::Shown);
                Self { _item: Some(item) }
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't put up the menu-bar item");
                send(&events, TrayEvent::Unavailable(error));
                Self { _item: None }
            }
        }
    }
}

/// Sends the clicks and menu choices of every status item this process puts
/// up to `events`. Only the first call installs the handlers: the libraries
/// keep the first one they get, and `events` is the app's one channel.
fn listen(events: &Sender<Event>) {
    static LISTENING: Once = Once::new();
    LISTENING.call_once(|| {
        let chosen = events.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some(item) = item_of(&event.id) {
                send(&chosen, TrayEvent::Chose(item));
            }
        }));
        let clicked = events.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                send(&clicked, TrayEvent::Toggle);
            }
        }));
    });
}

/// The id the menu entry for `item` is built with, the same for every menu.
fn menu_id(item: TrayItem) -> MenuId {
    MenuId::new(format!("{item:?}"))
}

/// The item of [`MENU`] whose entry has `id`, if one does.
fn item_of(id: &MenuId) -> Option<TrayItem> {
    MENU.iter()
        .flatten()
        .map(|&(_, item)| item)
        .find(|&item| menu_id(item) == *id)
}

/// Builds the status item with its icon and menu.
///
/// # Errors
///
/// The library's reason, when AppKit won't take the menu, the icon or the
/// item.
fn build() -> Result<TrayIcon, String> {
    let menu = Menu::new();
    for entry in MENU {
        let appended = match entry {
            Some((label, item)) => {
                menu.append(&MenuItem::with_id(menu_id(item), label, true, None))
            }
            None => menu.append(&PredefinedMenuItem::separator()),
        };
        appended.map_err(|error| error.to_string())?;
    }
    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_menu_on_right_click(true)
        .with_icon_templated(icon()?)
        .with_tooltip(TITLE)
        .build()
        .map_err(|error| error.to_string())
}

/// The glyph, black where it covers and clear elsewhere, for a template
/// image.
///
/// # Errors
///
/// The library's reason, when it won't take the pixels as an icon.
fn icon() -> Result<Icon, String> {
    let rgba = glyph(ICON_SIZE, ICON_MARGIN)
        .into_iter()
        .flat_map(|alpha| [0, 0, 0, alpha])
        .collect();
    Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_entry_is_known_by_its_id_in_any_menu_built() {
        for &(_, item) in MENU.iter().flatten() {
            assert_eq!(item_of(&menu_id(item)), Some(item));
        }
        assert_eq!(item_of(&MenuId::new("Print")), None);
    }
}
