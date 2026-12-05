//! The global shortcut's recorder: a click starts it, the next key
//! combination becomes the shortcut, Esc gives up and ✕ clears it. The
//! shortcut is kept as a GPUI keystroke (`ctrl-alt-space`), which the
//! system module registers with the desktop. A new one is saved and shown
//! only once the desktop has taken it; a refusal is shown under the field.
//! The app waits for that answer, one at a time, so closing Preferences
//! doesn't lose it.
//!
//! The recorder takes keystrokes before GPUI matches them to bindings
//! (`App::intercept_keystrokes`), so recording Ctrl+Q doesn't quit, as in
//! concierge's Hotkeys pane.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Global, InteractiveElement as _, IntoElement, Keystroke,
    OperatingSystem, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, WeakEntity, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::Preferences;
use super::controls::hint;
use super::look::Look;
use crate::calculator::{Calculator, main_window};
use crate::settings::{Settings, SettingsFile};
use crate::system::Hotkey;

/// The system this build runs on, whose names for the modifiers keystrokes
/// are read and written in.
const HOST_OS: OperatingSystem = if cfg!(target_os = "macos") {
    OperatingSystem::Mac
} else {
    OperatingSystem::Linux
};

/// What a keystroke does to a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Esc: stop, keeping the shortcut as it was.
    Cancel,
    /// Keys that can't be a global shortcut, such as a plain letter.
    Refuse,
    /// A modifier on its own: wait for the rest.
    Wait,
    /// The new shortcut.
    Take(String),
}

/// What `keystroke` does to a recording: a chord is taken only when
/// [`Hotkey::parse`] accepts it as a global shortcut.
pub(crate) fn outcome(keystroke: &Keystroke) -> Outcome {
    let held = &keystroke.modifiers;
    let key = keystroke.key.as_str();
    if key == "escape" && !held.modified() {
        return Outcome::Cancel;
    }
    if key.is_empty() || matches!(key, "shift" | "control" | "alt" | "platform" | "function") {
        return Outcome::Wait;
    }
    let pressed = Keystroke {
        modifiers: *held,
        key: key.to_owned(),
        key_char: None,
    };
    let chord = pressed.unparse(HOST_OS);
    if Hotkey::parse(&chord).is_ok() {
        Outcome::Take(chord)
    } else {
        Outcome::Refuse
    }
}

/// A shortcut as the platform writes one: `⌃⌥Space` on macOS,
/// `Ctrl+Alt+Space` elsewhere.
pub(crate) fn describe(hotkey: &str) -> String {
    let Ok(keystroke) = Keystroke::parse_with_os(hotkey, HOST_OS) else {
        return hotkey.to_owned();
    };
    let held = keystroke.modifiers;
    let key = key_name(&keystroke.key);
    if cfg!(target_os = "macos") {
        let marks = [
            (held.control, "⌃"),
            (held.alt, "⌥"),
            (held.shift, "⇧"),
            (held.platform, "⌘"),
        ];
        let prefix: String = marks
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, mark)| *mark)
            .collect();
        format!("{prefix}{key}")
    } else {
        let names = [
            (held.control, "Ctrl"),
            (held.alt, "Alt"),
            (held.shift, "Shift"),
            (held.platform, "Super"),
        ];
        let mut parts: Vec<String> = names
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| (*name).to_owned())
            .collect();
        parts.push(key);
        parts.join("+")
    }
}

/// The shortcut `hotkey` as Preferences shows it in the app `cx`: the keys
/// the desktop said work it, or else those asked for.
fn shown(hotkey: &str, cx: &App) -> String {
    Hotkey::assigned_keys(hotkey, cx).unwrap_or_else(|| describe(hotkey))
}

