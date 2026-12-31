//! Headless tests of the tag editor, playlists and settings.

mod common;

use app::theme::Theme;
use app::ui::{
    Files, MENU_BAR_HEIGHT, SIDEBAR_WIDTH, STATUS_BAR_HEIGHT, Source, TRANSPORT_HEIGHT, menu,
};
use common::{HEIGHT, Harness, WIDTH, seed_album};
use core::config::{Config, SavedState};
use core::db::TempDb;
use core::db::dao::{libraries, tracks};
use core::engine::PlaybackState;
use core::folders::FolderLibraries;
use core::metadata;
use core::playlists::{self, PlaylistKind};
use core::query::{self, Sort, SortKey};
use core::queue::RepeatMode;
use gpui::Modifiers;
use std::path::Path;
use std::time::Duration;

const ROW: f32 = 22.0;
const X: f32 = 700.0;

/// Centre of track `ix` of the first album in the table.
fn track_y(ix: usize) -> f32 {
    MENU_BAR_HEIGHT + (ROW + 2.0) + ROW + ROW * (ix as f32 + 0.5)
}

/// Centre of track `ix` in the queue or a manual playlist, which have no album
/// headings.
fn flat_y(ix: usize) -> f32 {
    track_y(ix) - ROW
}

/// Centre of entry `ix` of a context menu opened at `y`.
fn entry_y(y: f32, ix: usize) -> f32 {
    y + 4.0 + ROW * (ix as f32 + 0.5)
}

/// Centre of field `ix` in the tag editor's Metadata tab.
fn field_y(ix: usize) -> f32 {
    31.0 + ROW * (ix as f32 + 0.5)
}

/// Centre of the "+" in the playlist header, for a sidebar with the queue,
/// `playlists` playlists and the library filter below them.
fn add_playlist_y(playlists: usize) -> f32 {
    let art_top = HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT - SIDEBAR_WIDTH - 1.0;
    let library_section = 1.0 + ROW;
    art_top - library_section - ROW * (playlists as f32 + 1.0) - 11.0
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
    ui.click(X + 30.0, entry_y(track_y(1), 3)); // Edit Tags…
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
    let asmr = libraries::find_or_create(&conn, "ASMR").unwrap();
    for track in ui.read(|r| r.tracks().to_vec()) {
        let ids = core::db::dao::tracks::libraries_for(&conn, track.id).unwrap();
        assert!(ids.contains(&asmr));
    }
    let id = ui.read(|r| r.tracks()[0].id);
    let track = core::db::dao::tracks::find_by_id(&conn, id).unwrap();
    assert_eq!(track.unwrap().song_gain_db, Some(-3.5));
}

#[test]
fn playlists_are_created_named_reordered_and_deleted() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.key("ctrl-a");
    ui.right_click(X, track_y(0));
    ui.click(X + 30.0, entry_y(track_y(0), 5) + 7.0); // Add to New Playlist
    ui.type_text("Late Night");
    ui.key("enter");
    let playlist = ui.read(|r| r.playlists()[0].clone());
    assert_eq!(playlist.name, "Late Night");
    assert!(ui.audio.files().is_empty());

    let row = playlist_y(0, 1);
    ui.click(60.0, row);
    assert_eq!(titles(&ui).len(), 5);
    // Move the second track up.
    ui.right_click(X, flat_y(1));
    ui.screenshot("playlist-menu");
    ui.click(X + 30.0, entry_y(flat_y(1), 5) + 7.0);
    assert_eq!(titles(&ui)[..2], ["Alpha 2", "Alpha 1"]);
    // Playback stays within the playlist and its order.
    ui.double_click(X, flat_y(0));
    ui.dispatch(menu::NextTrack);
    let playing = ui.read(|r| r.player().current().map(|t| t.title.clone()));
    assert_eq!(playing.as_deref(), Some("Alpha 1"));
    // Remove it.
    ui.right_click(X, flat_y(0));
    ui.click(X + 30.0, entry_y(flat_y(0), 7) + 7.0);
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
    ui.click(60.0, MENU_BAR_HEIGHT + 22.0 + ROW * 1.5);
    assert_eq!(titles(&ui).len(), 3);
    let y = add_playlist_y(0);
    ui.click(SIDEBAR_WIDTH - 17.0, y);
    ui.screenshot("new-playlist-menu");
    ui.click(SIDEBAR_WIDTH, entry_y(y, 1));
    ui.key("escape"); // keep the suggested name
    let playlist = ui.read(|r| r.playlists()[0].clone());
    assert_eq!(playlist.kind, PlaylistKind::Dynamic);
    assert_eq!(playlist.name, "New playlist");

    ui.click(60.0, playlist_y(0, 1));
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
    ui.click(60.0, MENU_BAR_HEIGHT + 22.0 + ROW * 1.5);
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

