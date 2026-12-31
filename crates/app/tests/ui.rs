//! Headless interaction and rendering tests for the main window.
//! Screenshots land in `target/ui-shots/`.

mod common;

use app::theme::Theme;
use app::ui::{MENU_BAR_HEIGHT, SIDEBAR_WIDTH, STATUS_BAR_HEIGHT, TRANSPORT_HEIGHT, menu};
use common::{HEIGHT, Harness, WIDTH, album_dir, seed_album};
use core::db::TempDb;
use core::db::dao::{albums, libraries};
use core::engine::PlaybackState;
use std::time::Duration;

const FACET_HEADER: f32 = 22.0;

/// Vertical centre of row `ix` in the Artist facet (row 0 is "All").
fn artist_row_y(ix: usize) -> f32 {
    MENU_BAR_HEIGHT + FACET_HEADER + Theme::light().row_height * (ix as f32 + 0.5)
}

fn library() -> TempDb {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Alpha", "Aki", 3);
    seed_album(&db, "Beta", "Bo", 2);
    seed_album(&db, "夜明け", "Aki", 1);
    db
}

#[test]
fn clicking_an_artist_filters_the_table_and_all_clears_it() {
    let mut ui = Harness::new(library(), Theme::light());
    assert_eq!(ui.read(|r| r.tracks().len()), 6);

    ui.click(60.0, artist_row_y(1));
    ui.screenshot("facet-artist");
    assert_eq!(ui.read(|r| r.tracks().len()), 4);
    assert!(ui.read(|r| r.tracks().iter().all(|t| t.album_artists == "Aki")));

    ui.click(60.0, artist_row_y(0));
    assert_eq!(ui.read(|r| r.tracks().len()), 6);
}

#[test]
fn renders_light_and_dark() {
    Harness::new(library(), Theme::light()).screenshot("shell-light");
    Harness::new(library(), Theme::dark()).screenshot("shell-dark");
}

#[test]
fn menu_click_does_not_reach_the_facet_underneath() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.click(160.0, MENU_BAR_HEIGHT / 2.0); // open Playback
    ui.screenshot("menu-open");
    // "Previous", drawn over the first artist.
    ui.click(200.0, artist_row_y(1));
    assert_eq!(ui.read(|r| r.filter().artist_id), None);
    // With the menu gone the same spot is that artist.
    ui.click(200.0, artist_row_y(1));
    assert!(ui.read(|r| r.filter().artist_id).is_some());
}

#[test]
fn clicking_elsewhere_closes_the_menu() {
    let mut ui = Harness::new(library(), Theme::light());
    let before = image::open(ui.screenshot("menu-closed-before")).unwrap();
    ui.click(15.0, MENU_BAR_HEIGHT / 2.0);
    ui.click(900.0, 600.0);
    let after = image::open(ui.screenshot("menu-closed-after")).unwrap();
    assert!(
        before == after,
        "dropdown still drawn after clicking elsewhere"
    );
}

#[test]
fn same_titled_albums_stay_in_separate_groups() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Greatest Hits", "Aki", 2);
    seed_album(&db, "Greatest Hits", "Bo", 2);
    let mut ui = Harness::new(db, Theme::light());
    ui.screenshot("same-title-albums");
    let mut albums: Vec<_> = ui.read(|r| r.tracks().iter().map(|t| t.album_id).collect());
    albums.dedup();
    assert_eq!(albums.len(), 2, "tracks of the two albums are interleaved");
}

#[test]
fn picking_a_facet_keeps_that_list_scrolled() {
    let db = TempDb::new().unwrap();
    for n in 0..60 {
        seed_album(&db, &format!("Album {n:02}"), &format!("Artist {n:02}"), 1);
    }
    let mut ui = Harness::new(db, Theme::light());
    let y = artist_row_y(3);

    // Unmeasured rows limit a single jump, so scroll like a wheel does.
    for _ in 0..10 {
        ui.scroll_down(60.0, y, 44.0);
    }
    ui.click(60.0, y);
    let picked = ui.read(|r| r.filter().artist_id);
    assert!(picked.is_some());
    assert_eq!(ui.read(|r| r.tracks()[0].artists.clone()), "Artist 22");

    // The same spot still holds the same artist.
    ui.click(60.0, y);
    assert_eq!(ui.read(|r| r.filter().artist_id), picked);
}

