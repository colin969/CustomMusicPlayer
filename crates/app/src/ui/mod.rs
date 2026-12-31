//! UI shell and storage helpers.
//!
//! [`RootView`] owns the application state shared by the whole window: the
//! library database, the active theme and the sidebar/search filter. Sibling
//! modules (`menubar`, `transport`, `sidebar`, `track_area`, `status_bar`) render the
//! components of the shell from the theme's tokens.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use core::album_artist;
use core::config::{Config, SavedState};
use core::db::Db;
use core::db::dao::libraries;
use core::edit::{self, LibraryEdits, Step, TrackEdit};
use core::engine::PlaybackState;
use core::player::{OpenOutput, Player};
use core::playlists::{self, Playlist, PlaylistKind};
use core::query::{self, FilterState, TrackRow};
use core::queue::RepeatMode;
use core::scan::ScanEvent;
use gpui::{
    AppContext, BorrowAppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    PathPromptOptions, Pixels, Point, Render, SharedString, Styled, Subscription, Window, div, px,
    rgb,
};
use mpris::Media;

use art::ArtCache;
use drag::{Band, Drag};
use popup::{Choice, Entry, Popup};
use slider::{SliderBounds, SliderKind};
use text_input::TextInput;
use track_area::{ArtSource, RowContext};
use transport::Transport;

use crate::theme::Theme;

mod about;
mod album_artists;
pub mod art;
mod artist_names;
mod drag;
mod folder_libraries;
mod gain;
pub mod keys;
pub mod menu;
mod menubar;
mod popup;
mod power;
pub mod settings;
mod sidebar;
mod slider;
mod status_bar;
pub mod tag_editor;
pub mod text_input;
mod track_area;
mod track_libraries;
mod transport;
mod widgets;

pub use menubar::MENU_BAR_HEIGHT;
pub use sidebar::SIDEBAR_WIDTH;
pub use status_bar::STATUS_BAR_HEIGHT;
pub use transport::TRANSPORT_HEIGHT;

/// Default UI font family (bundled Noto Sans CJK JP OTFs).
pub const FONT_FAMILY: &str = "Noto Sans CJK JP";

/// Matches the desktop launcher, so that windows get its icon.
pub const APP_ID: &str = "custom-music-player";

/// Debug builds keep their own library and settings, so that trying things out
/// never touches the installed app's.
const APP_DIR_NAME: &str = if cfg!(debug_assertions) {
    "custom-music-player-dev"
} else {
    "custom-music-player"
};

/// `$XDG_CONFIG_HOME/custom-music-player` (default `~/.config/...`).
pub fn config_dir() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config").join(APP_DIR_NAME)
}

/// `$XDG_DATA_HOME/custom-music-player` (default `~/.local/share/...`).
pub fn data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", ".local/share").join(APP_DIR_NAME)
}

/// `$XDG_CACHE_HOME/custom-music-player` (default `~/.cache/...`).
pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache").join(APP_DIR_NAME)
}

fn xdg_dir(var: &str, home_fallback: &str) -> PathBuf {
    if let Some(value) = std::env::var_os(var).filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(home_fallback)
}

/// Opens (creating directories as needed) the library database at
/// `$XDG_DATA_HOME/custom-music-player/library.db`.
pub fn open_default_db() -> Result<Db, String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create data dir {}: {err}", dir.display()))?;
    let path = dir.join("library.db");
    Db::open(&path).map_err(|err| format!("failed to open {}: {err}", path.display()))
}

/// Loads a theme by name: a file in the `themes` config folder if there is
/// one, else the bundled theme (light unless it is called `dark`).
pub fn load_theme(name: &str) -> Theme {
    let file = config_dir().join("themes").join(format!("{name}.json"));
    match (Theme::from_json_file(&file), name) {
        (Ok(theme), _) => theme,
        (Err(_), "dark") => Theme::dark(),
        (Err(_), _) => Theme::light(),
    }
}

/// Where settings, state and small cover copies are saved.
pub struct Files {
    pub config: PathBuf,
    pub state: PathBuf,
    pub covers: PathBuf,
}

impl Files {
    pub fn default_location() -> Self {
        Self {
            config: config_dir().join("config.toml"),
            state: data_dir().join("state.json"),
            covers: cache_dir().join("covers"),
        }
    }
}

/// Tag edits that can be undone.
const MAX_UNDO: usize = 50;

/// How often the player is polled and changed state is saved.
const TICK: Duration = Duration::from_millis(250);

/// What the view needs from outside; tests pass fakes.
pub struct Services {
    pub config: Config,
    pub state: SavedState,
    /// `None` saves nothing.
    pub files: Option<Files>,
    /// A problem from startup to show in the status bar.
    pub notice: Option<String>,
    /// Opens the audio device, on first play.
    pub open_output: OpenOutput,
    /// Desktop media controls.
    pub media: Option<Media>,
}

/// What the table shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// The library, filtered.
    #[default]
    Library,
    /// What plays next.
    Queue,
    Playlist(i64),
}

/// The root window view: holds the database, theme and active filter.
pub struct RootView {
    db: Db,
    theme: Theme,
    filter: FilterState,
    tracks: Rc<Vec<TrackRow>>,
    total: Duration,
    /// Selected tracks.
    selected: Rc<HashSet<i64>>,
    /// The track clicked last: Shift extends the selection from here.
    anchor: Option<i64>,
    /// The other end of a Shift selection, which the keyboard moves.
    lead: Option<i64>,
    /// Source and filter the table shows, to notice when they change.
    shown: Option<(Source, FilterState)>,
    /// Revision of the queue the table shows, if it does.
    shown_queue: u64,
    dragging: Drag,
    /// Tracks being selected with the mouse.
    band: Option<Band>,
    undo_steps: Vec<Step>,
    redo_steps: Vec<Step>,
    undoing: bool,
    playlists: Vec<Playlist>,
    source: Source,
    /// Playlist being renamed in the sidebar.
    renaming: Option<Renaming>,
    naming_artist: Option<artist_names::Naming>,
    popup: Option<Popup>,
    /// Page of the power menu, while it is open.
    power: Option<power::Page>,
    /// Tracks whose libraries the context menu changes.
    tagging: track_libraries::Tagging,
    config: Config,
    files: Option<Files>,
    /// State last written to disk.
    saved: SavedState,
    sidebar_hidden: bool,
    scanning: Option<mpsc::Receiver<ScanEvent>>,
    /// Scan again when the running scan ends, because the folders changed.
    scan_again: bool,
    player: Player,
    media: Option<Media>,
    art: Entity<ArtCache>,
    focus: FocusHandle,
    seek_bounds: SliderBounds,
    volume_bounds: SliderBounds,
    gains: gain::Gains,
    /// Slider being dragged and its current value.
    drag: Option<(SliderKind, f32)>,
    track_table: track_area::TrackTable,
    sidebar: sidebar::Sidebar,
    status: SharedString,
    open_menu: Option<usize>,
}

