//! Application menu definitions shared by the native menu bar
//! (`cx.set_menus`) and the in-window menu strip drawn by [`super::menubar`].

use gpui::{Action, Menu, MenuItem, actions};

actions!(
    app,
    [
        Quit,
        AddFolder,
        EditTags,
        SelectAll,
        RescanLibrary,
        Preferences,
        Undo,
        Redo,
        ToggleTheme,
        ToggleSidebar,
        PowerMenu,
        PlayPause,
        Play,
        Pause,
        ToggleShuffle,
        CycleRepeat,
        Stop,
        NextTrack,
        PreviousTrack,
        ManageLibraries,
        FolderLibraries,
        FixAlbumArtists,
        About
    ]
);

/// A command that can be triggered from a menu item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    AddFolder,
    EditTags,
    SelectAll,
    RescanLibrary,
    Quit,
    Undo,
    Redo,
    Preferences,
    ToggleTheme,
    ToggleSidebar,
    PowerMenu,
    PlayPause,
    ToggleShuffle,
    CycleRepeat,
    Stop,
    NextTrack,
    PreviousTrack,
    ManageLibraries,
    FolderLibraries,
    FixAlbumArtists,
    About,
}

impl Command {
    /// Shown beside the label.
    pub fn shortcut(self) -> &'static str {
        match self {
            Command::Quit => "Ctrl+Q",
            Command::RescanLibrary => "F5",
            Command::Undo => "Ctrl+Z",
            Command::Redo => "Ctrl+Shift+Z",
            Command::SelectAll => "Ctrl+A",
            Command::EditTags => "Alt+Enter",
            Command::Preferences => "Ctrl+,",
            Command::PowerMenu => "Ctrl+P",
            Command::PlayPause => "Space",
            _ => "",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Command::AddFolder => "Add Music Folder…",
            Command::EditTags => "Edit Tags…",
            Command::SelectAll => "Select All",
            Command::RescanLibrary => "Rescan Library",
            Command::Quit => "Quit",
            Command::Undo => "Undo",
            Command::Redo => "Redo",
            Command::Preferences => "Preferences…",
            Command::ToggleTheme => "Toggle Light / Dark Theme",
            Command::ToggleSidebar => "Toggle Sidebar",
            Command::PowerMenu => "Power Menu…",
            Command::PlayPause => "Play / Pause",
            Command::ToggleShuffle => "Shuffle",
            Command::CycleRepeat => "Repeat: Off / All / One",
            Command::Stop => "Stop",
            Command::NextTrack => "Next",
            Command::PreviousTrack => "Previous",
            Command::ManageLibraries => "Manage Libraries…",
            Command::FolderLibraries => "Folder Libraries…",
            Command::FixAlbumArtists => "Fix Missing Album Artists…",
            Command::About => "About Custom Music Player",
        }
    }

    /// Builds the typed gpui action for this command.
    pub fn boxed(self) -> Box<dyn Action> {
        match self {
            Command::AddFolder => Box::new(AddFolder),
            Command::EditTags => Box::new(EditTags),
            Command::SelectAll => Box::new(SelectAll),
            Command::RescanLibrary => Box::new(RescanLibrary),
            Command::Quit => Box::new(Quit),
            Command::Undo => Box::new(Undo),
            Command::Redo => Box::new(Redo),
            Command::Preferences => Box::new(Preferences),
            Command::ToggleTheme => Box::new(ToggleTheme),
            Command::ToggleSidebar => Box::new(ToggleSidebar),
            Command::PowerMenu => Box::new(PowerMenu),
            Command::PlayPause => Box::new(PlayPause),
            Command::ToggleShuffle => Box::new(ToggleShuffle),
            Command::CycleRepeat => Box::new(CycleRepeat),
            Command::Stop => Box::new(Stop),
            Command::NextTrack => Box::new(NextTrack),
            Command::PreviousTrack => Box::new(PreviousTrack),
            Command::ManageLibraries => Box::new(ManageLibraries),
            Command::FolderLibraries => Box::new(FolderLibraries),
            Command::FixAlbumArtists => Box::new(FixAlbumArtists),
            Command::About => Box::new(About),
        }
    }

    fn menu_item(self) -> MenuItem {
        match self {
            Command::AddFolder => MenuItem::action(self.label(), AddFolder),
            Command::EditTags => MenuItem::action(self.label(), EditTags),
            Command::SelectAll => MenuItem::action(self.label(), SelectAll),
            Command::RescanLibrary => MenuItem::action(self.label(), RescanLibrary),
            Command::Quit => MenuItem::action(self.label(), Quit),
            Command::Undo => MenuItem::action(self.label(), Undo),
            Command::Redo => MenuItem::action(self.label(), Redo),
            Command::Preferences => MenuItem::action(self.label(), Preferences),
            Command::ToggleTheme => MenuItem::action(self.label(), ToggleTheme),
            Command::ToggleSidebar => MenuItem::action(self.label(), ToggleSidebar),
            Command::PowerMenu => MenuItem::action(self.label(), PowerMenu),
            Command::PlayPause => MenuItem::action(self.label(), PlayPause),
            Command::ToggleShuffle => MenuItem::action(self.label(), ToggleShuffle),
            Command::CycleRepeat => MenuItem::action(self.label(), CycleRepeat),
            Command::Stop => MenuItem::action(self.label(), Stop),
            Command::NextTrack => MenuItem::action(self.label(), NextTrack),
            Command::PreviousTrack => MenuItem::action(self.label(), PreviousTrack),
            Command::ManageLibraries => MenuItem::action(self.label(), ManageLibraries),
            Command::FolderLibraries => MenuItem::action(self.label(), FolderLibraries),
            Command::FixAlbumArtists => MenuItem::action(self.label(), FixAlbumArtists),
            Command::About => MenuItem::action(self.label(), About),
        }
    }
}

