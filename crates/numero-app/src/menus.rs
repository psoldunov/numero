//! The app's commands: one GPUI action each, their shortcuts, and the
//! macOS menu bar that lists them (`docs/numi-spec.md` §12.3).
//!
//! Every action is handled app-wide ([`handlers`]), so it works from a
//! shortcut, the menu bar, an in-window menu and the tray alike: the tray
//! dispatches the same actions with `cx.dispatch_action`. Linux has no
//! global menu bar; the shortcuts work there all the same, and the footer's
//! menu lists the commands that have no button.
//!
//! `secondary` is ⌘ on macOS and Ctrl elsewhere.

mod handlers;
pub(crate) mod samples;

use gpui::{Action, App, KeyBinding, Menu, MenuItem, actions};
use gpui_component::input::{Copy, Cut, Paste, Redo, Search, SelectAll, Undo};

use crate::app::{Quit, ResetZoom, ZoomIn, ZoomOut, binding};

actions!(
    numero,
    [
        /// File → New: an empty calculation.
        NewCalculation,
        /// File → Import: a `.txt` or `.numi` file as a new calculation.
        ImportFile,
        /// File → Export: the calculation saved to a file the user picks.
        ExportFile,
        /// The export menu's "Copy to Clipboard": every line with its
        /// result, lined up.
        CopyToClipboard,
        /// File → List: the list of calculations.
        ShowList,
        /// File → Close: closes the window in front.
        CloseWindow,
        /// Edit → Copy Result: the caret line's result.
        CopyResult,
        /// Edit → Copy All: the lines with their results.
        CopyAll,
        /// Edit → Delete All: empties the calculation.
        DeleteAll,
        /// Edit → Surround with Parentheses.
        SurroundWithParentheses,
        /// Numero → Preferences.
        OpenPreferences,
        /// Help → Syntax Guide: a new calculation explaining the syntax.
        OpenDocs,
        /// Opens the folder JavaScript extensions load from.
        OpenExtensionsFolder,
        /// Window → Minimize.
        Minimize,
        /// Window → Zoom.
        ZoomWindow,
        /// Numero → Hide Numero, Hide Others and Show All (macOS).
        HideApp,
        HideOthers,
        ShowAll,
    ]
);

/// Help → Samples: the sample at this index of [`samples::SAMPLES`] as a
/// new calculation.
#[derive(Debug, Clone, PartialEq, Eq, Action)]
#[action(namespace = numero, no_json)]
pub(crate) struct OpenSample(pub usize);

/// Binds the shortcuts and handles every action app-wide. Call it once at
/// start, before the menus are set: they read their keys from the keymap.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys(key_bindings(cx));
    handlers::register(cx);
}

/// The commands' shortcuts, for the platform `cx` runs on.
///
/// `secondary-)` is there because some keyboards report ⇧0 as the character
/// it types. Delete All is not on Ctrl+Alt+Backspace outside macOS, which
/// ends the session on some X11 setups.
pub(crate) fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    let mut bindings = vec![
        binding("secondary-n", NewCalculation, cx),
        binding("secondary-o", ImportFile, cx),
        binding("secondary-s", ExportFile, cx),
        binding("secondary-l", ShowList, cx),
        binding("secondary-w", CloseWindow, cx),
        binding("secondary-shift-c", CopyResult, cx),
        binding("secondary-alt-c", CopyAll, cx),
        binding("secondary-shift-0", SurroundWithParentheses, cx),
        binding("secondary-)", SurroundWithParentheses, cx),
        binding("secondary-,", OpenPreferences, cx),
        binding("secondary-?", OpenDocs, cx),
        binding("secondary-shift-/", OpenDocs, cx),
        binding("secondary-m", Minimize, cx),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("cmd-alt-backspace", DeleteAll, None),
            KeyBinding::new("cmd-h", HideApp, None),
            KeyBinding::new("cmd-alt-h", HideOthers, None),
        ]);
    } else {
        bindings.push(KeyBinding::new("ctrl-shift-backspace", DeleteAll, None));
    }
    bindings
}

/// Puts the menus in the macOS menu bar, through `cx`.
pub(crate) fn set(cx: &mut App) {
    cx.set_menus(menus(true));
}

/// Rebuilds the macOS menu bar with Delete All enabled or not, as `enabled`
/// says. Linux has no menu bar.
pub(crate) fn offer_delete_all(enabled: bool, cx: &mut App) {
    if cfg!(target_os = "macos") {
        cx.set_menus(menus(enabled));
    }
}

/// The menu bar's menus, in Numi's order, with Delete All enabled as
/// `delete_all` says. Returns them left to right.
fn menus(delete_all: bool) -> Vec<Menu> {
    vec![
        Menu::new("Numero").items([
            MenuItem::action("Preferences…", OpenPreferences),
            MenuItem::separator(),
            MenuItem::action("Hide Numero", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Numero", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New", NewCalculation),
            MenuItem::action("Import…", ImportFile),
            MenuItem::action("Export…", ExportFile),
            MenuItem::separator(),
            MenuItem::action("List", ShowList),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Cut", Cut),
            MenuItem::action("Copy", Copy),
            MenuItem::action("Copy Result", CopyResult),
            MenuItem::action("Copy All", CopyAll),
            MenuItem::action("Paste", Paste),
            MenuItem::action("Select All", SelectAll),
            MenuItem::action("Delete All", DeleteAll).disabled(!delete_all),
            MenuItem::action("Surround with Parentheses", SurroundWithParentheses),
            MenuItem::separator(),
            MenuItem::action("Find…", Search),
        ]),
        Menu::new("View").items([
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Actual Size", ResetZoom),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", ZoomWindow),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Syntax Guide", OpenDocs),
            MenuItem::submenu(Menu::new("Samples").items(sample_items())),
            MenuItem::separator(),
            MenuItem::action("Open Extensions Folder", OpenExtensionsFolder),
        ]),
    ]
}

/// Help → Samples: returns one item per sample.
fn sample_items() -> Vec<MenuItem> {
    samples::SAMPLES
        .iter()
        .enumerate()
        .map(|(index, sample)| MenuItem::action(sample.name, OpenSample(index)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn every_shortcut_parses(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| assert!(key_bindings(cx).len() >= 14));
    }

    #[test]
    fn the_menu_bar_follows_numis_order() {
        let names: Vec<_> = menus(true).into_iter().map(|menu| menu.name).collect();
        assert_eq!(names, ["Numero", "File", "Edit", "View", "Window", "Help"]);
    }

    #[test]
    fn delete_all_is_disabled_when_it_would_do_nothing() {
        let delete_all_disabled = |enabled| {
            let edit = menus(enabled).swap_remove(2);
            edit.items
                .iter()
                .find(|item| matches!(item, MenuItem::Action { name, .. } if name == "Delete All"))
                .map(MenuItem::is_disabled)
        };
        assert_eq!(delete_all_disabled(true), Some(false));
        assert_eq!(delete_all_disabled(false), Some(true));
    }

    #[test]
    fn help_offers_every_sample() {
        assert_eq!(sample_items().len(), samples::SAMPLES.len());
    }
}
