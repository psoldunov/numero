//! The settings, applied as they change and saved, and zooming, which moves
//! the text size by a shortcut.
//!
//! The Preferences window changes the settings from its own window, so
//! nothing here needs the calculator's: what does (the theme) runs once
//! the change is over, in the calculator's window.

use std::io;

use gpui::{Context, Window};
use gpui_component::{Theme, ThemeMode};

use super::Calculator;
use crate::settings::{Appearance, MAX_ZOOM, MIN_ZOOM, Settings};

/// How far one zoom moves the text size.
const ZOOM_STEP: f32 = 2.;

/// A change to the text size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Zoom {
    In,
    Out,
    Reset,
}

impl Zoom {
    /// The zoom after this one, from `zoom`.
    pub(crate) fn apply(self, zoom: f32) -> f32 {
        match self {
            Self::In => (zoom + ZOOM_STEP).min(MAX_ZOOM),
            Self::Out => (zoom - ZOOM_STEP).max(MIN_ZOOM),
            Self::Reset => 0.,
        }
    }
}

impl Calculator {
    /// Applies `zoom` to the text size and saves the settings through `cx`.
    pub(crate) fn zoom(&mut self, zoom: Zoom, cx: &mut Context<'_, Self>) {
        self.update_settings(|settings| settings.zoom = zoom.apply(settings.zoom), cx);
    }

    /// Changes the settings, keeps them in range, saves and applies them.
    /// `change` edits a copy of the settings; `cx` is the calculator's
    /// context. A change that leaves them equal does nothing. A failed save
    /// is logged and said in the footer; the change still applies.
    pub(crate) fn update_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
        cx: &mut Context<'_, Self>,
    ) {
        let mut next = self.settings.clone();
        change(&mut next);
        let next = next.checked();
        if next == self.settings {
            return;
        }
        if let Err(error) = self.save_settings(&next) {
            tracing::error!(%error, "couldn't save the settings");
            self.show_notice("Couldn't save the settings", cx);
        }
        self.apply_settings(next, cx);
    }

    /// Writes `settings` to the settings file, if they are kept.
    ///
    /// # Errors
    ///
    /// When the file or its folder can't be written.
    pub(super) fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        self.settings_file
            .as_ref()
            .map_or(Ok(()), |file| file.save(settings))
    }

    /// Takes `next` as the settings, applies them and tells the rest of the
    /// app.
    ///
    /// # Remarks
    ///
    /// The rest of the app is told after the change is over, so the system's
    /// side may reach the window this change came from.
    pub(super) fn apply_settings(&mut self, next: Settings, cx: &mut Context<'_, Self>) {
        let old = std::mem::replace(&mut self.settings, next);
        self.engine.set_config(self.settings.config());
        if old.appearance != self.settings.appearance {
            self.in_window(cx, Self::apply_appearance);
        }
        let new = self.settings.clone();
        cx.defer(move |cx| crate::system::settings_changed(&new, cx));
        self.evaluate(cx);
    }

    /// Puts the theme of `window` in the chosen mode, or the desktop's, then
    /// has the calculator follow it through `cx`. Every window is refreshed,
    /// since the Preferences window draws with the theme too.
    pub(super) fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        match self.settings.appearance {
            Appearance::System => Theme::sync_system_appearance(Some(window), cx),
            Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        }
        cx.refresh_windows();
        self.follow_theme(cx);
    }
}
