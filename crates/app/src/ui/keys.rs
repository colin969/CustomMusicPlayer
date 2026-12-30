//! Key bindings.

use gpui::{App, KeyBinding, actions};

use super::{menu, text_input as input};

actions!(
    dialog,
    [
        /// Enter: accept a dialog or an inline edit.
        Confirm,
        /// Escape: leave it.
        Dismiss,
        FocusNext,
        FocusPrevious
    ]
);

pub fn bind(cx: &mut App) {
    let text = Some("TextInput");
    let dialog = Some("Dialog");
    cx.bind_keys([
        KeyBinding::new("ctrl-q", menu::Quit, None),
        KeyBinding::new("f5", menu::RescanLibrary, None),
        KeyBinding::new("ctrl-,", menu::Preferences, None),
        KeyBinding::new("space", menu::PlayPause, Some("Player")),
        KeyBinding::new("ctrl-a", menu::SelectAll, Some("Player")),
        KeyBinding::new("alt-enter", menu::EditTags, Some("Player")),
        KeyBinding::new("enter", Confirm, dialog),
        KeyBinding::new("escape", Dismiss, dialog),
        KeyBinding::new("tab", FocusNext, dialog),
        KeyBinding::new("shift-tab", FocusPrevious, dialog),
        KeyBinding::new("backspace", input::Backspace, text),
        KeyBinding::new("shift-backspace", input::Backspace, text),
        KeyBinding::new("delete", input::Delete, text),
        KeyBinding::new("left", input::Left, text),
        KeyBinding::new("right", input::Right, text),
        KeyBinding::new("shift-left", input::SelectLeft, text),
        KeyBinding::new("shift-right", input::SelectRight, text),
        KeyBinding::new("home", input::Home, text),
        KeyBinding::new("end", input::End, text),
        KeyBinding::new("shift-home", input::SelectHome, text),
        KeyBinding::new("shift-end", input::SelectEnd, text),
        KeyBinding::new("space", input::Space, text),
        KeyBinding::new("shift-space", input::Space, text),
        KeyBinding::new("ctrl-a", input::SelectAll, text),
        KeyBinding::new("ctrl-c", input::Copy, text),
        KeyBinding::new("ctrl-x", input::Cut, text),
        KeyBinding::new("ctrl-v", input::Paste, text),
    ]);
}