#[test]
fn headers_sort_the_albums_and_are_remembered() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Alpha", "Cid", 2);
    seed_album(&db, "Beta", "Aki", 1);
    seed_album(&db, "Gamma", "Bo", 1);
    for (album, year) in [("Alpha", 2001), ("Beta", 2020), ("Gamma", 1999)] {
        let sql = "UPDATE tracks SET year = ?1 WHERE title LIKE ?2 || '%'";
        db.db().lock().execute(sql, (year, album)).unwrap();
    }
    let ids: Vec<i64> = query::tracks(db.db(), &Default::default())
        .unwrap()
        .iter()
        .map(|track| track.id)
        .collect();
    let mix = playlists::create_manual(db.db(), "Mix").unwrap();
    playlists::add_tracks(db.db(), mix, &ids).unwrap();
    let saved = files(db.dir());
    let state_file = saved.state.clone();
    let (config, state) = (Config::default(), SavedState::default());
    let mut ui = Harness::with_services(db, Theme::light(), config, state, Some(saved));

    let y = MENU_BAR_HEIGHT + 12.0;
    let (album, artist, year) = (SIDEBAR_WIDTH + 60.0, SIDEBAR_WIDTH + 200.0, WIDTH - 186.0);
    ui.click(artist, y);
    assert_eq!(titles(&ui), ["Beta 1", "Gamma 1", "Alpha 1", "Alpha 2"]);
    ui.click(artist, y);
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 2", "Gamma 1", "Beta 1"]);
    ui.screenshot("sorted");
    ui.click(album, y);
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 2", "Beta 1", "Gamma 1"]);
    ui.click(album, y);
    assert_eq!(titles(&ui), ["Gamma 1", "Beta 1", "Alpha 1", "Alpha 2"]);
    ui.click(year, y);
    assert_eq!(titles(&ui), ["Gamma 1", "Alpha 1", "Alpha 2", "Beta 1"]);
    ui.click(year, y);
    let by_year = ["Beta 1", "Alpha 1", "Alpha 2", "Gamma 1"];
    assert_eq!(titles(&ui), by_year);

    // Playing follows the order shown.
    ui.double_click(X, track_y(0));
    let queue: Vec<i64> = ui.read(|r| r.tracks().iter().map(|track| track.id).collect());
    assert_eq!(ui.read(|r| r.player().queue().to_vec()), queue);

    // Playlists keep their own order.
    ui.click(60.0, playlist_y(0, 1));
    ui.click(artist, y);
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 2", "Beta 1", "Gamma 1"]);

    ui.advance(Duration::from_millis(500));
    let state = SavedState::load(&state_file).unwrap();
    let expected = Sort {
        by: SortKey::Year,
        descending: true,
    };
    assert_eq!(state.sort, expected);
    let again = restart(ui, Config::default(), files(state_file.parent().unwrap()));
    assert_eq!(titles(&again), by_year);
}

#[test]
fn libraries_can_be_added_renamed_and_removed() {
    let mut ui = Harness::new(library(), Theme::light());
    let names = |ui: &Harness| -> Vec<String> {
        let list = libraries::list(&ui.db.db().lock()).unwrap();
        list.into_iter().map(|(_, name)| name).collect()
    };
    // Library `ix` in the window, which has no music folders.
    let row = |ix: usize| 310.0 + 28.0 * ix as f32;
    let remove_x = 473.0;
    ui.dispatch(menu::ManageLibraries);
    ui.enter_dialog();
    ui.click(50.0, row(4)); // Add library
    ui.type_text("Podcasts");
    ui.key("enter");
    ui.screenshot("settings-libraries");
    assert_eq!(
        names(&ui),
        ["ASMR", "Audiobook", "Music", "Podcasts", "Soundtrack"]
    );

    ui.click(100.0, row(0));
    ui.key("ctrl-a");
    ui.type_text("Sleep");
    ui.key("enter");
    assert!(names(&ui).contains(&"Sleep".into()) && !names(&ui).contains(&"ASMR".into()));
    // A name that is taken is refused.
    ui.key("ctrl-a");
    ui.type_text("Music");
    ui.key("enter");
    assert!(names(&ui).contains(&"Sleep".into()));

    ui.click(remove_x, row(3));
    assert!(names(&ui).contains(&"Podcasts".into()), "asks first");
    ui.click(remove_x, row(3));
    assert!(!names(&ui).contains(&"Podcasts".into()));
    assert_eq!(titles(&ui).len(), 5);
}

/// A manual playlist "Mix" with every track, and an empty one after it.
fn with_playlists() -> (Harness, i64, i64) {
    let db = library();
    let ids: Vec<i64> = query::tracks(db.db(), &Default::default())
        .unwrap()
        .iter()
        .map(|track| track.id)
        .collect();
    let mix = playlists::create_manual(db.db(), "Mix").unwrap();
    playlists::add_tracks(db.db(), mix, &ids).unwrap();
    let empty = playlists::create_manual(db.db(), "Empty").unwrap();
    (Harness::new(db, Theme::light()), mix, empty)
}

/// Vertical centre of the queue's row in the sidebar, above `count` playlists.
fn queue_y(count: usize) -> f32 {
    add_playlist_y(count) + ROW
}

/// Vertical centre of playlist `ix` of `count` in the sidebar.
fn playlist_y(ix: usize, count: usize) -> f32 {
    queue_y(count) + ROW * (ix as f32 + 1.0)
}

fn members(ui: &Harness, playlist: i64) -> usize {
    playlists::resolve(ui.db.db(), playlist).unwrap().len()
}

#[test]
fn tracks_are_dragged_onto_manual_playlists_only() {
    let (mut ui, _, empty) = with_playlists();
    playlists::create_dynamic(ui.db.db(), "Live", &Default::default()).unwrap();
    ui.update_root(|root, cx| root.library_changed(cx));

    // Two selected tracks go together.
    ui.click(X, track_y(0));
    ui.click_with(X, track_y(2), Modifiers::shift());
    let target = (60.0, playlist_y(1, 3));
    ui.drag_hold((X, track_y(1)), target);
    ui.screenshot("drag-to-playlist");
    ui.drop_at(target);
    assert_eq!(members(&ui, empty), 3);
    assert!(ui.read(|r| r.status().contains("Added to “Empty”")));
    assert_eq!(ui.read(|r| r.selection().len()), 3, "a drag is not a click");

    // A track outside the selection goes alone.
    ui.drag_hold((X, track_y(1)), target);
    ui.key("escape");
    ui.drop_at(target);
    assert_eq!(members(&ui, empty), 3, "cancelled");

    // A dynamic playlist takes nothing, and neither does the library table.
    let live = (60.0, playlist_y(2, 3));
    ui.drag_hold((X, track_y(0)), live);
    ui.drop_at(live);
    assert_eq!(ui.read(|r| r.playlists().len()), 3);
    let before = titles(&ui);
    ui.drag_hold((X, track_y(0)), (X, track_y(2)));
    ui.drop_at((X, track_y(2)));
    assert_eq!(titles(&ui), before);
}

