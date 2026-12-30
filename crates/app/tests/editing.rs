//! Headless tests of the tag editor, playlists and settings.

mod common;

use app::theme::Theme;
use app::ui::{Files, MENU_BAR_HEIGHT, SIDEBAR_WIDTH, STATUS_BAR_HEIGHT, TRANSPORT_HEIGHT, menu};
use common::{HEIGHT, Harness, seed_album};
use core::config::{Config, SavedState};
use core::db::TempDb;
use core::db::dao::{albums, libraries};
use core::metadata;
use core::playlists::PlaylistKind;
use core::queue::RepeatMode;
use gpui::Modifiers;
use std::path::Path;
use std::time::Duration;

const ROW: f32 = 22.0;
const X: f32 = 700.0;

/// Centre of track `ix` of the first album in the table.
fn track_y(ix: usize) -> f32 {
    MENU_BAR_HEIGHT + TRANSPORT_HEIGHT + (ROW + 2.0) + ROW + ROW * (ix as f32 + 0.5)
}

/// Centre of entry `ix` of a context menu opened at `y`.
fn entry_y(y: f32, ix: usize) -> f32 {
    y + 4.0 + ROW * (ix as f32 + 0.5)
}

/// Centre of field `ix` in the tag editor's Metadata tab.
fn field_y(ix: usize) -> f32 {
    31.0 + ROW * (ix as f32 + 0.5)
}

/// Centre of the "+" in the playlist header, for a sidebar with `playlists`
/// playlists and the four standard libraries plus "All".
fn add_playlist_y(playlists: usize) -> f32 {
    let art_top = HEIGHT - STATUS_BAR_HEIGHT - SIDEBAR_WIDTH - 1.0;
    let library_section = 1.0 + 22.0 + ROW * 5.0;
    art_top - library_section - ROW * playlists as f32 - 11.0
}

fn titles(ui: &Harness) -> Vec<String> {
    ui.read(|r| r.tracks().iter().map(|t| t.title.clone()).collect())
}

fn library() -> TempDb {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Alpha", "Aki", 3);
    seed_album(&db, "Beta", "Bo", 2);
    db
}

/// A window showing `count` real files.
fn with_files(count: u32) -> (Harness, std::path::PathBuf) {
    let db = TempDb::new().unwrap();
    let dir = common::real_files(&db, count);
    let ui = Harness::with_roots(db, Theme::light(), vec![dir.clone()]);
    assert_eq!(ui.read(|r| r.tracks().len()), count as usize);
    (ui, dir)
}

#[test]
fn ctrl_and_shift_click_select_several_tracks() {
    let mut ui = Harness::new(library(), Theme::light());
    let selected = |ui: &Harness| -> Vec<String> {
        ui.read(|r| r.selection().iter().map(|t| t.title.clone()).collect())
    };
    ui.click(X, track_y(0));
    ui.click_with(X, track_y(2), Modifiers::shift());
    assert_eq!(selected(&ui), ["Alpha 1", "Alpha 2", "Alpha 3"]);
    ui.click_with(X, track_y(1), Modifiers::control());
    assert_eq!(selected(&ui), ["Alpha 1", "Alpha 3"]);
    ui.click(X, track_y(1));
    assert_eq!(selected(&ui), ["Alpha 2"]);
    // The heading selects its album.
    ui.click(X, track_y(0) - ROW);
    assert_eq!(selected(&ui).len(), 3);
    ui.key("ctrl-a");
    assert_eq!(selected(&ui).len(), 5);
}

#[test]
fn editing_one_track_saves_it_to_the_file_and_the_table() {
    let (mut ui, dir) = with_files(3);
    ui.right_click(X, track_y(1));
    ui.screenshot("track-menu");
    ui.click(X + 30.0, entry_y(track_y(1), 1)); // Edit Tags…
    ui.enter_dialog();
    ui.screenshot("tag-editor");

    ui.click(300.0, field_y(1)); // Track Title
    ui.key("ctrl-a");
    ui.type_text("New Dawn 夜明け");
    // Space must type a space here, not start playback.
    assert!(ui.audio.files().is_empty());
    ui.key("enter");
    assert!(!ui.dialog_open(), "OK closes the editor");

    assert_eq!(titles(&ui), ["Song 1", "New Dawn 夜明け", "Song 3"]);
    let meta = metadata::read(&dir.join("2.flac")).unwrap();
    assert_eq!(meta.title, "New Dawn 夜明け");
    assert_eq!(meta.artists, ["Aki"]);
}

