//! Speed with a large library: 20,000 real files in 1,600 albums by 300
//! artists. Not part of the normal run; see T27 in docs/TASKS.md.
//!
//! cargo test --release -p app --test large -- --ignored --nocapture

mod common;

use app::theme::Theme;
use app::ui::MENU_BAR_HEIGHT;
use common::Harness;
use core::db::TempDb;
use core::metadata::{self, TagEdits};
use core::{query, scan};
use std::path::Path;
use std::time::{Duration, Instant};

const ALBUMS: usize = 1_600;
const TRACKS: usize = 20_000;
const ARTISTS: usize = 300;

fn generate(root: &Path) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/tone.flac");
    let fixture = &fixture;
    std::thread::scope(|threads| {
        for worker in 0..4 {
            threads.spawn(move || {
                for n in (worker..TRACKS).step_by(4) {
                    let album = n % ALBUMS;
                    let artist = format!("Artist {:03}", album % ARTISTS);
                    let dir = root.join(&artist).join(format!("Album {album:04}"));
                    std::fs::create_dir_all(&dir).unwrap();
                    let path = dir.join(format!("{n:05}.flac"));
                    std::fs::copy(fixture, &path).unwrap();
                    let tags = TagEdits {
                        title: Some(format!("Track {n:05}")),
                        artists: Some(artist.clone()),
                        album: Some(format!("Album {album:04}")),
                        album_artists: Some(artist),
                        track_number: Some(Some((n / ALBUMS + 1) as u32)),
                        ..Default::default()
                    };
                    metadata::write(&path, &tags).unwrap();
                }
            });
        }
    });
}

fn time<R>(what: &str, target_ms: u64, slow: &mut Vec<String>, f: impl FnOnce() -> R) -> R {
    let start = Instant::now();
    let result = f();
    let took = start.elapsed();
    println!(
        "{what:<34} {:>9.1} ms   (target {target_ms})",
        took.as_secs_f64() * 1e3
    );
    if took > Duration::from_millis(target_ms) {
        slow.push(format!("{what}: {took:?}"));
    }
    result
}

#[test]
#[ignore = "takes about a minute; run it in release"]
fn a_large_library_stays_fast() {
    let mut slow = Vec::new();
    let slow = &mut slow;
    let db = TempDb::new().unwrap();
    let root = db.dir().join("music");
    generate(&root);
    let roots = [root];

    let stats = time("first scan", 60_000, slow, || {
        scan::scan(&roots, db.db(), None).unwrap()
    });
    assert_eq!(stats.added, TRACKS);
    let stats = time("rescan, nothing changed", 2_000, slow, || {
        scan::scan(&roots, db.db(), None).unwrap()
    });
    assert_eq!(stats.unchanged, TRACKS);

    let all = Default::default();
    time("  query: all tracks", 150, slow, || {
        query::tracks(db.db(), &all).unwrap()
    });
    time("  query: artists", 50, slow, || {
        query::artists(db.db(), &all).unwrap()
    });
    time("  query: albums", 50, slow, || {
        query::albums(db.db(), &all).unwrap()
    });

    let mut ui = time("open the window", 1_000, slow, || {
        Harness::new(db, Theme::light())
    });
    assert_eq!(ui.read(|r| r.tracks().len()), TRACKS);
    let artist = |ix: usize| MENU_BAR_HEIGHT + 22.0 + 22.0 * (ix as f32 + 0.5);
    time("filter by an artist", 200, slow, || {
        ui.click(60.0, artist(2))
    });
    time("show everything again", 300, slow, || {
        ui.click(60.0, artist(0))
    });
    assert_eq!(ui.read(|r| r.tracks().len()), TRACKS);
    time("scroll, per 100 steps", 1_600, slow, || {
        for _ in 0..100 {
            ui.scroll_down(700.0, 400.0, 120.0);
        }
    });
    time("select all", 100, slow, || ui.key("ctrl-a"));
    time("jump to the end", 100, slow, || ui.key("end"));
    time("one arrow key", 32, slow, || ui.key("up"));
    time("one player poll", 16, slow, || {
        ui.advance(Duration::from_millis(250))
    });
    ui.double_click(700.0, 400.0);
    time("next track", 50, slow, || {
        ui.dispatch(app::ui::menu::NextTrack)
    });
    assert!(slow.is_empty(), "too slow: {slow:#?}");
}