#[test]
fn an_unselected_track_is_dragged_alone() {
    let (mut ui, _, empty) = with_playlists();
    ui.click(X, track_y(0));
    let target = (60.0, playlist_y(1, 2));
    ui.drag_hold((X, track_y(2)), target);
    ui.drop_at(target);
    assert_eq!(members(&ui, empty), 1);
    assert_eq!(ui.read(|r| r.selection()[0].title.clone()), "Alpha 3");
}

#[test]
fn dragging_reorders_the_open_playlist() {
    let (mut ui, _, _) = with_playlists();
    ui.click(60.0, playlist_y(0, 2));
    let first = titles(&ui)[0].clone();
    // To the lower half of the third row: after it.
    let to = (X, flat_y(2) + ROW * 0.3);
    ui.drag_hold((X, flat_y(0)), to);
    ui.screenshot("drag-reorder");
    ui.drop_at(to);
    assert_eq!(titles(&ui)[..3], ["Alpha 2", "Alpha 3", first.as_str()]);
    // The first two together, below everything.
    ui.click(X, flat_y(0));
    ui.click_with(X, flat_y(1), Modifiers::shift());
    ui.drag_hold((X, flat_y(0)), (X, 700.0));
    ui.drop_at((X, 700.0));
    assert_eq!(titles(&ui)[3..], ["Alpha 2", "Alpha 3"]);
    assert_eq!(titles(&ui)[0], first);
}

#[test]
fn dragging_near_the_edge_scrolls_the_table() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Long", "Aki", 80);
    let ids: Vec<i64> = query::tracks(db.db(), &Default::default())
        .unwrap()
        .iter()
        .map(|track| track.id)
        .collect();
    let mix = playlists::create_manual(db.db(), "Mix").unwrap();
    playlists::add_tracks(db.db(), mix, &ids).unwrap();
    let mut ui = Harness::new(db, Theme::light());
    ui.click(60.0, playlist_y(0, 1));
    let edge = (X, HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT - 3.0);
    ui.drag_hold((X, flat_y(0)), edge);
    for _ in 0..200 {
        ui.advance(std::time::Duration::from_millis(16));
    }
    ui.drop_at(edge);
    let titles = titles(&ui);
    let at = titles.iter().position(|title| title == "Long 1").unwrap();
    assert!(at > 60, "landed at {at}");
}

#[test]
fn playlists_are_dragged_into_a_new_order() {
    let (mut ui, mix, empty) = with_playlists();
    let to = (60.0, playlist_y(0, 2) - ROW * 0.3);
    ui.drag_hold((60.0, playlist_y(1, 2)), to);
    ui.screenshot("drag-playlist");
    ui.drop_at(to);
    let ids: Vec<i64> = ui.read(|r| r.playlists().iter().map(|p| p.id).collect());
    assert_eq!(ids, [empty, mix]);
}

#[test]
fn the_keyboard_moves_extends_plays_and_removes() {
    let (mut ui, mix, _) = with_playlists();
    let selection = |ui: &Harness| {
        ui.read(|r| {
            r.selection()
                .iter()
                .map(|t| t.title.clone())
                .collect::<Vec<_>>()
        })
    };
    ui.key("down");
    assert_eq!(selection(&ui), ["Alpha 1"]);
    ui.key("down");
    ui.key("shift-down");
    assert_eq!(selection(&ui), ["Alpha 2", "Alpha 3"]);
    ui.key("shift-up");
    ui.key("shift-up");
    assert_eq!(selection(&ui), ["Alpha 1", "Alpha 2"]);
    ui.key("delete");
    assert_eq!(titles(&ui).len(), 5, "the library is not a playlist");
    ui.key("end");
    ui.key("enter");
    let last = titles(&ui)[4].clone();
    let playing = ui.read(|r| r.player().current().map(|t| t.title.clone()));
    assert_eq!(playing, Some(last));

    ui.click(60.0, playlist_y(0, 2));
    ui.key("home");
    ui.key("down");
    ui.key("delete");
    assert_eq!(members(&ui, mix), 4);
    assert_eq!(selection(&ui), ["Alpha 3"], "the next one takes its place");

    // While naming a playlist, keys belong to the text.
    ui.click(X, flat_y(0));
    ui.right_click(60.0, playlist_y(0, 2));
    ui.click(90.0, entry_y(playlist_y(0, 2), 0));
    ui.key("delete");
    ui.key("down");
    ui.type_text("Z");
    ui.key("enter");
    assert_eq!(ui.read(|r| r.playlists()[0].name.clone()), "Z");
    assert_eq!(members(&ui, mix), 4);
}

#[test]
fn the_view_follows_the_keyboard() {
    let db = TempDb::new().unwrap();
    for n in 0..30 {
        seed_album(&db, &format!("Album {n:02}"), "Aki", 4);
    }
    let mut ui = Harness::new(db, Theme::light());
    ui.key("home");
    for _ in 0..3 {
        ui.key("pagedown");
    }
    ui.screenshot("keys-page");
    let title = |ui: &Harness| ui.read(|r| r.selection()[0].title.clone());
    // About five of these albums fit on screen.
    let ix = ui.read(|r| {
        let id = r.selected();
        r.tracks().iter().position(|t| Some(t.id) == id).unwrap()
    });
    assert!((30..=60).contains(&ix), "three pages down is track {ix}");
    ui.key("end");
    ui.screenshot("keys-end");
    assert_eq!(title(&ui), "Album 29 4");
}