#[test]
fn long_albums_scroll_with_their_art() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Long Player", "Aki", 60);
    seed_album(&db, "Short One", "Bo", 1);
    let mut ui = Harness::new(db, Theme::light());
    ui.scroll_down(800.0, 400.0, 100.0);
    ui.screenshot("long-album-scrolled");
    for _ in 0..40 {
        ui.scroll_down(800.0, 400.0, 44.0);
    }
    ui.screenshot("long-album-end");
}

/// Centre of track `ix` of the first album in the table.
fn track_row_y(ix: usize) -> f32 {
    let row = Theme::light().row_height;
    // Column header (row + 2) and album heading come first.
    MENU_BAR_HEIGHT + (row + 2.0) + row + row * (ix as f32 + 0.5)
}

const TRACK_X: f32 = 700.0;
const TRANSPORT_Y: f32 = HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT / 2.0;

fn playing(ui: &Harness) -> Option<String> {
    ui.read(|r| r.player().current().map(|t| t.title.clone()))
}

#[test]
fn double_click_plays_and_the_list_carries_on() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.click(TRACK_X, track_row_y(1));
    assert!(ui.read(|r| r.selected().is_some()));
    assert_eq!(playing(&ui), None);

    ui.double_click(TRACK_X, track_row_y(1));
    assert_eq!(playing(&ui).as_deref(), Some("Alpha 2"));
    assert_eq!(ui.audio.files(), ["02.flac"]);
    ui.screenshot("playing");

    ui.audio.finish_track();
    ui.advance(Duration::from_millis(300));
    assert_eq!(playing(&ui).as_deref(), Some("Alpha 3"));
}

#[test]
fn transport_buttons_and_menu_actions_drive_the_player() {
    let mut ui = Harness::new(library(), Theme::light());
    let button = |ix: usize| 8.0 + 12.0 + 26.0 * ix as f32;
    ui.click(button(2), TRANSPORT_Y); // play
    assert_eq!(playing(&ui).as_deref(), Some("Alpha 1"));
    ui.click(button(1), TRANSPORT_Y); // pause
    assert_eq!(ui.read(|r| r.player().state()), PlaybackState::Paused);
    ui.dispatch(menu::PlayPause);
    assert_eq!(ui.read(|r| r.player().state()), PlaybackState::Playing);
    ui.click(button(4), TRANSPORT_Y); // next
    assert_eq!(playing(&ui).as_deref(), Some("Alpha 2"));
    ui.click(button(3), TRANSPORT_Y); // previous
    assert_eq!(playing(&ui).as_deref(), Some("Alpha 1"));
    ui.click(button(0), TRANSPORT_Y); // stop
    assert_eq!(ui.read(|r| r.player().state()), PlaybackState::Stopped);
    ui.dispatch(menu::ToggleShuffle);
    assert!(ui.read(|r| r.player().shuffle()));
}

#[test]
fn the_desktop_media_controls_show_and_drive_the_player() {
    use mpris::{Command, PlaybackState as State, RepeatMode};
    let mut ui = Harness::new(library(), Theme::light());
    let title = |now: &mpris::Now| now.status.track.as_ref().map(|t| t.title.clone());

    // With nothing queued, play starts what the table shows.
    let now = ui.media(Command::PlayPause).unwrap();
    assert_eq!(now.status.state, State::Playing);
    assert_eq!(title(&now).as_deref(), Some("Alpha 1"));
    let track = now.status.track.unwrap();
    assert_eq!(track.length, Duration::from_secs(180));
    assert!(track.path.ends_with("01.flac"));

    let now = ui.media(Command::Next).unwrap();
    assert_eq!(title(&now).as_deref(), Some("Alpha 2"));
    let now = ui.media(Command::Previous).unwrap();
    assert_eq!(title(&now).as_deref(), Some("Alpha 1"));

    let now = ui.media(Command::Seek(Duration::from_secs(90))).unwrap();
    assert_eq!(now.position, Duration::from_secs(90));
    assert!(now.jumped);
    let now = ui.media(Command::Pause).unwrap();
    assert_eq!(now.status.state, State::Paused);
    assert!(!now.jumped);
    assert!(ui.media(Command::Pause).is_none(), "nothing changed");

    let now = ui.media(Command::Volume(0.5)).unwrap();
    assert_eq!(now.status.volume, 0.5);
    assert_eq!(ui.read(|r| r.player().volume()), 0.5);
    assert!(ui.media(Command::Shuffle(true)).unwrap().status.shuffle);
    let now = ui.media(Command::Repeat(RepeatMode::One)).unwrap();
    assert_eq!(now.status.repeat, RepeatMode::One);

    let now = ui.media(Command::Stop).unwrap();
    assert_eq!(now.status.state, State::Stopped);
    assert_eq!(now.status.track, None);
    assert!(now.status.can_play);
}