/// `key` with its first character in upper case.
fn key_name(key: &str) -> String {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The recording under way, if any.
#[derive(Default)]
pub(super) struct Recorder {
    recording: Option<Recording>,
    /// Whether these Preferences wait for the desktop's answer on a new
    /// shortcut.
    waiting: bool,
    /// Why the desktop refused the last shortcut.
    refusal: Option<String>,
}

/// The app's wait for the desktop's answer on a new shortcut, whether or
/// not the Preferences that asked are still open. Dropping the task leaves
/// that shortcut unsaved.
// shortcut: a desktop that never answers blocks recording until ✕ or a restart; add a timeout if a portal does that
#[derive(Default)]
struct Asking(Option<Task<()>>);

impl Global for Asking {}

/// Whether the desktop still has a shortcut to answer for, in the app `cx`.
fn is_asking(cx: &App) -> bool {
    cx.try_global::<Asking>()
        .is_some_and(|asking| asking.0.is_some())
}

/// Saves `hotkey` as the shortcut: through `calculator`, or the calculator
/// open now if that one is gone, or else straight into the settings file,
/// as when the window is hidden on Linux. `cx` is the app.
fn keep(hotkey: String, calculator: &WeakEntity<Calculator>, cx: &mut App) {
    if let Some(calculator) = calculator.upgrade().or_else(|| main_window::calculator(cx)) {
        calculator.update(cx, |calculator, cx| {
            calculator.update_settings(|settings| settings.hotkey = Some(hotkey), cx);
        });
        return;
    }
    let Some(file) = SettingsFile::from_env() else {
        return;
    };
    let settings = Settings {
        hotkey: Some(hotkey),
        ..file.load()
    };
    if let Err(error) = file.save(&settings) {
        tracing::error!(%error, "couldn't save the shortcut");
    }
}

/// A recording: the keys pressed next become the shortcut.
struct Recording {
    refused: bool,
    _intercept: Subscription,
}

impl Recorder {
    /// Whether a recording is under way.
    pub(super) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// Gives up, keeping the shortcut as it was.
    pub(super) fn stop(&mut self, cx: &mut Context<'_, Preferences>) {
        if self.recording.take().is_some() {
            cx.notify();
        }
    }
}

impl Preferences {
    /// Waits for the next key combination in `window`, unless the desktop
    /// still has the last one to answer for. `cx` is these Preferences'.
    pub(super) fn start_recording(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if is_asking(cx) {
            return;
        }
        window.focus(&self.focus, cx);
        let here = window.window_handle();
        let view = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != here {
                return;
            }
            let taken = view
                .update(cx, |this, cx| this.recorded(&event.keystroke, cx))
                .unwrap_or(false);
            if taken {
                cx.stop_propagation();
            }
        });
        self.recorder.refusal = None;
        self.recorder.recording = Some(Recording {
            refused: false,
            _intercept: intercept,
        });
        cx.notify();
    }

    /// Takes `keystroke` for the recording; true when it was the
    /// recorder's.
    pub(super) fn recorded(&mut self, keystroke: &Keystroke, cx: &mut Context<'_, Self>) -> bool {
        let Some(recording) = &mut self.recorder.recording else {
            return false;
        };
        match outcome(keystroke) {
            Outcome::Wait => false,
            Outcome::Refuse => {
                recording.refused = true;
                cx.notify();
                true
            }
            Outcome::Cancel => {
                self.recorder.stop(cx);
                true
            }
            Outcome::Take(hotkey) => {
                self.recorder.recording = None;
                let bound = crate::system::bind_hotkey(hotkey.clone(), cx);
                self.commit(hotkey, bound, cx);
                true
            }
        }
    }

    /// Saves `hotkey` once `bound`, the desktop's answer, says it took it,
    /// or else keeps the shortcut as it was and shows why. The app does the
    /// waiting, so the answer counts even if these Preferences close first.
    /// `cx` is theirs.
    pub(super) fn commit(
        &mut self,
        hotkey: String,
        bound: Task<Result<(), String>>,
        cx: &mut Context<'_, Self>,
    ) {
        self.recorder.refusal = None;
        self.recorder.waiting = true;
        let calculator = self.calculator.clone();
        let wait = cx.spawn(async move |this, cx| {
            let answer = bound.await;
            cx.update(|cx| {
                cx.set_global(Asking::default());
                let refusal = match answer {
                    Ok(()) => {
                        keep(hotkey, &calculator, cx);
                        None
                    }
                    Err(reason) => Some(format!("Couldn't use {}: {reason}", describe(&hotkey))),
                };
                let _closed = this.update(cx, |this, cx| {
                    this.recorder.waiting = false;
                    this.recorder.refusal = refusal;
                    cx.notify();
                });
                cx.refresh_windows();
            });
        });
        cx.set_global(Asking(Some(wait)));
        cx.notify();
    }

    /// Why the desktop refused the last shortcut, if it did.
    #[cfg(test)]
    pub(super) fn refusal(&self) -> Option<&str> {
        self.recorder.refusal.as_deref()
    }

    /// What the shortcut does, or, while recording, what to press, and
    /// afterwards what the desktop said.
    pub(super) fn recorder_hint(&self, look: &Look) -> AnyElement {
        match &self.recorder.recording {
            Some(recording) if recording.refused => hint(REFUSED, look.danger),
            Some(_) => hint("Press the keys together. Esc cancels.", look.muted),
            None if self.recorder.waiting => hint(WAITING, look.muted),
            None => match &self.recorder.refusal {
                Some(refusal) => hint(refusal.clone(), look.danger),
                None => hint("Shows and hides Numero from any app", look.muted),
            },
        }
    }

    /// The field that records the shortcut, ringed in the accent while it
    /// listens, with the ✕ that clears it inside.
    pub(super) fn recorder(
        &self,
        look: &Look,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let hotkey = self.settings(cx).hotkey;
        let recording = self.recorder.is_recording();
        let (label, ink) = match (recording, &hotkey) {
            _ if is_asking(cx) => (WAITING.to_owned(), look.muted),
            (true, _) => ("Press keys…".to_owned(), look.ink),
            (false, Some(hotkey)) => (shown(hotkey, cx), look.ink),
            (false, None) => ("Record shortcut".to_owned(), look.muted),
        };
        let (track, hover, clear_hover, muted) =
            (look.track, look.button, look.button_hover, look.muted);
        h_flex()
            .id("hotkey-recorder")
            .w(px(168.))
            .h(px(26.))
            .pl(px(10.))
            .pr(px(3.))
            .gap_1()
            .rounded(px(7.))
            .bg(track)
            .border_2()
            .border_color(if recording {
                look.accent
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.recorder.is_recording() {
                    this.recorder.stop(cx);
                } else {
                    this.start_recording(window, cx);
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(ink)
                    .child(label),
            )
            .when(hotkey.is_some() && !recording, |field| {
                field.child(
                    div()
                        .id("hotkey-clear")
                        .size(px(18.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .text_color(muted)
                        .hover(move |style| style.bg(clear_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.recorder.stop(cx);
                            cx.set_global(Asking::default());
                            this.recorder.waiting = false;
                            this.recorder.refusal = None;
                            this.update(|settings| settings.hotkey = None, cx);
                        }))
                        .child(Icon::new(IconName::Close).xsmall()),
                )
            })
    }
}

/// Shown while the desktop still has a new shortcut to answer for.
const WAITING: &str = "Waiting for the desktop…";

/// What to press instead of refused keys, in the platform's words.
const REFUSED: &str = if cfg!(target_os = "macos") {
    "Try ⌃, ⌥ or ⌘ with a plain letter, digit or Space"
} else {
    "Try Ctrl, Alt or Super with a plain letter, digit or Space"
};

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::calculator::{Calculator, Sources};
    use crate::settings::SettingsFile;

    /// A calculator whose settings are kept in `dir` and the Preferences for
    /// it, both in the test app `cx`. Returns them and the window's context.
    fn opened<'a>(
        dir: &std::path::Path,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Calculator>,
        Entity<Preferences>,
        &'a mut VisualTestContext,
    ) {
        cx.update(gpui_component::init);
        let sources = Sources {
            library: None,
            settings: Some(SettingsFile::in_dir(dir)),
            extensions: None,
        };
        let (calculator, cx) =
            cx.add_window_view(|window, cx| Calculator::new(sources, window, cx));
        let weak = calculator.downgrade();
        let preferences = cx.update(|window, cx| cx.new(|cx| Preferences::new(weak, window, cx)));
        cx.run_until_parked();
        (calculator, preferences, cx)
    }

    /// Commits `ctrl-alt-space` in `preferences` with a desktop that hasn't
    /// answered yet. Returns where to send its answer.
    fn ask(
        preferences: &Entity<Preferences>,
        cx: &mut VisualTestContext,
    ) -> async_channel::Sender<Result<(), String>> {
        let (answer, asked) = async_channel::bounded(1);
        preferences.update(cx, |preferences, cx| {
            let bound = cx.background_spawn(async move {
                asked
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("no answer".to_owned()))
            });
            preferences.commit("ctrl-alt-space".into(), bound, cx);
        });
        cx.run_until_parked();
        answer
    }

    #[gpui::test]
    fn a_shortcut_taken_after_preferences_closed_is_saved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_calculator, preferences, cx) = opened(dir.path(), cx);
        let answer = ask(&preferences, cx);

        drop(preferences);
        cx.update(|_, _| {});
        cx.run_until_parked();
        let _sent = answer.try_send(Ok(()));
        cx.run_until_parked();

        let saved = SettingsFile::in_dir(dir.path()).load();
        assert_eq!(saved.hotkey.as_deref(), Some("ctrl-alt-space"));
    }

    #[gpui::test]
    fn nothing_else_is_recorded_while_the_desktop_asks(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_calculator, preferences, cx) = opened(dir.path(), cx);
        let _answer = ask(&preferences, cx);

        cx.update(|window, cx| {
            preferences.update(cx, |preferences, cx| {
                preferences.start_recording(window, cx);
            });
        });

        assert!(!preferences.read_with(cx, |preferences, _| preferences.recorder.is_recording()));
    }

    /// What pressing the chord `source` does to a recording.
    fn press(source: &'static str) -> Outcome {
        outcome(&Keystroke::parse(source).unwrap())
    }

    #[test]
    fn a_combination_with_a_modifier_becomes_the_shortcut() {
        assert_eq!(
            press("ctrl-alt-space"),
            Outcome::Take("ctrl-alt-space".into())
        );
        assert_eq!(press("ctrl-shift-k"), Outcome::Take("ctrl-shift-k".into()));
        assert_eq!(press("f5"), Outcome::Take("f5".into()));
    }

    #[test]
    fn escape_cancels_and_plain_keys_are_refused() {
        assert_eq!(press("escape"), Outcome::Cancel);
        assert_eq!(press("k"), Outcome::Refuse);
        assert_eq!(press("shift-k"), Outcome::Refuse);
    }

    #[test]
    fn a_key_no_global_shortcut_can_be_on_is_refused() {
        assert_eq!(press("ctrl-alt-é"), Outcome::Refuse);
        assert_eq!(press("ctrl-volumeup"), Outcome::Refuse);
    }

    #[gpui::test]
    fn the_keys_the_desktop_assigned_are_the_ones_shown(cx: &mut TestAppContext) {
        let asked = Hotkey::parse("ctrl-alt-space").unwrap();
        cx.update(|cx| asked.assigned("Meta+N".into(), cx));

        cx.update(|cx| {
            assert_eq!(shown("alt-ctrl-space", cx), "Meta+N");
            assert_eq!(shown("ctrl-alt-n", cx), describe("ctrl-alt-n"));
        });

        cx.update(|cx| asked.assigned(String::new(), cx));
        cx.update(|cx| assert_eq!(shown("ctrl-alt-space", cx), describe("ctrl-alt-space")));
    }

    #[test]
    fn a_shortcut_reads_as_the_platform_writes_it() {
        let shown = describe("ctrl-alt-space");
        if cfg!(target_os = "macos") {
            assert_eq!(shown, "⌃⌥Space");
        } else {
            assert_eq!(shown, "Ctrl+Alt+Space");
        }
    }
}