#[test]
fn tag_edits_are_undone_and_redone() {
    let (mut ui, dir) = with_files(2);
    let title = |n: u32| {
        core::metadata::read(&dir.join(format!("{n}.flac")))
            .unwrap()
            .title
    };
    ui.click(X, track_y(0));
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.click(300.0, field_y(1)); // Track Title
    ui.key("ctrl-a");
    ui.type_text("Changed");
    // In a text field this must not undo tag edits.
    ui.key("ctrl-z");
    ui.key("enter");
    ui.leave_dialog();
    assert_eq!(title(1), "Changed");

    ui.click(60.0, MENU_BAR_HEIGHT / 2.0);
    ui.screenshot("edit-menu");
    ui.key("escape");
    ui.key("ctrl-z");
    assert_eq!(title(1), "Song 1");
    assert_eq!(titles(&ui)[0], "Song 1");
    assert!(ui.read(|r| r.status().starts_with("Undone")));
    ui.key("ctrl-z"); // nothing left
    ui.key("ctrl-shift-z");
    assert_eq!(title(1), "Changed");
    assert_eq!(titles(&ui)[0], "Changed");
}

#[test]
fn an_edit_can_be_undone_after_closing_the_editor_early() {
    let (mut ui, dir) = with_files(2);
    ui.click(X, track_y(0));
    ui.key("alt-enter");
    ui.enter_dialog();
    ui.click(300.0, field_y(1));
    ui.key("ctrl-a");
    ui.type_text("Changed");
    ui.keys_at_once(&["enter", "escape"]);
    ui.leave_dialog();
    assert!(!ui.dialog_open());
    assert_eq!(titles(&ui)[0], "Changed");
    ui.key("ctrl-z");
    assert_eq!(metadata::read(&dir.join("1.flac")).unwrap().title, "Song 1");
}

#[test]
fn moving_up_at_the_edge_scrolls_by_one_row() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Long", "Aki", 80);
    let mut ui = Harness::new(db, Theme::light());
    ui.scroll_down(X, 400.0, ROW * 30.0);
    let top = MENU_BAR_HEIGHT + ROW + 2.0 + ROW / 2.0;
    let number = |ui: &Harness| ui.read(|r| r.selection()[0].track_number.unwrap());
    ui.click(X, top);
    let before = number(&ui);
    ui.key("up");
    ui.click(X, top);
    assert_eq!(number(&ui), before - 1);
}

#[test]
fn a_rescan_updates_the_table_in_place() {
    let (mut ui, dir) = with_files(3);
    ui.click(X, track_y(1));
    let id = ui.read(|r| r.selected());
    std::fs::create_dir(dir.join("moved")).unwrap();
    std::fs::rename(dir.join("2.flac"), dir.join("moved/two.flac")).unwrap();
    let tags = core::metadata::TagEdits {
        title: Some("Retagged".into()),
        ..Default::default()
    };
    core::metadata::write(&dir.join("3.flac"), &tags).unwrap();
    ui.key("f5");
    assert_eq!(titles(&ui), ["Song 1", "Song 2", "Retagged"]);
    assert_eq!(ui.read(|r| r.selected()), id, "still the same track");
    assert!(ui.read(|r| r.status().contains("1 moved")));
}

#[test]
fn about_opens_and_closes() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.dispatch(menu::About);
    ui.enter_dialog();
    ui.screenshot("about");
    ui.key("escape");
    assert!(!ui.dialog_open());
}

/// Pictures of every view for the visual check, `qa-<theme>-<view>.png`.
#[test]
fn every_view_in_both_themes() {
    for name in ["light", "dark"] {
        let db = library();
        let cover = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/cover.png");
        let dir = common::album_dir(&db, "Alpha", "Aki");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(cover, dir.join("cover.png")).unwrap();
        let mix = playlists::create_manual(db.db(), "Mix").unwrap();
        let ids: Vec<i64> = query::tracks(db.db(), &Default::default())
            .unwrap()
            .iter()
            .map(|track| track.id)
            .collect();
        playlists::add_tracks(db.db(), mix, &ids).unwrap();
        playlists::create_dynamic(db.db(), "Live", &Default::default()).unwrap();
        let mut ui = Harness::new(db, ui_theme(name));
        let shot = |ui: &mut Harness, view: &str| {
            ui.screenshot(&format!("qa-{name}-{view}"));
        };
        ui.double_click(X, track_y(1));
        ui.move_mouse(X, track_y(2)); // hover
        shot(&mut ui, "main");
        let label = (WIDTH - 63.0, HEIGHT - 14.0);
        ui.click(label.0, label.1);
        ui.click(WIDTH - 40.0, HEIGHT - 33.0);
        shot(&mut ui, "offsets");
        ui.key("ctrl-z");
        ui.click(label.0, label.1);
        ui.key("ctrl-p");
        shot(&mut ui, "power");
        ui.key("l");
        ui.key("3");
        ui.key("4");
        shot(&mut ui, "power-libraries");
        ui.key("a");
        ui.key("escape");
        ui.click(160.0, MENU_BAR_HEIGHT / 2.0);
        shot(&mut ui, "menu");
        ui.key("escape");
        ui.click(60.0, playlist_y(0, 2));
        ui.right_click(X, flat_y(1));
        ui.move_mouse(X + 30.0, entry_y(flat_y(1), 4));
        shot(&mut ui, "popup");
        ui.key("escape");
        let to = (X, flat_y(2) + ROW * 0.3);
        ui.drag_hold((X, flat_y(0)), to);
        shot(&mut ui, "drag");
        ui.key("escape");
        ui.drop_at(to);
        ui.click(60.0, queue_y(2));
        shot(&mut ui, "queue");

        ui.dispatch(menu::Preferences);
        ui.enter_dialog();
        shot(&mut ui, "settings");
        ui.key("escape");
        ui.leave_dialog();
        ui.dispatch(menu::About);
        ui.enter_dialog();
        shot(&mut ui, "about");
        ui.key("escape");
        ui.leave_dialog();

        // Real files, which the editor needs, in the smallest window.
        let db = TempDb::new().unwrap();
        let config = Config {
            library_roots: vec![common::real_files(&db, 3)],
            ..Default::default()
        };
        let state = SavedState::default();
        let mut ui = Harness::sized(db, ui_theme(name), config, state, None, (900.0, 600.0));
        shot(&mut ui, "small");
        ui.key("ctrl-a");
        ui.key("alt-enter");
        ui.enter_dialog();
        shot(&mut ui, "editor");
    }
}