#[test]
fn dragging_the_sliders_seeks_and_sets_the_volume() {
    let mut ui = Harness::new(library(), Theme::light());
    ui.double_click(TRACK_X, track_row_y(0));
    ui.drag((400.0, TRANSPORT_Y), (WIDTH - 5.0, TRANSPORT_Y));
    assert_eq!(ui.read(|r| r.player().elapsed()), Duration::from_secs(180));

    let y = HEIGHT - STATUS_BAR_HEIGHT + 13.0;
    ui.drag((WIDTH - 20.0, y), (WIDTH - 63.0, y));
    let half = ui.audio.volume();
    assert!(half > 0.2 && half < 0.3, "{half}");
    ui.screenshot("volume");
    ui.drag((WIDTH - 63.0, y), (WIDTH - 200.0, y));
    assert_eq!(ui.read(|r| r.player().volume()), 0.0);
    assert_eq!(ui.audio.volume(), 0.0);
    // The volume drag ended, so moving on does not change it.
    ui.move_mouse(WIDTH - 10.0, y);
    assert_eq!(ui.audio.volume(), 0.0);
}

#[test]
fn the_volume_text_swaps_to_the_offsets_of_the_playing_track() {
    let mut ui = Harness::new(library(), Theme::light());
    let y = HEIGHT - STATUS_BAR_HEIGHT + 13.0;
    let text = (WIDTH - 63.0, y + 20.0);
    // The track slider is where the volume was, the album one left of it.
    let (track, album) = (WIDTH - 63.0, WIDTH - 63.0 - 122.0);
    let saved = |ui: &Harness| {
        let track = ui.read(|r| r.player().current().cloned()).unwrap();
        (track.album_gain_db, track.song_gain_db)
    };
    ui.click(text.0, text.1);
    // Nothing plays, so there is nothing to change.
    ui.click(track + 30.0, y);
    ui.double_click(TRACK_X, track_row_y(0));
    ui.screenshot("offsets-none");
    assert_eq!(saved(&ui), (None, None));

    // The album's offset is heard while its slider moves and saved after.
    ui.drag_hold((album, y), (album + 300.0, y));
    assert_eq!(ui.audio.gains(), [12.0]);
    assert_eq!(saved(&ui), (None, None));
    ui.drop_at((album + 300.0, y));
    assert_eq!(saved(&ui), (Some(12.0), None));

    // The track's own one takes over.
    ui.drag((track, y), (track - 300.0, y));
    assert_eq!(saved(&ui), (Some(12.0), Some(-12.0)));
    assert_eq!(ui.audio.gains(), [-12.0]);
    ui.screenshot("offsets");
    ui.click(track, y);
    assert_eq!(saved(&ui), (Some(12.0), Some(0.0)));
    ui.key("ctrl-z");
    assert_eq!(saved(&ui), (Some(12.0), Some(-12.0)));
    assert_eq!(ui.audio.gains(), [-12.0]);
    ui.right_click(track, y);
    assert_eq!(saved(&ui), (Some(12.0), None));
    assert_eq!(ui.audio.gains(), [12.0]);

    // Back to the volume, which was left alone.
    assert_eq!(ui.read(|r| r.player().volume()), 1.0);
    ui.click(text.0, text.1);
    ui.drag((track, y), (track - 300.0, y));
    assert_eq!(ui.read(|r| r.player().volume()), 0.0);
    assert_eq!(saved(&ui), (Some(12.0), None));
}

