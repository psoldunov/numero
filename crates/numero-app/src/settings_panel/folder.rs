//! The calculations folder: where the `.txt` files live, which may be a
//! folder iCloud Drive, Syncthing or Dropbox syncs. "Choose…" picks
//! another, "Reset to default" goes back to the one under the data
//! directory. Nothing is moved unless the user asks: when the new folder
//! is empty and the old one isn't, a button offers to move them there, and
//! stays until all of them have moved.

use std::fmt::Display;
use std::path::PathBuf;

use gpui::{Context, IntoElement, ParentElement as _, PathPromptOptions, Styled as _, px};
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::Preferences;
use super::controls::{button, hint, panel, path_field, primary_button, section};
use super::look::Look;
use crate::calculator::dialog_answer;

const ABOUT: &str = "Each calculation is a .txt file in this folder. Pick one that Syncthing, \
Dropbox or iCloud Drive syncs to use them on more than one computer.";

impl Preferences {
    /// Where the calculations are kept, and the buttons that change it.
    pub(super) fn folder_section(
        &self,
        look: &Look,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let (folder, custom, offer) = self
            .calculator
            .read_with(cx, |calculator, _| {
                (
                    calculator.calculations_folder(),
                    calculator.settings.calculations_dir.is_some(),
                    calculator.move_offer.clone(),
                )
            })
            .unwrap_or_default();
        let shown = folder.map_or_else(
            || "Not kept: this system has no data folder".to_owned(),
            |folder| folder.display().to_string(),
        );
        let buttons = h_flex()
            .gap_2()
            .child(
                button("choose-folder", "Choose…", look, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
            )
            .child(
                button("default-folder", "Reset to default", look, cx)
                    .disabled(!custom)
                    .on_click(cx.listener(|this, _, _, cx| this.set_folder(None, cx))),
            );
        let offer = offer.map(|old| {
            v_flex()
                .gap_2()
                .child(hint(
                    format!("There are still calculations in {}.", old.display()),
                    look.ink,
                ))
                .child(
                    h_flex().child(
                        primary_button("move-calculations", "Move them here", look, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.move_calculations(cx))),
                    ),
                )
        });
        let status = self
            .folder_status
            .clone()
            .map(|status| hint(status, look.ink));
        section(
            "Calculations folder",
            panel(look).py(px(12.)).child(
                v_flex()
                    .gap(px(10.))
                    .child(hint(ABOUT, look.muted))
                    .child(path_field(shown, look))
                    .child(buttons)
                    .children(offer)
                    .children(status),
            ),
            look,
        )
    }

    /// Asks for a folder and keeps the calculations there from now on.
    fn choose_folder(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use this folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = picked.await;
            let _ = this.update(cx, |this, cx| this.folder_picked(answer, cx));
        })
        .detach();
    }

    /// Follows the folder dialog's `answer`: keeps the calculations in the
    /// folder picked, or says why no dialog could be shown, through `cx`. A
    /// cancel changes nothing.
    fn folder_picked<E: Display, C>(
        &mut self,
        answer: Result<Result<Option<Vec<PathBuf>>, E>, C>,
        cx: &mut Context<'_, Self>,
    ) {
        match dialog_answer(answer) {
            Ok(picked) => {
                if let Some(folder) = picked.and_then(|paths| paths.into_iter().next()) {
                    self.set_folder(Some(folder), cx);
                }
            }
            Err(failure) => {
                self.folder_status = Some(failure);
                cx.notify();
            }
        }
    }

    /// Has the calculator keep calculations in `folder` (`None` for the default),
    /// keeps its error to show, and redraws through `cx`.
    fn set_folder(&mut self, folder: Option<PathBuf>, cx: &mut Context<'_, Self>) {
        self.folder_status = None;
        let changed = self.calculator.update(cx, |calculator, cx| {
            calculator.set_calculations_dir(folder, cx)
        });
        if let Ok(Err(error)) = changed {
            self.folder_status = Some(error);
        }
        cx.notify();
    }

    /// Has the calculator move the calculations into the chosen folder, keeps the
    /// count moved or the error to show, and redraws through `cx`.
    fn move_calculations(&mut self, cx: &mut Context<'_, Self>) {
        let moved = self
            .calculator
            .update(cx, |calculator, cx| calculator.move_calculations_here(cx));
        self.folder_status = match moved {
            Ok(Ok(1)) => Some("Moved 1 calculation.".to_owned()),
            Ok(Ok(count)) => Some(format!("Moved {count} calculations.")),
            Ok(Err(error)) => Some(error),
            Err(_) => None,
        };
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::tests::preferences;
    use crate::library::LibraryPaths;

    #[gpui::test]
    fn moving_one_calculation_is_said_in_the_singular(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        LibraryPaths::in_dir(dir.path())
            .open(None)
            .create("Rent")
            .unwrap();
        let (_calculator, preferences, cx) = preferences(dir.path(), cx);
        preferences.update(cx, |preferences, cx| {
            preferences.set_folder(Some(dir.path().join("synced")), cx);
        });
        cx.run_until_parked();

        preferences.update(cx, |preferences, cx| preferences.move_calculations(cx));

        assert_eq!(
            preferences.read_with(cx, |preferences, _| preferences.folder_status.clone()),
            Some("Moved 1 calculation.".to_owned())
        );
    }

    #[gpui::test]
    fn a_folder_dialog_that_cant_be_shown_is_said_in_preferences(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (calculator, preferences, cx) = preferences(dir.path(), cx);
        let used = calculator.read_with(cx, |calculator, _| calculator.calculations_folder());

        preferences.update(cx, |preferences, cx| {
            preferences.folder_picked::<&str, ()>(Ok(Err("no portal")), cx);
        });

        assert_eq!(
            preferences.read_with(cx, |preferences, _| preferences.folder_status.clone()),
            Some("Couldn't open the file dialog: no portal".to_owned())
        );
        calculator.read_with(cx, |calculator, _| {
            assert_eq!(calculator.calculations_folder(), used);
        });
    }
}