fn ui_theme(name: &str) -> Theme {
    match name {
        "dark" => Theme::dark(),
        _ => Theme::light(),
    }
}

/// Restarts with what the last run saved, on the same library.
fn restart(ui: Harness, config: Config, saved: Files) -> Harness {
    let Harness { db, .. } = ui;
    let state = SavedState::load(&saved.state).unwrap();
    Harness::with_services(db, Theme::light(), config, state, Some(saved))
}

fn now(ui: &Harness) -> Option<String> {
    ui.read(|r| r.player().current().map(|t| t.title.clone()))
}

#[test]
fn the_queue_comes_back_paused_after_a_restart() {
    let db = library();
    let dir = db.dir().to_path_buf();
    let config = Config::default();
    let mut ui = Harness::with_services(
        db,
        Theme::light(),
        config.clone(),
        SavedState::default(),
        Some(files(&dir)),
    );
    ui.dispatch(menu::ToggleShuffle);
    // Only "Beta" is in the queue.
    ui.click(60.0, MENU_BAR_HEIGHT + 22.0 + ROW * 2.5);
    assert_eq!(titles(&ui), ["Beta 1", "Beta 2"]);
    ui.double_click(X, track_y(1));
    ui.advance(Duration::from_millis(500));

    // The filter is not restored, so the table shows everything.
    let mut ui = restart(ui, config.clone(), files(&dir));
    assert_eq!(titles(&ui).len(), 5);
    assert_eq!(now(&ui).as_deref(), Some("Beta 2"));
    ui.read(|r| {
        assert_eq!(r.player().state(), PlaybackState::Paused);
        assert_eq!(r.player().elapsed(), Duration::ZERO);
    });
    assert!(ui.audio.files().is_empty());
    ui.screenshot("restored");

    // A library change does not replace the old queue.
    ui.update_root(|root, cx| root.library_changed(cx));
    ui.key("space");
    assert_eq!(ui.audio.files(), ["02.flac"]);
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui).as_deref(), Some("Beta 1"));
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui), None, "the old queue had two tracks");

    // Playing from the table uses the table.
    ui.double_click(X, track_y(0));
    assert_eq!(now(&ui).as_deref(), Some("Alpha 1"));
    assert_eq!(ui.read(|r| r.player().queue().len()), 5);
    ui.dispatch(menu::Stop);
    ui.advance(Duration::from_millis(500));
    let ui = restart(ui, config, files(&dir));
    assert_eq!(ui.read(|r| r.player().state()), PlaybackState::Stopped);
}

#[test]
fn a_playlist_queue_keeps_its_order_after_a_restart() {
    let db = library();
    let dir = db.dir().to_path_buf();
    let ids: Vec<i64> = query::tracks(db.db(), &Default::default())
        .unwrap()
        .iter()
        .map(|track| track.id)
        .collect();
    let mix = playlists::create_manual(db.db(), "Mix").unwrap();
    playlists::add_tracks(db.db(), mix, &[ids[4], ids[0], ids[2]]).unwrap();
    let config = Config {
        restore_filter: true,
        ..Default::default()
    };
    let mut ui = Harness::with_services(
        db,
        Theme::light(),
        config.clone(),
        SavedState::default(),
        Some(files(&dir)),
    );
    ui.click(60.0, playlist_y(0, 1));
    ui.double_click(X, flat_y(0));
    ui.advance(Duration::from_millis(500));
    let mut ui = restart(ui, config, files(&dir));
    assert_eq!(titles(&ui), ["Beta 2", "Alpha 1", "Alpha 3"]);
    ui.key("space");
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui).as_deref(), Some("Alpha 1"));

    // Also when the playlist is not shown again.
    ui.advance(Duration::from_millis(500));
    let mut ui = restart(ui, Config::default(), files(&dir));
    assert_eq!(titles(&ui).len(), 5);
    ui.key("space");
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui).as_deref(), Some("Alpha 3"));
}

#[test]
fn importing_a_split_album_offers_one_album_artist() {
    let db = TempDb::new().unwrap();
    let dir = common::real_files(&db, 3);
    for (n, artist) in [(1, "Aki"), (2, "Bo"), (3, "Cy")] {
        let tags = metadata::TagEdits {
            artists: Some(artist.into()),
            album_artists: Some(String::new()),
            ..Default::default()
        };
        metadata::write(&dir.join(format!("{n}.flac")), &tags).unwrap();
    }
    let album_artists = |ui: &Harness| -> Vec<String> {
        ui.read(|r| r.tracks().iter().map(|t| t.album_artists.clone()).collect())
    };
    let mut ui = Harness::with_roots(db, Theme::light(), vec![dir.clone()]);
    assert_eq!(album_artists(&ui), ["Aki", "Bo", "Cy"]);
    assert!(ui.dialog_open());
    ui.enter_dialog();
    ui.screenshot("album-artists");
    // Nothing is written until it is confirmed.
    ui.key("escape");
    assert!(!ui.dialog_open());
    assert_eq!(
        metadata::read(&dir.join("1.flac"))
            .unwrap()
            .raw
            .album_artists,
        ""
    );

    // It only asks about new files by itself, but can be asked for.
    ui.leave_dialog();
    ui.key("f5");
    assert!(!ui.dialog_open());
    ui.dispatch(menu::FixAlbumArtists);
    ui.enter_dialog();
    ui.key("enter");
    assert!(!ui.dialog_open());
    ui.leave_dialog();
    assert_eq!(album_artists(&ui), ["Various Artists"; 3]);
    let meta = metadata::read(&dir.join("2.flac")).unwrap();
    assert_eq!(
        (meta.raw.album_artists.as_str(), meta.raw.artists.as_str()),
        ("Various Artists", "Bo")
    );

    ui.key("ctrl-z");
    let mut undone = album_artists(&ui);
    undone.sort();
    assert_eq!(undone, ["Aki", "Bo", "Cy"]);
}

