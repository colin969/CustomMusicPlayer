//! Key bindings.

use gpui::{App, KeyBinding, NoAction, actions};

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

actions!(
    track_list,
    [
        Up,
        Down,
        PageUp,
        PageDown,
        First,
        Last,
        ExtendUp,
        ExtendDown,
        ExtendPageUp,
        ExtendPageDown,
        ExtendFirst,
        ExtendLast,
        PlaySelected,
        RemoveSelected
    ]
);

pub fn bind(cx: &mut App) {
    let player = Some("Player");
    let text = Some("TextInput");
    let dialog = Some("Dialog");
    cx.bind_keys([
        KeyBinding::new("ctrl-q", menu::Quit, None),
        KeyBinding::new("f5", menu::RescanLibrary, None),
        KeyBinding::new("ctrl-,", menu::Preferences, None),
        KeyBinding::new("space", menu::PlayPause, player),
        KeyBinding::new("ctrl-a", menu::SelectAll, player),
        KeyBinding::new("alt-enter", menu::EditTags, player),
        KeyBinding::new("ctrl-p", menu::PowerMenu, player),
        KeyBinding::new("ctrl-z", menu::Undo, player),
        KeyBinding::new("ctrl-shift-z", menu::Redo, player),
        KeyBinding::new("ctrl-y", menu::Redo, player),
        KeyBinding::new("escape", Dismiss, player),
        KeyBinding::new("up", Up, player),
        KeyBinding::new("down", Down, player),
        KeyBinding::new("pageup", PageUp, player),
        KeyBinding::new("pagedown", PageDown, player),
        KeyBinding::new("home", First, player),
        KeyBinding::new("end", Last, player),
        KeyBinding::new("shift-up", ExtendUp, player),
        KeyBinding::new("shift-down", ExtendDown, player),
        KeyBinding::new("shift-pageup", ExtendPageUp, player),
        KeyBinding::new("shift-pagedown", ExtendPageDown, player),
        KeyBinding::new("shift-home", ExtendFirst, player),
        KeyBinding::new("shift-end", ExtendLast, player),
        KeyBinding::new("enter", PlaySelected, player),
        KeyBinding::new("delete", RemoveSelected, player),
        KeyBinding::new("enter", Confirm, dialog),
        KeyBinding::new("escape", Dismiss, dialog),
        KeyBinding::new("tab", FocusNext, dialog),
        KeyBinding::new("shift-tab", FocusPrevious, dialog),
        // Typing a playlist name must not reach the track list behind it.
        KeyBinding::new("ctrl-z", NoAction, text),
        KeyBinding::new("ctrl-shift-z", NoAction, text),
        KeyBinding::new("ctrl-y", NoAction, text),
        KeyBinding::new("up", NoAction, text),
        KeyBinding::new("down", NoAction, text),
        KeyBinding::new("pageup", NoAction, text),
        KeyBinding::new("pagedown", NoAction, text),
        KeyBinding::new("shift-up", NoAction, text),
        KeyBinding::new("shift-down", NoAction, text),
        KeyBinding::new("shift-pageup", NoAction, text),
        KeyBinding::new("shift-pagedown", NoAction, text),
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