#[test]
fn editing_several_tracks_keeps_values_that_differ() {
    let (mut ui, dir) = with_files(3);
    ui.key("ctrl-a");
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.screenshot("tag-editor-mixed");
    ui.click(300.0, field_y(2)); // Album Title
    ui.key("ctrl-a");
    ui.type_text("Fresh");
    ui.click(300.0, field_y(8)); // Track Number, mixed: blank it for all
    ui.key("backspace");
    ui.key("enter");
    assert!(!ui.dialog_open());

    assert_eq!(titles(&ui), ["Song 1", "Song 2", "Song 3"]);
    for n in 1..=3 {
        let meta = metadata::read(&dir.join(format!("{n}.flac"))).unwrap();
        assert_eq!(meta.album, "Fresh");
        assert_eq!(meta.title, format!("Song {n}"));
        assert_eq!(meta.track_number, None);
    }
}

#[test]
fn the_editor_shows_and_saves_raw_text() {
    let db = TempDb::new().unwrap();
    let dir = common::real_files(&db, 1);
    let file = dir.join("1.flac");
    let tags = metadata::TagEdits {
        artists: Some("Aki ;Bo".into()),
        comment: Some("two\nlines".into()),
        ..Default::default()
    };
    metadata::write(&file, &tags).unwrap();
    let mut ui = Harness::with_roots(db, Theme::light(), vec![dir]);
    ui.key("ctrl-a");
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.screenshot("tag-editor-raw");
    ui.click(500.0, field_y(0)); // Artist Name
    ui.key("end");
    ui.type_text(";Cy ");
    ui.key("enter");
    assert!(!ui.dialog_open());

    let meta = metadata::read(&file).unwrap();
    assert_eq!(meta.raw.artists, "Aki ;Bo;Cy ");
    assert_eq!(meta.comment, "two\nlines");
    // The library still sees three artists.
    let conn = ui.db.db().lock();
    let artists: i64 = conn
        .query_row(
            "SELECT count(*) FROM track_artists WHERE role = 'artist'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(artists, 3);
}

#[test]
fn a_wrong_value_saves_nothing_and_keeps_the_editor_open() {
    let (mut ui, dir) = with_files(1);
    let before = std::fs::read(dir.join("1.flac")).unwrap();
    ui.key("ctrl-a");
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.click(300.0, field_y(1));
    ui.type_text("x");
    ui.click(300.0, field_y(3)); // Year
    ui.key("ctrl-a");
    ui.type_text("soon");
    ui.key("enter");
    assert!(ui.dialog_open());
    ui.screenshot("tag-editor-error");
    ui.key("escape");
    assert!(!ui.dialog_open());
    assert_eq!(std::fs::read(dir.join("1.flac")).unwrap(), before);
}

#[test]
fn the_editor_assigns_libraries_and_offsets() {
    let (mut ui, _) = with_files(2);
    ui.key("ctrl-a");
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.click(100.0, 15.0); // Details
    ui.screenshot("tag-editor-details");
    // Six lines of details, a caption, then ASMR.
    ui.click(60.0, 31.0 + ROW * 6.0 + 26.0 + ROW * 0.5);
    ui.click(170.0, 15.0); // ReplayGain
    ui.click(300.0, field_y(0));
    ui.type_text("-3.5");
    ui.screenshot("tag-editor-gain");
    ui.click(240.0, 15.0); // Artwork
    ui.screenshot("tag-editor-artwork");
    ui.key("enter");
    assert!(!ui.dialog_open());

    let conn = ui.db.db().lock();
    let album = ui.read(|r| r.tracks()[0].album_id).unwrap();
    let asmr = libraries::find_or_create(&conn, "ASMR").unwrap();
    assert!(albums::libraries_for(&conn, album).unwrap().contains(&asmr));
    let id = ui.read(|r| r.tracks()[0].id);
    let track = core::db::dao::tracks::find_by_id(&conn, id).unwrap();
    assert_eq!(track.unwrap().song_gain_db, Some(-3.5));
}

#[test]
fn playlists_are_created_named_reordered_and_deleted() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.key("ctrl-a");
    ui.right_click(X, track_y(0));
    ui.click(X + 30.0, entry_y(track_y(0), 2) + 7.0); // Add to New Playlist
    ui.type_text("Late Night");
    ui.key("enter");
    let playlist = ui.read(|r| r.playlists()[0].clone());
    assert_eq!(playlist.name, "Late Night");
    assert!(ui.audio.files().is_empty());

    let row = add_playlist_y(1) + ROW;
    ui.click(60.0, row);
    assert_eq!(titles(&ui).len(), 5);
    // Move the second track up.
    ui.right_click(X, track_y(1));
    ui.screenshot("playlist-menu");
    ui.click(X + 30.0, entry_y(track_y(1), 2) + 7.0);
    assert_eq!(titles(&ui)[..2], ["Alpha 2", "Alpha 1"]);
    // Playback stays within the playlist and its order.
    ui.double_click(X, track_y(0));
    ui.dispatch(menu::NextTrack);
    let playing = ui.read(|r| r.player().current().map(|t| t.title.clone()));
    assert_eq!(playing.as_deref(), Some("Alpha 1"));
    // Remove it.
    ui.right_click(X, track_y(0));
    ui.click(X + 30.0, entry_y(track_y(0), 4) + 7.0);
    assert_eq!(titles(&ui).len(), 4);
    ui.screenshot("playlist");

    ui.click(60.0, row); // back to the library
    assert_eq!(titles(&ui).len(), 5);

    ui.right_click(60.0, row);
    ui.click(90.0, entry_y(row, 1)); // Delete…
    ui.screenshot("playlist-delete");
    assert_eq!(ui.read(|r| r.playlists().len()), 1, "asks first");
    ui.click(90.0, entry_y(row, 1) + 7.0);
    assert_eq!(ui.read(|r| r.playlists().len()), 0);
}