#[test]
fn the_queue_is_shown_changed_and_skipped_through() {
    let (mut ui, _, _) = with_playlists();
    let queue = |ui: &Harness| ui.read(|r| r.player().queue().len());
    ui.click(60.0, queue_y(2));
    assert_eq!(ui.read(|r| r.source()), Source::Queue);
    ui.screenshot("queue-empty");
    ui.click(60.0, queue_y(2));
    assert_eq!(ui.read(|r| r.source()), Source::Library);

    // Adding from the context menu does not play.
    ui.click(X, track_y(1));
    ui.click_with(X, track_y(2), Modifiers::shift());
    ui.right_click(X, track_y(1));
    ui.screenshot("queue-menu");
    ui.click(X + 30.0, entry_y(track_y(1), 1));
    assert_eq!(
        ui.read(|r| r.status().to_string()),
        "Added 2 tracks to the queue"
    );
    assert_eq!((queue(&ui), now(&ui)), (2, None));
    // Neither does dropping on it.
    ui.click(X, track_y(0));
    ui.drag_hold((X, track_y(0)), (60.0, queue_y(2)));
    ui.drop_at((60.0, queue_y(2)));
    assert_eq!(queue(&ui), 3);

    // The play button plays the queue, not what is selected in the library.
    ui.key("space");
    assert_eq!(now(&ui).as_deref(), Some("Alpha 2"));
    ui.click(60.0, queue_y(2));
    assert_eq!(titles(&ui), ["Alpha 2", "Alpha 3", "Alpha 1"]);
    // Double click skips and keeps the queue.
    ui.double_click(X, flat_y(2));
    assert_eq!(now(&ui).as_deref(), Some("Alpha 1"));
    assert_eq!(queue(&ui), 3);
    // Reorder: the last to the top.
    let to = (X, flat_y(0) - ROW * 0.3);
    ui.drag_hold((X, flat_y(2)), to);
    ui.screenshot("queue-drag");
    ui.drop_at(to);
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 2", "Alpha 3"]);
    // Remove the track that is up next.
    ui.click(X, flat_y(1));
    ui.key("delete");
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 3"]);
    assert_eq!(ui.read(|r| r.selection()[0].title.clone()), "Alpha 3");
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui).as_deref(), Some("Alpha 3"));
    ui.dispatch(menu::ToggleShuffle);
    assert_eq!(titles(&ui), ["Alpha 3", "Alpha 1"], "shows the play order");
    ui.dispatch(menu::ToggleShuffle);
    assert_eq!(titles(&ui), ["Alpha 1", "Alpha 3"]);

    // Looking around does not touch the queue, playing something does.
    ui.click(60.0, MENU_BAR_HEIGHT + 22.0 + ROW * 2.5);
    assert_eq!(titles(&ui), ["Beta 1", "Beta 2"]);
    assert_eq!(queue(&ui), 2);
    ui.double_click(X, track_y(1));
    ui.click(60.0, queue_y(2));
    assert_eq!(titles(&ui), ["Beta 1", "Beta 2"]);
    assert_eq!(now(&ui).as_deref(), Some("Beta 2"));

    // Replacing it lets the current track finish.
    ui.click(60.0, queue_y(2));
    ui.click(X, track_y(0));
    ui.click_with(X, track_y(1), Modifiers::shift());
    ui.right_click(X, track_y(0));
    ui.click(X + 30.0, entry_y(track_y(0), 2)); // Replace Queue
    assert_eq!(now(&ui).as_deref(), Some("Beta 2"));
    let ids = ui.read(|r| r.tracks().iter().map(|t| t.id).collect::<Vec<_>>());
    assert_eq!(ui.read(|r| r.player().queue().to_vec()), ids[..2]);
}

#[test]
fn playing_a_selection_queues_only_that() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.click(X, track_y(0));
    ui.click_with(X, track_y(2), Modifiers::control());
    ui.right_click(X, track_y(2));
    ui.click(X + 30.0, entry_y(track_y(2), 0)); // Play
    assert_eq!(now(&ui).as_deref(), Some("Alpha 1"));
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui).as_deref(), Some("Alpha 3"));
    ui.dispatch(menu::NextTrack);
    assert_eq!(now(&ui), None);
}

#[test]
fn a_queue_that_is_not_playing_comes_back_too() {
    let db = library();
    let dir = db.dir().to_path_buf();
    let state = SavedState::default();
    let mut ui = Harness::with_services(
        db,
        Theme::light(),
        Config::default(),
        state,
        Some(files(&dir)),
    );
    for ix in [2, 0] {
        ui.right_click(X, track_y(ix));
        ui.click(X + 30.0, entry_y(track_y(ix), 1));
    }
    ui.advance(Duration::from_millis(500));
    let mut ui = restart(ui, Config::default(), files(&dir));
    assert_eq!(ui.read(|r| r.player().state()), PlaybackState::Stopped);
    ui.click(60.0, queue_y(0));
    assert_eq!(titles(&ui), ["Alpha 3", "Alpha 1"]);
    ui.key("space");
    assert_eq!(now(&ui).as_deref(), Some("Alpha 3"));

    // Edits to the library show up in it.
    let id = ui.read(|r| r.tracks()[1].id);
    let sql = "UPDATE tracks SET title = 'Renamed' WHERE id = ?1";
    ui.db.db().lock().execute(sql, [id]).unwrap();
    ui.update_root(|root, cx| root.library_changed(cx));
    assert_eq!(titles(&ui), ["Alpha 3", "Renamed"]);
}

