//! The global shortcut on macOS: registered with the system through
//! `RegisterEventHotKey`, which `global-hotkey` wraps and which needs no
//! Accessibility permission. The system hands presses to the main thread's
//! event loop, so the binding is made there and lives in the app's state.
//!
//! `global-hotkey` takes one event handler per process and ignores every
//! later one, so the handler is installed once. It tells no shortcuts apart:
//! the one registered is the only one that can fire.

use std::sync::Once;

use async_channel::Sender;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{App, Task};

use super::Hotkey;
use crate::system::Event;

/// The shortcut, registered for as long as this lives: dropping the manager
/// unregisters it.
pub(in crate::system) struct Binding {
    manager: GlobalHotKeyManager,
    hotkey: HotKey,
}

impl std::fmt::Debug for Binding {
    /// Writes only the type's name. Takes the formatter and returns what
    /// writing to it gave.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Binding")
    }
}

impl Binding {
    /// Registers `hotkey` in place of `previous` and sends [`Event::Toggle`]
    /// to `events` on every press. Returns what is bound afterwards, the new
    /// shortcut or, when the system refuses it (another app holds the keys,
    /// say), `previous`, if there was one; and whether the system took the new one,
    /// with why not. A refusal is logged.
    pub(in crate::system) fn bind(
        hotkey: Hotkey,
        previous: Option<Self>,
        events: Sender<Event>,
        _cx: &App,
    ) -> (Option<Self>, Task<Result<(), String>>) {
        listen(events);
        let (bound, outcome) = Self::registered(hotkey, previous);
        if let Err(reason) = &outcome {
            tracing::warn!(%reason, keys = hotkey.keystroke(), "couldn't register the global shortcut");
        }
        (bound, Task::ready(outcome))
    }

    /// Registers `hotkey` in place of `previous`. Returns what is bound
    /// afterwards and whether the system took `hotkey`, with why not.
    fn registered(hotkey: Hotkey, previous: Option<Self>) -> (Option<Self>, Result<(), String>) {
        let wanted = match system_hotkey(hotkey) {
            Ok(wanted) => wanted,
            Err(reason) => return (previous, Err(reason)),
        };
        if previous.as_ref().is_some_and(|held| held.hotkey == wanted) {
            return (previous, Ok(()));
        }
        let registered = match previous {
            Some(held) => held.replaced_by(wanted),
            None => Self::first(wanted).map_err(|reason| (reason, None)),
        };
        match registered {
            Ok(binding) => {
                tracing::info!(keys = hotkey.keystroke(), "registered the global shortcut");
                (Some(binding), Ok(()))
            }
            Err((reason, kept)) => (kept, Err(reason)),
        }
    }

    /// Starts watching for hotkeys and registers `wanted`. Returns the
    /// binding.
    ///
    /// # Errors
    ///
    /// Why the system wouldn't watch or register, in words.
    fn first(wanted: HotKey) -> Result<Self, String> {
        let manager = GlobalHotKeyManager::new()
            .map_err(|error| format!("the system refused to watch for hotkeys ({error})"))?;
        register(&manager, wanted)?;
        Ok(Self {
            manager,
            hotkey: wanted,
        })
    }

    /// Registers `wanted` and then lets this binding's own shortcut go.
    /// Returns the new binding.
    ///
    /// # Errors
    ///
    /// Why the system refused `wanted`, with this binding, unchanged.
    fn replaced_by(self, wanted: HotKey) -> Result<Self, (String, Option<Self>)> {
        if let Err(reason) = register(&self.manager, wanted) {
            return Err((reason, Some(self)));
        }
        if let Err(error) = self.manager.unregister(self.hotkey) {
            tracing::debug!(%error, "couldn't unregister the global shortcut");
        }
        Ok(Self {
            hotkey: wanted,
            ..self
        })
    }
}

/// Sends [`Event::Toggle`] to `events` on every press of a registered
/// hotkey. Only the first call installs the handler: the library keeps the
/// first one it gets, and `events` is the app's one channel. An app that is
/// quitting has closed it.
fn listen(events: Sender<Event>) {
    static LISTENING: Once = Once::new();
    LISTENING.call_once(|| {
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state() == HotKeyState::Pressed {
                let _gone = events.try_send(Event::Toggle);
            }
        }));
    });
}

/// Registers `hotkey` with `manager`.
///
/// # Errors
///
/// The system's refusal, in words.
fn register(manager: &GlobalHotKeyManager, hotkey: HotKey) -> Result<(), String> {
    manager.register(hotkey).map_err(|error| refusal(&error))
}

/// Why the system refused a shortcut with `error`, in words: another app is
/// blamed only when the system says the keys are taken.
fn refusal(error: &global_hotkey::Error) -> String {
    let why = if matches!(error, global_hotkey::Error::AlreadyRegistered(_)) {
        "another app holds the keys"
    } else {
        "the system refused the keys"
    };
    format!("{why} ({error})")
}

/// `hotkey` as the system registers it.
///
/// # Errors
///
/// When macOS has no such key.
fn system_hotkey(hotkey: Hotkey) -> Result<HotKey, String> {
    let code = hotkey
        .key
        .code()
        .parse::<Code>()
        .map_err(|_| format!("macOS has no key {}", hotkey.key.code()))?;
    let mut modifiers = Modifiers::empty();
    for (held, modifier) in [
        (hotkey.modifiers.control, Modifiers::CONTROL),
        (hotkey.modifiers.alt, Modifiers::ALT),
        (hotkey.modifiers.shift, Modifiers::SHIFT),
        (hotkey.modifiers.platform, Modifiers::META),
    ] {
        if held {
            modifiers |= modifier;
        }
    }
    Ok(HotKey::new(Some(modifiers), code))
}

#[cfg(test)]
mod tests {
    use global_hotkey::Error;

    use super::*;

    #[test]
    fn only_taken_keys_are_blamed_on_another_app() {
        let taken = Error::AlreadyRegistered(HotKey::new(None, Code::KeyA));
        assert!(refusal(&taken).starts_with("another app holds the keys ("));

        let failed = Error::FailedToRegister("OSStatus -50".to_owned());
        let said = refusal(&failed);
        assert!(said.starts_with("the system refused the keys ("), "{said}");
        assert!(said.contains("OSStatus -50"), "{said}");
    }
}