#[test]
fn a_playlist_from_a_filter_follows_the_library() {
    let mut ui = Harness::new(library(), Theme::light());
    // First artist: Aki.
    ui.click(60.0, MENU_BAR_HEIGHT + TRANSPORT_HEIGHT + 22.0 + ROW * 1.5);
    assert_eq!(titles(&ui).len(), 3);
    let y = add_playlist_y(0);
    ui.click(SIDEBAR_WIDTH - 17.0, y);
    ui.screenshot("new-playlist-menu");
    ui.click(SIDEBAR_WIDTH, entry_y(y, 1));
    ui.key("escape"); // keep the suggested name
    let playlist = ui.read(|r| r.playlists()[0].clone());
    assert_eq!(playlist.kind, PlaylistKind::Dynamic);
    assert_eq!(playlist.name, "New playlist");

    ui.click(60.0, add_playlist_y(1) + ROW);
    assert_eq!(titles(&ui).len(), 3);
    seed_album(&ui.db, "Gamma", "Aki", 2);
    ui.update_root(|root, cx| root.library_changed(cx));
    assert_eq!(titles(&ui).len(), 5);
}

fn files(dir: &Path) -> Files {
    Files {
        config: dir.join("config.toml"),
        state: dir.join("state.json"),
        covers: dir.join("covers"),
    }
}

#[test]
fn settings_are_saved_and_folders_can_be_removed() {
    let db = TempDb::new().unwrap();
    let music = common::real_files(&db, 2);
    let saved = files(db.dir());
    let config_file = saved.config.clone();
    let mut ui = Harness::with_services(
        db,
        Theme::light(),
        Config::default(),
        SavedState::default(),
        Some(saved),
    );
    ui.screenshot("empty");
    assert_eq!(titles(&ui).len(), 0);
    ui.update_root(|root, cx| root.add_folders(vec![music.clone()], cx));
    assert_eq!(titles(&ui).len(), 2);

    ui.dispatch(menu::ToggleTheme);
    ui.key("ctrl-,");
    ui.enter_dialog();
    ui.screenshot("settings-dark");
    let config = Config::load(&config_file).unwrap();
    assert_eq!(config.library_roots.len(), 1);
    assert_eq!(config.theme, "dark");

    // Remove the folder: its tracks go, the files stay.
    ui.click(470.0, 32.0 + 14.0);
    assert_eq!(titles(&ui).len(), 0);
    assert!(music.join("1.flac").exists());
    assert!(Config::load(&config_file).unwrap().library_roots.is_empty());
}

#[test]
fn volume_modes_and_filter_come_back_after_a_restart() {
    let db = library();
    let saved = files(db.dir());
    let state_file = saved.state.clone();
    let config = Config {
        restore_filter: true,
        ..Default::default()
    };
    let mut ui = Harness::with_services(
        db,
        Theme::light(),
        config.clone(),
        SavedState::default(),
        Some(saved),
    );
    ui.click(60.0, MENU_BAR_HEIGHT + TRANSPORT_HEIGHT + 22.0 + ROW * 1.5);
    ui.dispatch(menu::ToggleShuffle);
    ui.dispatch(menu::CycleRepeat);
    ui.advance(Duration::from_millis(500));
    let state = SavedState::load(&state_file).unwrap();
    assert!(state.shuffle);
    assert_eq!(state.repeat, RepeatMode::All);
    assert!(state.filter.artist_id.is_some());

    let again = Harness::with_services(library(), Theme::light(), config, state.clone(), None);
    assert!(again.read(|r| r.player().shuffle()));
    assert_eq!(titles(&again).len(), 3);
    // By default the app starts with the whole library.
    let fresh = Harness::with_services(library(), Theme::light(), Config::default(), state, None);
    assert_eq!(titles(&fresh).len(), 5);
}