fn selected(ui: &Harness) -> Vec<String> {
    ui.read(|r| r.selection().iter().map(|t| t.title.clone()).collect())
}

#[test]
fn dragging_from_empty_space_selects_tracks() {
    let mut ui = Harness::new(library(), Theme::light());
    let cover = SIDEBAR_WIDTH + 80.0;
    // The art is 150 high with a gap of 10 below it, then comes "Beta".
    let table_top = MENU_BAR_HEIGHT + ROW + 2.0;
    let beta_y = |ix: usize| table_top + ROW + 160.0 + ROW * (ix as f32 + 1.5);

    // From a cover, across albums.
    ui.drag_hold((cover, track_y(1)), (X, beta_y(0)));
    assert_eq!(selected(&ui), ["Alpha 2", "Alpha 3", "Beta 1"]);
    ui.screenshot("drag-select");
    // It shrinks again and also goes the other way.
    ui.drag_hold((cover, track_y(1)), (X, track_y(0)));
    assert_eq!(selected(&ui), ["Alpha 1", "Alpha 2"]);
    ui.drop_at((X, track_y(0)));
    ui.move_mouse(X, beta_y(1));
    assert_eq!(selected(&ui), ["Alpha 1", "Alpha 2"], "it has ended");

    // From the gap next to the cover, adding to the selection.
    let gap = (X, track_y(4));
    ui.drag_hold_with(gap, (X, beta_y(1)), Modifiers::control());
    ui.drop_at((X, beta_y(1)));
    assert_eq!(selected(&ui), ["Alpha 1", "Alpha 2", "Beta 1", "Beta 2"]);
    // A click there clears it. So does one on a cover, without selecting.
    ui.click(gap.0, gap.1);
    assert!(selected(&ui).is_empty());
    ui.click(X, track_y(0));
    ui.click(cover, track_y(0));
    assert!(selected(&ui).is_empty());

    // From below everything. Escape takes it back.
    let below = (X, beta_y(12));
    ui.drag_hold(below, (X, beta_y(1)));
    assert_eq!(selected(&ui), ["Beta 2"]);
    ui.key("escape");
    assert!(selected(&ui).is_empty());
    ui.drop_at((X, beta_y(1)));

    // Tracks are still moved, not selected.
    ui.drag_hold((X, track_y(0)), (X, track_y(2)));
    assert_eq!(selected(&ui), ["Alpha 1"]);
    ui.drop_at((X, track_y(2)));

    // In a flat list there is only the space below.
    ui.key("ctrl-a");
    ui.right_click(X, track_y(0));
    ui.click(X + 30.0, entry_y(track_y(0), 1)); // Add to Queue
    ui.click(60.0, queue_y(0));
    assert_eq!(titles(&ui).len(), 5);
    ui.drag_hold((X, flat_y(9)), (X, flat_y(3)));
    ui.drop_at((X, flat_y(3)));
    assert_eq!(selected(&ui).len(), 2);
}

#[test]
fn selecting_by_dragging_scrolls_the_list() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Alpha", "Aki", 100);
    let mut ui = Harness::new(db, Theme::light());
    let bottom = HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT;
    let from = (SIDEBAR_WIDTH + 80.0, track_y(1));
    ui.drag_hold(from, (from.0, bottom + 20.0)); // past the edge
    let before = selected(&ui).len();
    assert!(before < 60, "{before}");
    for _ in 0..400 {
        ui.advance(Duration::from_millis(16));
    }
    let selected = selected(&ui);
    assert_eq!(selected.len(), 99);
    assert_eq!(selected[0], "Alpha 2");
    ui.drop_at((from.0, bottom + 20.0));
}

#[test]
fn the_context_menu_changes_the_libraries_of_the_selection() {
    let mut ui = Harness::new(library(), Theme::light());
    let ids = ui.read(|r| r.tracks().iter().map(|t| t.id).collect::<Vec<_>>());
    let names = |ui: &Harness, ix: usize| -> Vec<String> {
        let conn = ui.db.db().lock();
        let all = libraries::list(&conn).unwrap();
        let of = core::db::dao::tracks::libraries_for(&conn, ids[ix]).unwrap();
        let of = all.into_iter().filter(|(id, _)| of.contains(id));
        of.map(|(_, name)| name).collect()
    };
    // ASMR, Audiobook, Music, Soundtrack, next to the entry that opens them.
    let library = |track: usize, ix: usize| (X + 270.0, entry_y(track_y(track), 4 + ix));
    let open = |ui: &mut Harness, track: usize| {
        ui.right_click(X, track_y(track));
        ui.move_mouse(X + 30.0, entry_y(track_y(track), 4));
    };
    let click = |ui: &mut Harness, (x, y): (f32, f32)| ui.click(x, y);

    // All tracks start in Music.
    open(&mut ui, 0);
    click(&mut ui, library(0, 3));
    assert_eq!(names(&ui, 0), ["Music", "Soundtrack"]);
    ui.key("escape");

    // Only one of the two is in Soundtrack: that adds the other, then removes both.
    ui.click_with(X, track_y(1), Modifiers::shift());
    open(&mut ui, 0);
    ui.screenshot("track-libraries");
    click(&mut ui, library(0, 3));
    assert_eq!(names(&ui, 1), ["Music", "Soundtrack"]);
    click(&mut ui, library(0, 3));
    assert_eq!([names(&ui, 0), names(&ui, 1)], [["Music"], ["Music"]]);
    // It is still open, and notices an undo.
    ui.key("ctrl-z");
    ui.key("ctrl-z");
    assert_eq!(names(&ui, 0), ["Music", "Soundtrack"]);
    assert_eq!(names(&ui, 1), ["Music"]);
    click(&mut ui, library(0, 3));
    assert_eq!(names(&ui, 1), ["Music", "Soundtrack"]);
    ui.key("escape");
    assert_eq!(names(&ui, 2), ["Music"]);

    // Tracks that leave the filtered list can still be changed further.
    ui.key("ctrl-p");
    ui.key("l");
    ui.key("3");
    ui.key("escape");
    open(&mut ui, 2);
    click(&mut ui, library(2, 2));
    assert_eq!(titles(&ui).len(), 4);
    click(&mut ui, library(2, 1));
    assert_eq!(names(&ui, 2), ["Audiobook"]);
}