#[test]
fn library_filter_limits_the_table_and_what_plays() {
    let db = library();
    let soundtrack = {
        let conn = db.db().lock();
        let id = libraries::find_or_create(&conn, "Soundtrack").unwrap();
        let beta = core::scan::album_key("Beta", &["Bo".into()]);
        let beta = albums::by_key(&conn, &beta).unwrap().unwrap();
        conn.execute(
            "UPDATE track_libraries SET library_id = ?1
             WHERE track_id IN (SELECT id FROM tracks WHERE album_id = ?2)",
            [id, beta],
        )
        .unwrap();
        id
    };
    let mut ui = Harness::new(db, Theme::light());

    // ASMR, Audiobook, Music, Soundtrack.
    ui.key("ctrl-p");
    ui.screenshot("power-menu");
    ui.key("l");
    ui.key("4");
    assert_eq!(ui.read(|r| r.filter().library_ids.clone()), [soundtrack]);
    assert_eq!(ui.read(|r| r.tracks().len()), 2);
    // Nothing is in both, but some are in either.
    ui.key("3");
    assert_eq!(ui.read(|r| r.tracks().len()), 6);
    ui.key("o");
    assert_eq!(ui.read(|r| r.tracks().len()), 0);
    ui.screenshot("library-filter");
    ui.key("3");
    // Keys do not reach the track list behind it.
    ui.key("space");
    assert_eq!(playing(&ui), None);
    ui.key("escape");
    ui.key("3");
    assert_eq!(ui.read(|r| r.tracks().len()), 2);
    ui.screenshot("library-row");

    ui.dispatch(menu::ToggleShuffle);
    ui.dispatch(menu::PlayPause);
    for _ in 0..2 {
        assert!(playing(&ui).unwrap().starts_with("Beta"));
        ui.dispatch(menu::NextTrack);
    }
    assert_eq!(playing(&ui), None);

    // The row above the art panel opens it as well.
    let y = HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT - SIDEBAR_WIDTH - 11.0;
    ui.click(60.0, y);
    ui.key("a");
    assert_eq!(ui.read(|r| r.tracks().len()), 6);

    // Right click leaves a library out, also straight from wanted.
    let row = |ix: usize| {
        (
            WIDTH / 2.0,
            MENU_BAR_HEIGHT + 40.0 + 33.0 + 26.0 * ix as f32 + 13.0,
        )
    };
    let (x, y) = row(3);
    ui.right_click(x, y);
    assert_eq!(ui.read(|r| r.tracks().len()), 4);
    ui.click(x, y);
    assert_eq!(ui.read(|r| r.tracks().len()), 2);
    ui.right_click(x, y);
    assert_eq!(ui.read(|r| r.tracks().len()), 4);
    let filter = ui.read(|r| r.filter().clone());
    assert!(filter.library_ids.is_empty());
    assert_eq!(filter.excluded_library_ids, [soundtrack]);
    ui.key("a");
    assert_eq!(ui.read(|r| r.tracks().len()), 6);

    // Back to the first page, where 4 does nothing.
    ui.key("backspace");
    ui.key("4");
    assert_eq!(ui.read(|r| r.tracks().len()), 6);
    ui.key("ctrl-p");
    ui.key("space");
    assert!(playing(&ui).is_some());
}

#[test]
fn covers_are_drawn_in_the_table_and_the_panel() {
    let db = TempDb::new().unwrap();
    seed_album(&db, "Alpha", "Aki", 3);
    seed_album(&db, "Beta", "Bo", 1);
    let dir = album_dir(&db, "Alpha", "Aki");
    std::fs::create_dir_all(&dir).unwrap();
    // Large, with fine rings that alias badly unless scaled properly.
    image::RgbImage::from_fn(2000, 2000, |x, y| {
        let (dx, dy) = (x as f32 - 1000.0, y as f32 - 1000.0);
        let ring = ((dx * dx + dy * dy).sqrt() / 6.0).sin() > 0.0;
        image::Rgb(if ring { [220, 40, 40] } else { [250, 230, 220] })
    })
    .save(dir.join("cover.png"))
    .unwrap();

    let mut ui = Harness::new(db, Theme::light());
    let shot = image::open(ui.screenshot("covers")).unwrap().into_rgb8();
    let red = |x: f32, y: f32| {
        let pixel = shot.get_pixel((x * 2.0) as u32, (y * 2.0) as u32).0;
        pixel[0] > 200 && pixel[2] < 200
    };
    assert!(
        red(SIDEBAR_WIDTH + 84.0, track_row_y(0) + 60.0),
        "thumbnail"
    );
    assert!(
        red(134.0, HEIGHT - STATUS_BAR_HEIGHT - TRANSPORT_HEIGHT - 134.0),
        "panel"
    );
}