/// One entry in a menu: either a separator or a command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Separator,
    Command(Command),
}

/// A top-level menu section.
#[derive(Clone, Debug)]
pub struct Section {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// The application's menu bar structure: File / Edit / View / Playback /
/// Library / Help.
pub fn sections() -> Vec<Section> {
    use Command::*;
    use Entry::{Command as Cmd, Separator};
    vec![
        Section {
            title: "File",
            entries: vec![Cmd(AddFolder), Cmd(RescanLibrary), Separator, Cmd(Quit)],
        },
        Section {
            title: "Edit",
            entries: vec![
                Cmd(Undo),
                Cmd(Redo),
                Separator,
                Cmd(SelectAll),
                Cmd(EditTags),
                Separator,
                Cmd(Preferences),
            ],
        },
        Section {
            title: "View",
            entries: vec![
                Cmd(ToggleTheme),
                Cmd(ToggleSidebar),
                Separator,
                Cmd(PowerMenu),
            ],
        },
        Section {
            title: "Playback",
            entries: vec![
                Cmd(PlayPause),
                Cmd(Stop),
                Cmd(NextTrack),
                Cmd(PreviousTrack),
                Separator,
                Cmd(ToggleShuffle),
                Cmd(CycleRepeat),
            ],
        },
        Section {
            title: "Library",
            entries: vec![
                Cmd(RescanLibrary),
                Cmd(FixAlbumArtists),
                Separator,
                Cmd(ManageLibraries),
                Cmd(FolderLibraries),
            ],
        },
        Section {
            title: "Help",
            entries: vec![Cmd(About)],
        },
    ]
}

/// Menu definitions for `cx.set_menus`.
pub fn gpui_menus() -> Vec<Menu> {
    sections()
        .into_iter()
        .map(|section| {
            let items = section.entries.into_iter().map(|entry| match entry {
                Entry::Separator => MenuItem::separator(),
                Entry::Command(cmd) => cmd.menu_item(),
            });
            Menu::new(section.title).items(items)
        })
        .collect()
}