struct Renaming {
    playlist: i64,
    input: Entity<TextInput>,
    _leave: Subscription,
}

impl RootView {
    /// Builds the view and scans the library roots in the background.
    pub fn new(
        db: Db,
        theme: Theme,
        services: Services,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Services {
            config,
            state,
            files,
            notice,
            open_output,
            media,
        } = services;
        cx.set_global(theme.clone());
        let art = cx.new(|cx| ArtCache::new(files.as_ref().map(|files| files.covers.clone()), cx));
        cx.observe(&art, |_, _, cx| cx.notify()).detach();
        // Actions only reach this view while something in it has focus.
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64);
        let mut player = Player::new(open_output, seed);
        player.set_volume(state.volume);
        player.set_repeat(state.repeat);
        player.set_shuffle(state.shuffle);
        player.set_gapless(config.playback.gapless_enabled);
        let filter = if config.restore_filter {
            state.filter.clone()
        } else {
            FilterState::default()
        };
        let mut view = Self {
            db,
            theme,
            filter,
            tracks: Rc::new(Vec::new()),
            total: Duration::ZERO,
            selected: Rc::default(),
            anchor: None,
            lead: None,
            shown: None,
            shown_queue: 0,
            dragging: Drag::default(),
            band: None,
            undo_steps: Vec::new(),
            redo_steps: Vec::new(),
            undoing: false,
            playlists: Vec::new(),
            source: match state.playlist {
                Some(id) if config.restore_filter => Source::Playlist(id),
                _ => Source::Library,
            },
            renaming: None,
            naming_artist: None,
            popup: None,
            power: None,
            tagging: Default::default(),
            config,
            files,
            saved: state,
            sidebar_hidden: false,
            scanning: None,
            scan_again: false,
            player,
            media,
            art,
            focus,
            seek_bounds: SliderBounds::default(),
            volume_bounds: SliderBounds::default(),
            gains: Default::default(),
            drag: None,
            track_table: track_area::TrackTable::new(),
            sidebar: sidebar::Sidebar::new(),
            status: "Ready".into(),
            open_menu: None,
        };
        view.load_playlists();
        if view.playlist().is_none() {
            view.source = Source::Library;
        }
        view.restore_queue();
        view.refresh_library();
        view.start_ticking(cx);
        view.follow_media(cx);
        if !view.config.library_roots.is_empty() {
            view.scan(cx);
        }
        if let Some(notice) = notice {
            view.status = notice.into();
        }
        view
    }

    /// Continues with the queue of the last run. If something was playing, it
    /// waits, paused at its start.
    fn restore_queue(&mut self) {
        let saved = &self.saved;
        let mut ids = saved.queue.clone();
        ids.extend(saved.current);
        if ids.is_empty() {
            return;
        }
        let mut tracks = match query::tracks_by_ids(&self.db, &ids) {
            Ok(tracks) => tracks,
            Err(err) => {
                self.status = format!("Query failed: {err}").into();
                return;
            }
        };
        let current = tracks.iter().find(|track| Some(track.id) == saved.current);
        let current = current.cloned();
        // Without those deleted since.
        let queued: HashSet<i64> = saved.queue.iter().copied().collect();
        tracks.retain(|track| queued.contains(&track.id));
        let left: HashSet<i64> = tracks.iter().map(|track| track.id).collect();
        let mut order = saved.queue.clone();
        order.retain(|id| left.contains(id));
        if !saved.shuffle {
            sort_like(&mut tracks, &order);
        } else if !saved.unshuffled.is_empty() {
            sort_like(&mut tracks, &saved.unshuffled);
        }
        self.player.restore(tracks, order, current);
    }

    /// Takes changes to the library over into the queue.
    fn refresh_queue(&mut self) {
        let mut ids: HashSet<i64> = self.player.queue().iter().copied().collect();
        ids.extend(self.player.current().map(|track| track.id));
        // Those in the table are up to date already.
        let mut tracks: Vec<TrackRow> = match self.source {
            Source::Queue => Vec::new(),
            _ => self
                .tracks
                .iter()
                .filter(|t| ids.remove(&t.id))
                .cloned()
                .collect(),
        };
        if !ids.is_empty() {
            let ids: Vec<i64> = ids.into_iter().collect();
            match query::tracks_by_ids(&self.db, &ids) {
                Ok(others) => tracks.extend(others),
                Err(err) => {
                    self.status = format!("Query failed: {err}").into();
                    return;
                }
            }
        }
        self.player.update(tracks);
        self.hear_gains();
    }

    /// Skips to a track in the queue. Elsewhere, replaces the queue with what
    /// the table shows and starts there.
    fn play_track(&mut self, id: i64, cx: &mut Context<Self>) {
        let tracks = self.tracks.clone();
        match self.source {
            Source::Queue => self.control(|player| player.skip_to(id), cx),
            _ => self.control(|player| player.play_all(tracks, Some(id)), cx),
        }
    }

    /// Replaces the queue with the selected tracks if there are several.
    /// Otherwise like [`Self::play_track`].
    fn play_selected(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.source == Source::Queue || self.selected.len() < 2 {
            return self.play_track(id, cx);
        }
        let tracks = Rc::new(self.selection());
        self.control(|player| player.play_all(tracks, None), cx);
    }

    /// Queues only the selected tracks, without interrupting what is playing.
    fn replace_queue(&mut self, cx: &mut Context<Self>) {
        let tracks = self.selection();
        self.status = match tracks.as_slice() {
            [track] => format!("The queue is now “{}”", track.title),
            _ => format!("The queue is now these {} tracks", tracks.len()),
        }
        .into();
        self.control(|player| player.replace(tracks), cx);
    }

    /// Play or play/pause button. With an empty queue it starts what the table
    /// shows, at the selected track.
    fn play_button(&mut self, command: impl FnOnce(&mut Player), cx: &mut Context<Self>) {
        if self.player.state() == PlaybackState::Stopped && self.player.queue().is_empty() {
            let (tracks, selected) = (self.tracks.clone(), self.anchor);
            self.control(|player| player.play_all(tracks, selected), cx);
        } else {
            self.control(command, cx);
        }
    }

    /// Adds the tracks to the end of the queue.
    fn add_to_queue(&mut self, ids: &[i64], cx: &mut Context<Self>) {
        let mut tracks = match query::tracks_by_ids(&self.db, ids) {
            Ok(tracks) => tracks,
            Err(err) => {
                self.status = format!("Query failed: {err}").into();
                return;
            }
        };
        sort_like(&mut tracks, ids);
        self.status = match tracks.as_slice() {
            [track] => format!("Added “{}” to the queue", track.title),
            _ => format!("Added {} tracks to the queue", tracks.len()),
        }
        .into();
        self.control(|player| player.add(tracks), cx);
    }

    /// Looks for albums that were split up by their album artists and offers to
    /// fix them. `added_since` limits it to new tracks and stays silent when
    /// there is nothing to do.
    fn check_album_artists(&mut self, added_since: Option<i64>, cx: &mut Context<Self>) {
        let db = self.db.clone();
        let search = cx
            .background_executor()
            .spawn(async move { album_artist::find(&db, added_since) });
        cx.spawn(async move |this, cx| {
            let result = search.await;
            this.update(cx, |view, cx| {
                match result {
                    Ok(found) if !found.is_empty() => {
                        let root = cx.weak_entity();
                        cx.defer(move |cx| album_artists::open(root, found, cx));
                    }
                    Ok(_) if added_since.is_some() => {}
                    Ok(_) => view.status = "No album is missing its album artist".into(),
                    Err(err) => view.status = format!("{err:#}").into(),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes the album artists to the files. Can be undone.
    fn set_album_artists(&mut self, edits: Vec<TrackEdit>, cx: &mut Context<Self>) {
        self.status = "Saving album artists…".into();
        cx.notify();
        let db = self.db.clone();
        let total = edits.len();
        let saving = cx
            .background_executor()
            .spawn(async move { edit::apply(&db, &edits, &LibraryEdits::default()) });
        cx.spawn(async move |this, cx| {
            let result = saving.await;
            this.update(cx, |view, cx| {
                view.status = match result {
                    Ok(outcome) => {
                        if let Some(step) = outcome.step {
                            view.can_undo(step);
                        }
                        let files = if total == 1 { "file" } else { "files" };
                        match outcome.errors.as_slice() {
                            [] => format!("Album artist saved to {total} {files}"),
                            [error, ..] => format!(
                                "{} of {total} {files} not saved: {error}",
                                outcome.errors.len()
                            ),
                        }
                    }
                    Err(err) => format!("Not saved: {err:#}"),
                }
                .into();
                view.library_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Scans the music folders in the background.
    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning.is_some() {
            self.scan_again = true;
            return;
        }
        let (progress, events) = mpsc::channel();
        self.scanning = Some(events);
        self.status = "Scanning…".into();
        cx.notify();
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis() as i64);
        let roots = self.config.library_roots.clone();
        let db = self.db.clone();
        let scan = cx
            .background_executor()
            .spawn(async move { core::scan::scan(&roots, &db, Some(&progress)) });
        cx.spawn(async move |this, cx| {
            let result = scan.await;
            this.update(cx, |view, cx| {
                view.scanning = None;
                match result {
                    Ok(stats) => {
                        if stats.added + stats.updated + stats.missing + stats.moved > 0 {
                            view.library_changed(cx);
                        }
                        if stats.added > 0 {
                            view.check_album_artists(Some(started), cx);
                        }
                        let mut status = format!(
                            "Scan complete: {} added, {} updated, {} unchanged, {} missing",
                            stats.added, stats.updated, stats.unchanged, stats.missing
                        );
                        if stats.moved > 0 {
                            status.push_str(&format!(", {} moved", stats.moved));
                        }
                        if stats.failed > 0 {
                            status.push_str(&format!(", {} unreadable", stats.failed));
                        }
                        view.status = status.into();
                    }
                    Err(err) => view.status = format!("Scan failed: {err}").into(),
                }
                if std::mem::take(&mut view.scan_again) {
                    view.scan(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Call after tracks, albums or libraries changed.
    pub fn library_changed(&mut self, cx: &mut Context<Self>) {
        self.art.update(cx, |art, cx| art.clear(cx));
        self.refresh_library();
        cx.notify();
    }

    fn refresh_library(&mut self) {
        self.refresh_library_submenu();
        if self.source == Source::Queue {
            self.refresh_queue();
            self.refresh_all();
            return;
        }
        self.refresh_all();
        // The artist or album may be gone, e.g. renamed in the tag editor.
        if self.source == Source::Library
            && self.tracks.is_empty()
            && (self.filter.artist_id.is_some() || self.filter.album_id.is_some())
        {
            self.filter.artist_id = None;
            self.filter.album_id = None;
            self.refresh_all();
        }
        self.refresh_queue();
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Changes and saves the settings.
    pub fn update_config(&mut self, change: impl FnOnce(&mut Config), cx: &mut Context<Self>) {
        change(&mut self.config);
        self.player
            .set_gapless(self.config.playback.gapless_enabled);
        if let Some(files) = &self.files
            && let Err(err) = self.config.save(&files.config)
        {
            self.status = format!("{err:#}").into();
        }
        cx.notify();
    }

    pub fn set_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        self.theme = load_theme(name);
        cx.set_global(self.theme.clone());
        self.update_config(|config| config.theme = name.into(), cx);
        cx.refresh_windows();
    }

    /// Asks for music folders to add.
    pub fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add music folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            this.update(cx, |view, cx| match picked {
                Ok(Ok(Some(folders))) => view.add_folders(folders, cx),
                Ok(Err(err)) => {
                    view.status = format!("Could not open a folder dialog: {err}").into();
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    pub fn add_folders(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.update_config(
            |config| {
                for folder in folders {
                    let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
                    if !config.library_roots.contains(&folder) {
                        config.library_roots.push(folder);
                    }
                }
            },
            cx,
        );
        self.scan(cx);
    }

    pub fn remove_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.update_config(
            |config| config.library_roots.retain(|root| root != folder),
            cx,
        );
        // Hides the folder's tracks.
        self.scan(cx);
    }

    /// Stops filtering by a library that was deleted.
    pub fn forget_library(&mut self, id: i64) {
        self.filter.library_ids.retain(|library| *library != id);
        self.filter
            .excluded_library_ids
            .retain(|library| *library != id);
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn filter(&self) -> &FilterState {
        &self.filter
    }

    pub fn tracks(&self) -> &[TrackRow] {
        &self.tracks
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    /// The track clicked last.
    pub fn selected(&self) -> Option<i64> {
        self.anchor
    }

    /// Selected tracks in the order shown.
    pub fn selection(&self) -> Vec<TrackRow> {
        self.tracks
            .iter()
            .filter(|track| self.selected.contains(&track.id))
            .cloned()
            .collect()
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn source(&self) -> Source {
        self.source
    }

    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    /// Regular upkeep: the player, scan progress and saving the state.
    fn start_ticking(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |view, cx| view.tick(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.player.state() == PlaybackState::Playing {
            self.control(|player| player.tick(), cx);
        }
        self.publish_media();
        let progress = self.scanning.as_ref().and_then(|events| {
            events.try_iter().fold(None, |latest, event| match event {
                ScanEvent::Progress { scanned, total, .. } => Some((scanned, total)),
                _ => latest,
            })
        });
        if let Some((scanned, total)) = progress {
            self.status = format!("Scanning… {scanned} of {total}").into();
            cx.notify();
        }
        let state = SavedState {
            volume: self.player.volume(),
            shuffle: self.player.shuffle(),
            repeat: self.player.repeat(),
            filter: self.filter.clone(),
            playlist: match self.source {
                Source::Playlist(id) => Some(id),
                _ => None,
            },
            current: self.player.current().map(|track| track.id),
            queue: self.player.queue().to_vec(),
            unshuffled: if self.player.shuffle() {
                self.player.unshuffled().collect()
            } else {
                Vec::new()
            },
        };
        if self.drag.is_none() && state != self.saved {
            self.saved = state.clone();
            if let Some(files) = &self.files {
                let path = files.state.clone();
                cx.background_executor()
                    .spawn(async move {
                        if let Err(err) = state.save(&path) {
                            eprintln!("{err:#}");
                        }
                    })
                    .detach();
            }
        }
    }

    /// Runs a player command, then shows its error, if any, and redraws.
    fn control(&mut self, command: impl FnOnce(&mut Player), cx: &mut Context<Self>) {
        command(&mut self.player);
        if let Some(error) = self.player.take_error() {
            self.status = format!("Playback: {error}").into();
        }
        if self.source == Source::Queue && self.player.revision() != self.shown_queue {
            self.refresh_tracks();
        }
        self.publish_media();
        cx.notify();
    }

    /// Carries out what the desktop's media controls ask for.
    fn follow_media(&self, cx: &mut Context<Self>) {
        let Some(commands) = self.media.as_ref().map(Media::commands) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Ok(command) = commands.recv().await {
                if this
                    .update(cx, |view, cx| view.media_command(command, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    fn media_command(&mut self, command: mpris::Command, cx: &mut Context<Self>) {
        use mpris::Command;
        match command {
            Command::Play => self.play_button(Player::play, cx),
            Command::PlayPause => self.play_button(Player::toggle, cx),
            Command::Pause => self.control(Player::pause, cx),
            Command::Stop => self.control(Player::stop, cx),
            Command::Next => self.control(Player::next, cx),
            Command::Previous => self.control(Player::previous, cx),
            Command::Seek(position) => self.control(|player| player.seek(position), cx),
            Command::Volume(volume) => self.control(|player| player.set_volume(volume), cx),
            Command::Shuffle(shuffle) => self.control(|player| player.set_shuffle(shuffle), cx),
            Command::Repeat(mode) => {
                let mode = match mode {
                    mpris::RepeatMode::Off => RepeatMode::Off,
                    mpris::RepeatMode::All => RepeatMode::All,
                    mpris::RepeatMode::One => RepeatMode::One,
                };
                self.control(|player| player.set_repeat(mode), cx)
            }
            Command::Quit => cx.quit(),
        }
    }

    fn publish_media(&mut self) {
        let Some(media) = &mut self.media else { return };
        let player = &self.player;
        let status = mpris::Status {
            state: match player.state() {
                PlaybackState::Stopped => mpris::PlaybackState::Stopped,
                PlaybackState::Playing => mpris::PlaybackState::Playing,
                PlaybackState::Paused => mpris::PlaybackState::Paused,
            },
            track: player.current().map(|track| mpris::Track {
                id: track.id,
                path: track.path.clone(),
                title: track.title.clone(),
                artist: track.artists.clone(),
                album: track.album_title.clone(),
                album_artist: track.album_artists.clone(),
                number: track.track_number,
                length: player.duration(),
            }),
            can_play: player.current().is_some()
                || !player.queue().is_empty()
                || !self.tracks.is_empty(),
            volume: player.volume(),
            shuffle: player.shuffle(),
            repeat: match player.repeat() {
                RepeatMode::Off => mpris::RepeatMode::Off,
                RepeatMode::All => mpris::RepeatMode::All,
                RepeatMode::One => mpris::RepeatMode::One,
            },
        };
        media.publish(status, player.elapsed());
    }

    fn click_track(&mut self, id: i64, modifiers: Modifiers, play: bool, cx: &mut Context<Self>) {
        let position = |id| self.tracks.iter().position(|track| track.id == id);
        let range = match (self.anchor.and_then(position), position(id)) {
            (Some(from), Some(to)) if modifiers.shift => Some(from.min(to)..=from.max(to)),
            _ => None,
        };
        if let Some(range) = range {
            self.selected = Rc::new(self.tracks[range].iter().map(|track| track.id).collect());
            self.lead = Some(id);
        } else {
            if modifiers.control {
                let selected = Rc::make_mut(&mut self.selected);
                if !selected.remove(&id) {
                    selected.insert(id);
                }
            } else {
                self.selected = Rc::new(HashSet::from([id]));
            }
            self.anchor = Some(id);
            self.lead = Some(id);
        }
        if play {
            self.play_track(id, cx);
        }
        cx.notify();
    }

    /// Selects the album whose heading is above track number `first`.
    fn click_group(&mut self, first: usize, cx: &mut Context<Self>) {
        let Some(album) = self.tracks.get(first).map(|track| track.album_id) else {
            return;
        };
        let group = self.tracks[first..]
            .iter()
            .take_while(|track| track.album_id == album);
        self.selected = Rc::new(group.map(|track| track.id).collect());
        self.anchor = Some(self.tracks[first].id);
        self.lead = self.anchor;
        cx.notify();
    }

    fn select_only(&mut self, id: i64) {
        self.selected = Rc::new(HashSet::from([id]));
        self.anchor = Some(id);
        self.lead = Some(id);
    }

    /// Moves the selection with the keyboard. `to` gets the current position
    /// and the last one; `extend` keeps the other end of the selection.
    fn move_selection(
        &mut self,
        to: impl Fn(usize, usize) -> usize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(last) = self.tracks.len().checked_sub(1) else {
            return;
        };
        let position = |id| self.tracks.iter().position(|track| track.id == id);
        let ix = match self.lead.and_then(position) {
            Some(lead) => to(lead, last).min(last),
            // Nothing selected yet: start at the top, or at the end for End.
            None if to(0, usize::MAX) == usize::MAX => last,
            None => 0,
        };
        let id = self.tracks[ix].id;
        match self.anchor.and_then(position).filter(|_| extend) {
            Some(from) => {
                let range = from.min(ix)..=from.max(ix);
                self.selected = Rc::new(self.tracks[range].iter().map(|t| t.id).collect());
                self.lead = Some(id);
            }
            None => self.select_only(id),
        }
        self.track_table.reveal(ix);
        cx.notify();
    }

    /// Removes the selected tracks from the queue or the open playlist and
    /// selects the one that takes their place.
    fn remove_selected(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        if self.selected.is_empty() || !self.can_arrange() {
            return Ok(());
        }
        let ids = self.selected_ids();
        // As shown before the removal.
        let tracks = self.tracks.clone();
        let removed = self.selected.clone();
        if self.source == Source::Queue {
            self.control(|player| player.remove(&ids), cx);
        } else if let Some(playlist) = self.manual_playlist() {
            for id in ids {
                playlists::remove_track(&self.db, playlist.id, id)?;
            }
        }
        let selected = |track: &&TrackRow| removed.contains(&track.id);
        let first = tracks.iter().position(|track| selected(&track));
        let (before, after) = tracks.split_at(first.unwrap_or(0));
        let next = after.iter().find(|track| !selected(track));
        if let Some(id) = next.or(before.last()).map(|track| track.id) {
            self.select_only(id);
        }
        Ok(())
    }

    fn add_to_playlist(&mut self, id: i64, tracks: &[i64]) {
        self.status = match playlists::add_tracks(&self.db, id, tracks) {
            Ok(()) => {
                let name = self.playlists.iter().find(|playlist| playlist.id == id);
                let name = name.map_or("", |playlist| &playlist.name);
                format!("Added to “{name}”").into()
            }
            Err(err) => format!("{err:#}").into(),
        };
    }

    /// Remembers a tag edit for undoing it.
    fn can_undo(&mut self, step: Step) {
        self.undo_steps.push(step);
        if self.undo_steps.len() > MAX_UNDO {
            self.undo_steps.remove(0);
        }
        self.redo_steps.clear();
    }

    /// Takes the last tag edit back, or with `redo` does it again.
    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.undoing {
            return;
        }
        let steps = if redo {
            &mut self.redo_steps
        } else {
            &mut self.undo_steps
        };
        let Some(step) = steps.pop() else {
            return;
        };
        self.undoing = true;
        self.status = if redo { "Redoing…" } else { "Undoing…" }.into();
        cx.notify();
        let db = self.db.clone();
        let work = cx
            .background_executor()
            .spawn(async move { edit::undo(&db, &step) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |view, cx| {
                view.undoing = false;
                view.status = match result {
                    Ok(outcome) => {
                        let count = outcome.step.as_ref().map_or(0, Step::track_count);
                        if let Some(step) = outcome.step {
                            if redo {
                                view.undo_steps.push(step);
                            } else {
                                view.redo_steps.push(step);
                            }
                        }
                        let done = if redo { "Redone" } else { "Undone" };
                        let tracks = if count == 1 { "track" } else { "tracks" };
                        match outcome.errors.as_slice() {
                            [] => format!("{done}: tag edit of {count} {tracks}"),
                            [error, ..] => format!(
                                "{done} for {count} {tracks}, {} skipped: {error}",
                                outcome.errors.len()
                            ),
                        }
                    }
                    Err(err) => format!("{err:#}"),
                }
                .into();
                view.library_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn enabled(&self, command: menu::Command) -> bool {
        match command {
            menu::Command::Undo => !self.undo_steps.is_empty() && !self.undoing,
            menu::Command::Redo => !self.redo_steps.is_empty() && !self.undoing,
            menu::Command::EditTags => !self.selected.is_empty(),
            menu::Command::RescanLibrary => !self.config.library_roots.is_empty(),
            _ => true,
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = Rc::new(self.tracks.iter().map(|track| track.id).collect());
        cx.notify();
    }

    fn edit_tags(&mut self, cx: &mut Context<Self>) {
        let tracks = self.selection();
        if tracks.is_empty() {
            self.status = "Select the tracks to edit first".into();
            cx.notify();
            return;
        }
        let root = cx.weak_entity();
        let db = self.db.clone();
        cx.defer(move |cx| tag_editor::open(root, db, &tracks, cx));
    }

    fn show_popup(&mut self, at: Point<Pixels>, entries: Vec<Entry>, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.popup = Some(Popup {
            at,
            entries,
            libraries_open: false,
        });
        cx.notify();
    }

    /// Context menu of the track table. Right-clicking outside the selection
    /// selects that track first.
    fn track_menu(&mut self, id: i64, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selected.contains(&id) {
            self.select_only(id);
        }
        let mut entries = vec![Entry::new("Play", Choice::Play(id))];
        if self.source != Source::Queue {
            entries.push(Entry::new("Add to Queue", Choice::AddToQueue));
            entries.push(Entry::new("Replace Queue", Choice::ReplaceQueue));
        }
        entries.push(Entry::new("Edit Tags…", Choice::EditTags));
        if !self.sidebar.libraries().is_empty() {
            entries.push(Entry::Libraries);
        }
        entries.push(Entry::Separator);
        let open = self.manual_playlist();
        if self.can_arrange() {
            let remove = match open {
                Some(playlist) => format!("Remove from “{}”", playlist.name),
                None => "Remove from Queue".into(),
            };
            entries.extend([
                Entry::new("Move Up", Choice::MoveUp),
                Entry::new("Move Down", Choice::MoveDown),
                Entry::new(remove, Choice::Remove),
                Entry::Separator,
            ]);
        }
        entries.push(Entry::new("Add to New Playlist", Choice::AddToNewPlaylist));
        let open = open.map(|playlist| playlist.id);
        for playlist in &self.playlists {
            if playlist.kind == PlaylistKind::Manual && Some(playlist.id) != open {
                entries.push(Entry::new(
                    format!("Add to “{}”", playlist.name),
                    Choice::AddToPlaylist(playlist.id),
                ));
            }
        }
        self.show_popup(at, entries, cx);
    }

    fn new_playlist_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let entries = vec![
            Entry::new("New Empty Playlist", Choice::NewPlaylist),
            Entry::new(
                "New Playlist from Current Filter",
                Choice::NewPlaylistFromFilter,
            ),
        ];
        self.show_popup(at, entries, cx);
    }

    fn playlist_menu(&mut self, id: i64, at: Point<Pixels>, cx: &mut Context<Self>) {
        let entries = vec![
            Entry::new("Rename", Choice::RenamePlaylist(id)),
            Entry::new("Delete…", Choice::AskDeletePlaylist(id)),
        ];
        self.show_popup(at, entries, cx);
    }

    /// Carries out a context menu entry.
    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.popup.take().map(|popup| popup.at).unwrap_or_default();
        cx.notify();
        let result = match choice {
            Choice::Play(id) => {
                self.play_selected(id, cx);
                Ok(())
            }
            Choice::AddToQueue => {
                self.add_to_queue(&self.selected_ids(), cx);
                Ok(())
            }
            Choice::ReplaceQueue => {
                self.replace_queue(cx);
                Ok(())
            }
            Choice::EditTags => {
                self.edit_tags(cx);
                Ok(())
            }
            Choice::AddToNewPlaylist => {
                let ids = self.selected_ids();
                playlists::create_manual(&self.db, "New playlist").and_then(|id| {
                    playlists::add_tracks(&self.db, id, &ids)?;
                    self.rename_playlist(id, window, cx);
                    Ok(())
                })
            }
            Choice::AddToPlaylist(id) => {
                self.add_to_playlist(id, &self.selected_ids());
                Ok(())
            }
            Choice::Remove => self.remove_selected(cx),
            Choice::MoveUp => self.move_selected(true, cx),
            Choice::MoveDown => self.move_selected(false, cx),
            Choice::NewPlaylist => playlists::create_manual(&self.db, "New playlist")
                .map(|id| self.rename_playlist(id, window, cx)),
            Choice::NewPlaylistFromFilter => {
                playlists::create_dynamic(&self.db, "New playlist", &self.filter)
                    .map(|id| self.rename_playlist(id, window, cx))
            }
            Choice::RenamePlaylist(id) => {
                self.rename_playlist(id, window, cx);
                Ok(())
            }
            Choice::EnglishName(id) => {
                self.name_artist(id, window, cx);
                Ok(())
            }
            Choice::AskDeletePlaylist(id) => {
                let name = self.playlists.iter().find(|playlist| playlist.id == id);
                let name = name.map_or("", |playlist| &playlist.name);
                let entries = vec![
                    Entry::Label(format!("Delete “{name}”? The files stay.").into()),
                    Entry::Separator,
                    Entry::new("Delete Playlist", Choice::DeletePlaylist(id)),
                    Entry::new("Cancel", Choice::Cancel),
                ];
                self.show_popup(at, entries, cx);
                return;
            }
            Choice::DeletePlaylist(id) => {
                if self.source == Source::Playlist(id) {
                    self.source = Source::Library;
                }
                playlists::delete(&self.db, id)
            }
            Choice::Cancel => Ok(()),
        };
        if let Err(err) = result {
            self.status = format!("{err:#}").into();
        }
        if !matches!(
            choice,
            Choice::Play(_)
                | Choice::AddToQueue
                | Choice::ReplaceQueue
                | Choice::EditTags
                | Choice::EnglishName(_)
                | Choice::Cancel
        ) {
            self.refresh_playlists();
        }
    }

    fn selected_ids(&self) -> Vec<i64> {
        self.selection().iter().map(|track| track.id).collect()
    }

    /// The open playlist.
    fn playlist(&self) -> Option<&Playlist> {
        let mut playlists = self.playlists.iter();
        playlists.find(|playlist| Source::Playlist(playlist.id) == self.source)
    }

    /// The open playlist, if its members can be changed by hand.
    fn manual_playlist(&self) -> Option<&Playlist> {
        self.playlist()
            .filter(|playlist| playlist.kind == PlaylistKind::Manual)
    }

    /// Whether the tracks shown can be reordered and removed. Those are
    /// listed one by one, not under their albums.
    fn can_arrange(&self) -> bool {
        self.source == Source::Queue || self.manual_playlist().is_some()
    }

    /// Gives the tracks shown a new order.
    fn arrange(&mut self, order: Vec<i64>, cx: &mut Context<Self>) -> anyhow::Result<()> {
        if self.source == Source::Queue {
            self.control(|player| player.reorder(order), cx);
        } else if let Some(playlist) = self.manual_playlist() {
            playlists::set_order(&self.db, playlist.id, &order)?;
        }
        Ok(())
    }

    /// Moves the selected tracks of the queue or open playlist by one place.
    fn move_selected(&mut self, up: bool, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let mut order: Vec<i64> = self.tracks.iter().map(|track| track.id).collect();
        if !up {
            order.reverse();
        }
        // Tracks already at the edge stay, and so do those stuck behind them.
        for ix in 1..order.len() {
            if self.selected.contains(&order[ix]) && !self.selected.contains(&order[ix - 1]) {
                order.swap(ix, ix - 1);
            }
        }
        if !up {
            order.reverse();
        }
        self.arrange(order, cx)
    }

    /// Shows a playlist or the queue, or the library again if that is already
    /// shown.
    fn toggle_source(&mut self, source: Source, cx: &mut Context<Self>) {
        self.source = if self.source == source {
            Source::Library
        } else {
            source
        };
        self.selected = Rc::default();
        self.anchor = None;
        self.lead = None;
        self.refresh_all();
        if self.source == Source::Queue
            && let Some(current) = self.player.current()
            && let Some(ix) = self.tracks.iter().position(|t| t.id == current.id)
        {
            self.track_table.reveal(ix);
        }
        cx.notify();
    }

    fn refresh_playlists(&mut self) {
        self.load_playlists();
        if self.source != Source::Library || self.tracks.is_empty() {
            self.refresh_tracks();
        }
    }

    fn load_playlists(&mut self) {
        match playlists::list(&self.db) {
            Ok(playlists) => self.playlists = playlists,
            Err(err) => self.status = format!("{err:#}").into(),
        }
    }

    /// Turns the playlist's sidebar row into a text field.
    fn rename_playlist(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.load_playlists();
        let Some(playlist) = self.playlists.iter().find(|playlist| playlist.id == id) else {
            return;
        };
        let name = playlist.name.clone();
        let input = cx.new(|cx| TextInput::new(name, cx));
        input.update(cx, |input, cx| input.focus_all(window, cx));
        let focus = input.focus_handle(cx);
        let leave = cx.on_blur(&focus, window, |view, window, cx| {
            view.finish_renaming(true, window, cx)
        });
        self.renaming = Some(Renaming {
            playlist: id,
            input,
            _leave: leave,
        });
    }

    fn finish_renaming(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let name = renaming.input.read(cx).text().trim().to_string();
        if save && !name.is_empty() {
            if let Err(err) = playlists::rename(&self.db, renaming.playlist, &name) {
                self.status = format!("{err:#}").into();
            }
            self.load_playlists();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn drag_slider(&mut self, kind: SliderKind, x: Pixels, cx: &mut Context<Self>) {
        let value = match kind {
            SliderKind::Seek => self.seek_bounds.value_at(x),
            SliderKind::Volume => self.volume_bounds.value_at(x),
            SliderKind::Gain(gain) => {
                self.drag_gain(gain, x);
                0.0
            }
        };
        self.drag = Some((kind, value));
        if kind == SliderKind::Volume {
            self.player.set_volume(value);
        }
        cx.notify();
    }

    /// Seeking happens on release: doing it for every move would stutter.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((SliderKind::Seek, value)) = self.drag.take() {
            self.control(|player| player.seek(player.duration().mul_f32(value)), cx);
        }
        self.end_gain_drag(cx);
        cx.notify();
    }

    /// The cover for the art panel: playing, else selected, else first track.
    fn panel_cover(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let track = self
            .player
            .current()
            .or_else(|| {
                let id = self.anchor?;
                self.tracks.iter().find(|track| track.id == id)
            })
            .or(self.tracks.first())?;
        let source = ArtSource::of(track);
        let pixels = (SIDEBAR_WIDTH * window.scale_factor()).ceil() as u32;
        self.art.update(cx, |art, cx| art.get(&source, pixels, cx))
    }

    /// Applies a change to the active filter, refreshes the track table and
    /// both facet lists, and notifies the window to re-render.
    pub fn apply_filter(&mut self, update: impl FnOnce(&mut FilterState), cx: &mut Context<Self>) {
        update(&mut self.filter);
        self.source = Source::Library;
        self.refresh_all();
        cx.notify();
    }

    fn refresh_all(&mut self) {
        self.load_playlists();
        self.refresh_tracks();
        self.refresh_facets();
    }

    fn refresh_tracks(&mut self) {
        let tracks = match (self.source, self.playlist()) {
            (Source::Queue, _) => {
                self.shown_queue = self.player.revision();
                Ok(self.player.queued_tracks())
            }
            (_, Some(playlist)) => playlists::tracks_of(&self.db, playlist).map(Rc::new),
            (_, None) => query::tracks(&self.db, &self.filter).map(Rc::new),
        };
        match tracks {
            Ok(tracks) => self.tracks = tracks,
            Err(err) => {
                self.tracks = Rc::new(Vec::new());
                self.status = format!("Query failed: {err}").into();
            }
        }
        let shown: HashSet<i64> = self.tracks.iter().map(|track| track.id).collect();
        if self.selected.iter().any(|id| !shown.contains(id)) {
            Rc::make_mut(&mut self.selected).retain(|id| shown.contains(id));
        }
        self.anchor = self.anchor.filter(|id| shown.contains(id));
        self.lead = self.lead.filter(|id| shown.contains(id));
        let showing = Some((self.source, self.filter.clone()));
        let same_view = showing == self.shown;
        let by_album = !self.can_arrange();
        self.track_table
            .set_tracks(&self.tracks, by_album, same_view);
        self.shown = showing;
        let total = self.tracks.iter().filter_map(|track| track.duration_ms);
        self.total = Duration::from_millis(total.map(|ms| ms.max(0) as u64).sum());
    }

    fn refresh_facets(&mut self) {
        let artist_total = if self.source == Source::Library && self.filter.artist_id.is_none() {
            self.tracks.len()
        } else {
            let mut filter = self.filter.clone();
            filter.artist_id = None;
            match query::count(&self.db, &filter) {
                Ok(count) => count,
                Err(err) => {
                    self.status = format!("Query failed: {err}").into();
                    0
                }
            }
        };
        let album_total = if self.source == Source::Library && self.filter.album_id.is_none() {
            self.tracks.len()
        } else {
            let mut filter = self.filter.clone();
            filter.album_id = None;
            match query::count(&self.db, &filter) {
                Ok(count) => count,
                Err(err) => {
                    self.status = format!("Query failed: {err}").into();
                    0
                }
            }
        };
        let artists = match query::artists(&self.db, &self.filter) {
            Ok(artists) => artists,
            Err(err) => {
                self.status = format!("Facet query failed: {err}").into();
                Vec::new()
            }
        };
        let albums = match query::albums(&self.db, &self.filter) {
            Ok(albums) => albums,
            Err(err) => {
                self.status = format!("Facet query failed: {err}").into();
                Vec::new()
            }
        };
        match libraries::list(&self.db.lock()) {
            Ok(libraries) => self.sidebar.set_libraries(libraries),
            Err(err) => self.status = format!("Library query failed: {err}").into(),
        }
        self.sidebar
            .set_facets(artists, artist_total, albums, album_total);
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let duration = self.player.duration();
        let mut elapsed = self.player.elapsed().min(duration);
        if let Some((SliderKind::Seek, value)) = self.drag {
            elapsed = duration.mul_f32(value);
        }
        let transport = Transport {
            state: self.player.state(),
            shuffle: self.player.shuffle(),
            repeat: self.player.repeat(),
            position: (!duration.is_zero()).then(|| elapsed.as_secs_f32() / duration.as_secs_f32()),
        };
        let cover = self.panel_cover(window, cx);
        let rows = RowContext {
            theme: theme.clone(),
            root: cx.weak_entity(),
            art: self.art.clone(),
            selected: self.selected.clone(),
            playing: self.player.current().map(|track| track.id),
            reorder: self.can_arrange(),
            drop_line: self.dragging.line.filter(|_| cx.has_active_drag()),
        };
        let status = status_bar::Status {
            item_count: self.tracks.len(),
            total: self.total,
            state: self.player.state(),
            track: self.player.current(),
            elapsed,
            message: self.status.clone(),
            volume: self.player.volume(),
            volume_db: self.player.volume_db(),
        };

        let sidebar = (!self.sidebar_hidden).then(|| {
            let playlists = sidebar::Playlists {
                list: &self.playlists,
                open: self.source,
                queued: self.player.queue().len(),
                renaming: self
                    .renaming
                    .as_ref()
                    .map(|renaming| (renaming.playlist, renaming.input.clone())),
                drop_line: self.dragging.playlist.filter(|_| cx.has_active_drag()),
            };
            self.sidebar
                .render(
                    &theme,
                    &self.filter,
                    playlists,
                    self.naming_artist.as_ref(),
                    cover,
                    cx,
                )
                .into_any_element()
        });
        let empty = if self.source == Source::Queue {
            "The queue is empty. Play something, or right-click tracks and choose Add to Queue"
        } else if self.source != Source::Library {
            "This playlist is empty"
        } else if self.scanning.is_some() {
            "Scanning…"
        } else if self.config.library_roots.is_empty() {
            "No music yet. Choose File > Add Music Folder…"
        } else {
            "No tracks to show"
        };

        let mut root =
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .bg(rgb(theme.chrome_bg.value()))
                .text_color(rgb(theme.text.value()))
                .font_family(FONT_FAMILY)
                .text_size(px(theme.base_font_size))
                // The power menu takes every key while it is open.
                .key_context(if self.power.is_some() {
                    "PowerMenu"
                } else {
                    "Player"
                })
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                    view.power_key(&event.keystroke, cx)
                }))
                .on_action(cx.listener(|view, _: &menu::PowerMenu, window, cx| {
                    view.open_power_menu(power::Page::Root, window, cx)
                }))
                .track_focus(&self.focus)
                .on_action(cx.listener(|view, _: &menu::AddFolder, _, cx| view.pick_folder(cx)))
                .on_action(cx.listener(|view, _: &menu::RescanLibrary, _, cx| {
                    if view.config.library_roots.is_empty() {
                        view.status = "Add a music folder first".into();
                        cx.notify();
                    } else {
                        view.scan(cx);
                    }
                }))
                .on_action(cx.listener(|view, _: &menu::EditTags, _, cx| view.edit_tags(cx)))
                .on_action(cx.listener(|view, _: &menu::Undo, _, cx| view.undo(false, cx)))
                .on_action(cx.listener(|view, _: &menu::Redo, _, cx| view.undo(true, cx)))
                .on_action(cx.listener(|_, _: &menu::About, _, cx| cx.defer(about::open)))
                .on_action(cx.listener(|view, _: &keys::Dismiss, window, cx| {
                    cx.stop_active_drag(window);
                    view.cancel_band();
                    view.open_menu = None;
                    view.popup = None;
                    cx.notify();
                }))
                .on_action(cx.listener(|view, _: &keys::PlaySelected, _, cx| {
                    if let Some(id) = view.lead {
                        view.play_selected(id, cx)
                    }
                }))
                .on_action(cx.listener(|view, _: &keys::RemoveSelected, _, cx| {
                    if let Err(err) = view.remove_selected(cx) {
                        view.status = format!("{err:#}").into();
                    }
                    view.refresh_playlists();
                    cx.notify();
                }))
                .on_action(cx.listener(|view, _: &keys::Up, _, cx| {
                    view.move_selection(|ix, _| ix.saturating_sub(1), false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendUp, _, cx| {
                    view.move_selection(|ix, _| ix.saturating_sub(1), true, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::Down, _, cx| {
                    view.move_selection(|ix, _| ix + 1, false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendDown, _, cx| {
                    view.move_selection(|ix, _| ix + 1, true, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::PageUp, _, cx| {
                    let page = view.track_table.page();
                    view.move_selection(move |ix, _| ix.saturating_sub(page), false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendPageUp, _, cx| {
                    let page = view.track_table.page();
                    view.move_selection(move |ix, _| ix.saturating_sub(page), true, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::PageDown, _, cx| {
                    let page = view.track_table.page();
                    view.move_selection(move |ix, _| ix + page, false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendPageDown, _, cx| {
                    let page = view.track_table.page();
                    view.move_selection(move |ix, _| ix + page, true, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::First, _, cx| {
                    view.move_selection(|_, _| 0, false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendFirst, _, cx| {
                    view.move_selection(|_, _| 0, true, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::Last, _, cx| {
                    view.move_selection(|_, last| last, false, cx)
                }))
                .on_action(cx.listener(|view, _: &keys::ExtendLast, _, cx| {
                    view.move_selection(|_, last| last, true, cx)
                }))
                .on_action(cx.listener(|view, _: &menu::SelectAll, _, cx| view.select_all(cx)))
                .on_action(cx.listener(|_, _: &menu::Preferences, _, cx| open_settings(cx)))
                .on_action(cx.listener(|_, _: &menu::ManageLibraries, _, cx| open_settings(cx)))
                .on_action(cx.listener(|_, _: &menu::FolderLibraries, _, cx| {
                    let root = cx.entity();
                    cx.defer(move |cx| folder_libraries::open(root, None, cx));
                }))
                .on_action(cx.listener(|view, _: &menu::FixAlbumArtists, _, cx| {
                    view.check_album_artists(None, cx)
                }))
                .on_action(cx.listener(|view, _: &menu::ToggleTheme, _, cx| {
                    let other = if view.config.theme == "dark" {
                        "light"
                    } else {
                        "dark"
                    };
                    view.set_theme(other, cx)
                }))
                .on_action(cx.listener(|view, _: &menu::ToggleSidebar, _, cx| {
                    view.sidebar_hidden = !view.sidebar_hidden;
                    cx.notify();
                }))
                .on_action(cx.listener(|view, _: &menu::PlayPause, _, cx| {
                    view.play_button(Player::toggle, cx)
                }))
                .on_action(
                    cx.listener(|view, _: &menu::Play, _, cx| view.play_button(Player::play, cx)),
                )
                .on_action(cx.listener(|view, _: &menu::Pause, _, cx| {
                    // Like the hardware button: a second press resumes.
                    if view.player.state() != PlaybackState::Stopped {
                        view.control(Player::toggle, cx)
                    }
                }))
                .on_action(
                    cx.listener(|view, _: &menu::Stop, _, cx| view.control(Player::stop, cx)),
                )
                .on_action(
                    cx.listener(|view, _: &menu::NextTrack, _, cx| view.control(Player::next, cx)),
                )
                .on_action(cx.listener(|view, _: &menu::PreviousTrack, _, cx| {
                    view.control(Player::previous, cx)
                }))
                .on_action(cx.listener(|view, _: &menu::ToggleShuffle, _, cx| {
                    view.control(|player| player.set_shuffle(!player.shuffle()), cx)
                }))
                .on_action(cx.listener(|view, _: &menu::CycleRepeat, _, cx| {
                    view.control(
                        |player| {
                            player.set_repeat(match player.repeat() {
                                RepeatMode::Off => RepeatMode::All,
                                RepeatMode::All => RepeatMode::One,
                                RepeatMode::One => RepeatMode::Off,
                            })
                        },
                        cx,
                    )
                }))
                .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                    if let Some((kind, _)) = view.drag {
                        if event.dragging() {
                            view.drag_slider(kind, event.position.x, cx);
                        } else {
                            // Released outside the window.
                            view.end_drag(cx);
                        }
                    }
                    if event.dragging() {
                        view.drag_band(event.position, cx);
                    } else {
                        view.band = None;
                    }
                }))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|view, _: &MouseUpEvent, _, cx| {
                        if view.drag.is_some() {
                            view.end_drag(cx);
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, _: &MouseUpEvent, _, cx| {
                        if view.drag.is_some() {
                            view.end_drag(cx);
                        }
                        view.band = None;
                    }),
                )
                .child(menubar::render(&theme, self.open_menu, cx))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.0))
                        .children(sidebar)
                        .child(self.track_table.render(rows, empty)),
                )
                .child(transport::render(&theme, &transport, &self.seek_bounds, cx))
                .child(status_bar::render(
                    &theme,
                    status,
                    &self.volume_bounds,
                    &self.gains,
                    cx,
                ));

        if let Some(menu_ix) = self.open_menu {
            root = root
                .child(menubar::render_backdrop(cx))
                .child(menubar::render_dropdown(
                    &theme,
                    menu_ix,
                    |command| self.enabled(command),
                    cx,
                ));
        }

        if let Some(popup) = &self.popup {
            root = root
                .child(menubar::render_backdrop(cx))
                .child(popup::render(&theme, popup, window, cx));
            if popup.libraries_open {
                let libraries = self.sidebar.libraries();
                root = root.child(
                    popup::render_libraries(&theme, popup, libraries, &self.tagging, window, cx)
                        .into_any_element(),
                );
            }
        }

        if let Some(page) = self.power {
            let libraries = self.sidebar.libraries();
            let menu =
                power::render(&theme, page, libraries, &self.filter, window, cx).into_any_element();
            root = root.child(menubar::render_backdrop(cx)).child(menu);
        }

        root
    }
}

/// Puts the tracks in the order of `ids`.
fn sort_like(tracks: &mut [TrackRow], ids: &[i64]) {
    let position: HashMap<i64, usize> = ids.iter().copied().zip(0..).collect();
    tracks.sort_by_key(|track| position.get(&track.id).copied());
}

fn open_settings(cx: &mut Context<RootView>) {
    let root = cx.entity();
    cx.defer(move |cx| settings::open(root, cx));
}