#[test]
fn folders_give_their_libraries_to_new_tracks() {
    let db = TempDb::new().unwrap();
    let files = common::real_files(&db, 3);
    let root = std::fs::canonicalize(db.dir()).unwrap().join("collection");
    let album = root.join("Vtubers/Aki/Old");
    std::fs::create_dir_all(&album).unwrap();
    std::fs::create_dir_all(root.join("Games")).unwrap();
    std::fs::rename(files.join("1.flac"), album.join("1.flac")).unwrap();
    let mut ui = Harness::with_roots(db, Theme::light(), vec![root.clone()]);
    let of = |ui: &Harness, file: &str| -> Vec<String> {
        let conn = ui.db.db().lock();
        let path = album.join(file).display().to_string();
        let track = tracks::find_by_path(&conn, &path).unwrap().unwrap();
        let ids = tracks::libraries_for(&conn, track.id).unwrap();
        let name = |id| libraries::by_id(&conn, id).unwrap().unwrap();
        ids.into_iter().map(name).collect()
    };
    assert!(of(&ui, "1.flac").is_empty());

    // The tree starts open at the first folder: collection, Games, Vtubers.
    let row = |ix: usize| 55.0 + ROW * ix as f32;
    let library = |ix: usize| (600.0, 60.0 + ROW * ix as f32);
    ui.dispatch(menu::FolderLibraries);
    ui.enter_dialog();
    ui.screenshot("folder-libraries-start");
    ui.click(100.0, row(2));
    ui.click(library(1).0, library(1).1); // Audiobook
    // Down to Aki and its album, by keyboard.
    for key in ["right", "right", "right", "right"] {
        ui.key(key);
    }
    ui.click(library(1).0, library(1).1); // set above, so this does nothing
    ui.click(library(3).0, library(3).1); // Soundtrack
    ui.screenshot("folder-libraries");
    let marks = FolderLibraries::load(&ui.db.db().lock()).unwrap();
    assert_eq!(marks.own(&root.join("Vtubers")).len(), 1);
    assert_eq!(marks.own(&album).len(), 1);
    assert_eq!(marks.inherited(&album.join("x")).len(), 2);
    ui.key("escape");
    ui.leave_dialog();

    std::fs::rename(files.join("2.flac"), album.join("2.flac")).unwrap();
    ui.dispatch(menu::RescanLibrary);
    ui.advance(Duration::from_secs(1));
    assert!(
        of(&ui, "1.flac").is_empty(),
        "known tracks stay as they are"
    );
    assert_eq!(of(&ui, "2.flac"), ["Soundtrack", "Audiobook"]);

    // Closing a folder selects it, and what is set can be taken back. This time
    // from the button in the preferences.
    ui.dispatch(menu::Preferences);
    ui.enter_dialog();
    ui.screenshot("settings-folders");
    ui.click(385.0, 52.0);
    ui.key("escape");
    ui.enter_dialog();
    ui.click(100.0, row(2));
    ui.click(library(1).0, library(1).1);
    let marks = FolderLibraries::load(&ui.db.db().lock()).unwrap();
    assert!(marks.own(&root.join("Vtubers")).is_empty());
}

#[test]
fn artists_get_an_english_name() {
    let db = TempDb::new().unwrap();
    for artist in ["Aki", "Zed", "星街すいせい"] {
        seed_album(&db, artist, artist, 2);
    }
    let mut ui = Harness::new(db, Theme::light());
    let names = |ui: &Harness| -> Vec<String> {
        let list = query::artists(ui.db.db(), &Default::default()).unwrap();
        list.into_iter().map(|artist| artist.name).collect()
    };
    // The header, "All", then the artists.
    let row = |ix: usize| MENU_BAR_HEIGHT + ROW * (ix as f32 + 2.5);
    let start = |ui: &mut Harness, ix: usize| {
        ui.right_click(60.0, row(ix));
        ui.click(80.0, entry_y(row(ix), 0));
    };
    start(&mut ui, 2);
    ui.type_text("Hoshimachi Suisei");
    ui.screenshot("artist-name-input");
    ui.key("enter");
    let shown = "Hoshimachi Suisei (星街すいせい)";
    assert_eq!(names(&ui), ["Aki", shown, "Zed"]);
    ui.screenshot("artist-name");
    ui.read(|r| {
        let track = r
            .tracks()
            .iter()
            .find(|track| track.artists == "星街すいせい");
        assert_eq!(track.unwrap().album_artists_english.as_deref(), Some(shown));
    });

    // Escape leaves it, an empty name removes it. It moved up a row.
    start(&mut ui, 1);
    ui.type_text("Other");
    ui.key("escape");
    assert_eq!(names(&ui), ["Aki", shown, "Zed"]);
    start(&mut ui, 1);
    ui.key("backspace");
    ui.key("enter");
    assert_eq!(names(&ui), ["Aki", "Zed", "星街すいせい"]);
}
