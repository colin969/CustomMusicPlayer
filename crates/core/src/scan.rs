//! Library scanning.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::Connection;

use crate::db::Db;
use crate::db::dao::albums::{self, AlbumUpsert};
use crate::db::dao::libraries;
use crate::db::dao::tracks::{self, TrackUpsert};
use crate::metadata;

/// Audio file extensions picked up by the scanner (lowercase, without dot).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "flac", "mp3", "ogg", "opus", "m4a", "aac", "wav", "ape", "wv",
];

const DENY_DIRS: &[&str] = &[".git", "$RECYCLE.BIN"];

/// Normalizes an album identity component: trims, lowercases and collapses
/// internal whitespace runs to a single space.
fn normalize(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Stable album identity per PLAN §4.3: `normalize(title) || NUL ||
/// sorted(normalized album artist names) joined with NUL`.
pub fn album_key(title: &str, album_artists: &[String]) -> String {
    let mut artists: Vec<String> = album_artists.iter().map(|name| normalize(name)).collect();
    artists.sort();
    let mut key = normalize(title);
    for artist in artists {
        key.push('\0');
        key.push_str(&artist);
    }
    key
}

/// Counters summarizing a scan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScanStats {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub missing: usize,
}

/// Progress events emitted during a scan.
#[derive(Debug, Clone)]
pub enum ScanEvent {
    Started {
        total: usize,
    },
    Progress {
        scanned: usize,
        total: usize,
        path: PathBuf,
    },
    Added {
        path: PathBuf,
    },
    Updated {
        path: PathBuf,
    },
    Missing {
        path: PathBuf,
    },
    Finished {
        stats: ScanStats,
    },
}

struct ExistingTrack {
    id: i64,
    mtime_ms: i64,
    size_bytes: i64,
    missing: bool,
}

/// Walks `roots`, synchronizes the database with the files on disk and returns
/// the scan counters.
pub fn scan(
    roots: &[PathBuf],
    db: &Db,
    progress: Option<&Sender<ScanEvent>>,
) -> anyhow::Result<ScanStats> {
    let candidates = collect_candidates(roots);
    let total = candidates.len();
    emit(progress, ScanEvent::Started { total });

    let conn = db.lock();
    let existing = load_existing(&conn)?;
    let music_id = libraries::find_or_create(&conn, "Music")?;

    let mut stats = ScanStats::default();
    let now = now_ms();

    for (index, path) in candidates.iter().enumerate() {
        let scanned = index + 1;
        let path_str = path.to_string_lossy().into_owned();
        let fs_meta =
            fs::metadata(path).with_context(|| format!("failed to stat {}", path.display()))?;
        let mtime = mtime_ms(&fs_meta);
        let size = fs_meta.len() as i64;

        let existing_row = existing.get(&path_str);
        let unchanged = matches!(
            existing_row,
            Some(row) if !row.missing && row.mtime_ms == mtime && row.size_bytes == size
        );

        if unchanged {
            stats.unchanged += 1;
        } else {
            let meta = metadata::read(path)?;
            let album_id = upsert_album(&conn, &meta, music_id)?;
            let added_at = match existing_row {
                Some(row) => tracks::find_by_id(&conn, row.id)?
                    .map(|track| track.added_at)
                    .unwrap_or(now),
                None => now,
            };
            let upsert = build_track_upsert(path, &meta, album_id, mtime, size, added_at, now);
            match existing_row {
                Some(row) => {
                    tracks::update(&conn, row.id, &upsert)?;
                    stats.updated += 1;
                    emit(progress, ScanEvent::Updated { path: path.clone() });
                }
                None => {
                    tracks::insert(&conn, &upsert)?;
                    stats.added += 1;
                    emit(progress, ScanEvent::Added { path: path.clone() });
                }
            }
        }

        emit(
            progress,
            ScanEvent::Progress {
                scanned,
                total,
                path: path.clone(),
            },
        );
    }

    let mut missing_paths: Vec<&String> = existing
        .iter()
        .filter(|(path_str, row)| !row.missing && !Path::new(path_str.as_str()).is_file())
        .map(|(path_str, _)| path_str)
        .collect();
    missing_paths.sort();
    for path_str in missing_paths {
        let row = &existing[path_str];
        tracks::mark_missing(&conn, row.id, true)?;
        stats.missing += 1;
        emit(
            progress,
            ScanEvent::Missing {
                path: PathBuf::from(path_str),
            },
        );
    }

    drop(conn);
    emit(
        progress,
        ScanEvent::Finished {
            stats: stats.clone(),
        },
    );
    Ok(stats)
}

fn upsert_album(
    conn: &Connection,
    meta: &metadata::TrackMetadata,
    music_id: i64,
) -> anyhow::Result<i64> {
    let title = if meta.album.trim().is_empty() {
        "Unknown Album".to_string()
    } else {
        meta.album.clone()
    };
    let album_artists = if !meta.album_artists.is_empty() {
        meta.album_artists.clone()
    } else if !meta.artists.is_empty() {
        meta.artists.clone()
    } else {
        vec!["Unknown Artist".to_string()]
    };
    let upsert = AlbumUpsert {
        key: album_key(&title, &album_artists),
        title,
        year: meta.year,
        genre: non_empty(&meta.genre),
        album_gain_db: None,
        cover_path: None,
        cover_hash: None,
        album_artists,
        libraries: vec![music_id],
    };
    albums::find_or_create(conn, &upsert)
}

fn build_track_upsert(
    path: &Path,
    meta: &metadata::TrackMetadata,
    album_id: i64,
    mtime: i64,
    size: i64,
    added_at: i64,
    now: i64,
) -> TrackUpsert {
    let mut track_artists = Vec::new();
    for name in &meta.artists {
        track_artists.push(("artist".to_string(), name.clone()));
    }
    for name in &meta.composers {
        track_artists.push(("composer".to_string(), name.clone()));
    }
    for name in &meta.performers {
        track_artists.push(("performer".to_string(), name.clone()));
    }
    let join_opt = |values: &[String]| -> Option<String> {
        if values.is_empty() {
            None
        } else {
            Some(values.join("; "))
        }
    };
    TrackUpsert {
        path: path.to_string_lossy().into_owned(),
        dir: path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        filename: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        album_id: Some(album_id),
        title: meta.title.clone(),
        track_number: meta.track_number.map(|n| n as i32),
        total_tracks: meta.total_tracks.map(|n| n as i32),
        disc_number: meta.disc_number.map(|n| n as i32),
        total_discs: meta.total_discs.map(|n| n as i32),
        year: meta.year,
        genre: non_empty(&meta.genre),
        composer: join_opt(&meta.composers),
        performer: join_opt(&meta.performers),
        comment: non_empty(&meta.comment),
        bitrate: Some(meta.bitrate as i64),
        sample_rate: Some(meta.sample_rate as i64),
        channels: Some(meta.channels as i32),
        duration_ms: Some(meta.duration_ms as i64),
        codec: non_empty(&meta.codec),
        song_gain_db: None,
        mtime_ms: Some(mtime),
        size_bytes: Some(size),
        missing: false,
        added_at,
        updated_at: now,
        track_artists,
    }
}

fn non_empty(value: &str) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn load_existing(conn: &Connection) -> anyhow::Result<HashMap<String, ExistingTrack>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, COALESCE(mtime_ms, 0), COALESCE(size_bytes, 0), missing FROM tracks",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(1)?,
            ExistingTrack {
                id: row.get(0)?,
                mtime_ms: row.get(2)?,
                size_bytes: row.get(3)?,
                missing: row.get(4)?,
            },
        ))
    })?;
    let mut map = HashMap::new();
    for row in rows {
        let (path, track) = row?;
        map.insert(path, track);
    }
    Ok(map)
}

fn collect_candidates(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = BTreeSet::new();
    let mut visited = HashSet::new();
    for root in roots {
        let Ok(meta) = fs::metadata(root) else {
            continue;
        };
        if meta.is_file() {
            consider_file(root, &mut candidates);
        } else if meta.is_dir() {
            walk_dir(root, &mut visited, &mut candidates);
        }
    }
    candidates.into_iter().collect()
}

fn walk_dir(dir: &Path, visited: &mut HashSet<PathBuf>, out: &mut BTreeSet<PathBuf>) {
    let Ok(canonical) = fs::canonicalize(dir) else {
        return;
    };
    if !visited.insert(canonical) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = if file_type.is_symlink() {
            fs::metadata(&path)
                .map(|meta| meta.is_dir())
                .unwrap_or(false)
        } else {
            file_type.is_dir()
        };
        if is_dir {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_hidden_or_denied(&name) {
                continue;
            }
            walk_dir(&path, visited, out);
        } else if has_audio_extension(&path) {
            consider_file(&path, out);
        }
    }
}

fn consider_file(path: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(canonical) = fs::canonicalize(path) else {
        return;
    };
    match fs::metadata(&canonical) {
        Ok(meta) if meta.is_file() => {
            out.insert(canonical);
        }
        _ => {}
    }
}

fn has_audio_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_lowercase())
        .is_some_and(|ext| AUDIO_EXTENSIONS.contains(&ext.as_str()))
}

fn is_hidden_or_denied(name: &str) -> bool {
    name.starts_with('.')
        || DENY_DIRS
            .iter()
            .any(|denied| name.eq_ignore_ascii_case(denied))
}

fn emit(progress: Option<&Sender<ScanEvent>>, event: ScanEvent) {
    if let Some(sender) = progress {
        let _ = sender.send(event);
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::db::dao::{albums, libraries, tracks};
    use std::sync::mpsc;

    const TONE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.flac");
    const SECOND: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/second.mp3");

    fn copy_fixture(src: &str, dest: &Path) {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::copy(src, dest).expect("copy fixture");
    }

    fn canonical_string(path: &Path) -> String {
        fs::canonicalize(path)
            .expect("canonicalize")
            .to_string_lossy()
            .into_owned()
    }

    fn track_count(conn: &Connection) -> anyhow::Result<i64> {
        Ok(conn.query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))?)
    }

    #[test]
    fn album_key_normalizes_title_and_sorts_album_artists() {
        assert_eq!(
            album_key("  Test   Album ", &["B".to_string(), "A".to_string()]),
            "test album\0a\0b"
        );
        assert_eq!(album_key("X", &[]), "x");
        assert_eq!(
            album_key("T", &["  Zed ".to_string(), "ALPHA".to_string()]),
            "t\0alpha\0zed"
        );
    }

    #[test]
    fn first_scan_inserts_tracks_and_attaches_music_library() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let flac = root.join("Artist").join("Album").join("track.flac");
        let mp3 = root.join("Other").join("other.mp3");
        copy_fixture(TONE, &flac);
        copy_fixture(SECOND, &mp3);

        let (tx, rx) = mpsc::channel();
        let stats = scan(&[root.clone()], tmp.db(), Some(&tx))?;
        assert_eq!(stats.added, 2);
        assert_eq!(stats.updated, 0);
        assert_eq!(stats.unchanged, 0);
        assert_eq!(stats.missing, 0);

        let events: Vec<ScanEvent> = rx.try_iter().collect();
        assert!(matches!(
            events.first(),
            Some(ScanEvent::Started { total: 2 })
        ));
        match events.last() {
            Some(ScanEvent::Finished { stats: finished }) => assert_eq!(*finished, stats),
            other => panic!("expected Finished event, got {other:?}"),
        }
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ScanEvent::Added { .. }))
                .count(),
            2
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ScanEvent::Progress { .. }))
                .count(),
            2
        );

        let conn = tmp.db().lock();
        assert_eq!(track_count(&conn)?, 2);

        let flac_path = canonical_string(&flac);
        let mp3_path = canonical_string(&mp3);
        let flac_track = tracks::find_by_path(&conn, &flac_path)?.expect("flac track");
        let mp3_track = tracks::find_by_path(&conn, &mp3_path)?.expect("mp3 track");
        assert_eq!(flac_track.title, "Tone One");
        assert_eq!(flac_track.genre.as_deref(), Some("Rock; Jazz"));
        assert_eq!(flac_track.composer.as_deref(), Some("Comp One; Comp Two"));
        assert_eq!(flac_track.performer.as_deref(), Some("Perf One"));
        assert_eq!(flac_track.comment.as_deref(), Some("Tone fixture comment"));
        assert_eq!(
            tracks::artists_for(&conn, flac_track.id, "artist")?,
            ["C", "D"]
        );
        assert_eq!(
            tracks::artists_for(&conn, flac_track.id, "composer")?,
            ["Comp One", "Comp Two"]
        );
        assert_eq!(
            tracks::artists_for(&conn, flac_track.id, "performer")?,
            ["Perf One"]
        );
        assert_eq!(mp3_track.title, "Second Song");
        assert!(!flac_track.missing);
        assert!(!mp3_track.missing);

        assert!(flac_track.album_id.is_some());
        assert_ne!(flac_track.album_id, mp3_track.album_id);

        let music_id = libraries::find_or_create(&conn, "Music")?;
        let mut stmt = conn.prepare("SELECT id FROM albums")?;
        let album_ids: Vec<i64> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        assert_eq!(album_ids.len(), 2);
        for album_id in album_ids {
            assert!(albums::libraries_for(&conn, album_id)?.contains(&music_id));
        }
        Ok(())
    }

    #[test]
    fn second_scan_skips_unchanged_tracks() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let flac = root.join("Artist").join("Album").join("track.flac");
        let mp3 = root.join("Other").join("other.mp3");
        copy_fixture(TONE, &flac);
        copy_fixture(SECOND, &mp3);

        let first = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(first.added, 2);

        let second = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(
            second,
            ScanStats {
                added: 0,
                updated: 0,
                unchanged: 2,
                missing: 0,
            }
        );

        let conn = tmp.db().lock();
        assert_eq!(track_count(&conn)?, 2);
        Ok(())
    }

    #[test]
    fn edited_file_updates_existing_track() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let flac = root.join("Artist").join("Album").join("track.flac");
        let mp3 = root.join("Other").join("other.mp3");
        copy_fixture(TONE, &flac);
        copy_fixture(SECOND, &mp3);

        let first = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(first.added, 2);

        let flac_path = canonical_string(&flac);
        let (old_size, old_updated_at, old_added_at) = {
            let conn = tmp.db().lock();
            let track = tracks::find_by_path(&conn, &flac_path)?.expect("track");
            (track.size_bytes, track.updated_at, track.added_at)
        };

        std::thread::sleep(std::time::Duration::from_millis(5));
        metadata::write(
            &flac,
            &metadata::TagEdits {
                title: Some("Edited Title With A Much Longer Name".to_owned()),
                ..metadata::TagEdits::default()
            },
        )?;
        let new_size = fs::metadata(&flac)?.len() as i64;

        let (tx, rx) = mpsc::channel();
        let second = scan(&[root.clone()], tmp.db(), Some(&tx))?;
        assert_eq!(second.updated, 1);
        assert_eq!(second.added, 0);
        assert_eq!(second.unchanged, 1);
        assert_eq!(second.missing, 0);
        assert_eq!(
            rx.try_iter()
                .filter(|event| matches!(event, ScanEvent::Updated { .. }))
                .count(),
            1
        );

        let conn = tmp.db().lock();
        assert_eq!(track_count(&conn)?, 2);
        let track = tracks::find_by_path(&conn, &flac_path)?.expect("track");
        assert_ne!(track.size_bytes, old_size);
        assert_eq!(track.size_bytes, Some(new_size));
        assert_eq!(track.title, "Edited Title With A Much Longer Name");
        assert_eq!(track.added_at, old_added_at);
        assert!(track.updated_at >= old_updated_at);
        assert!(!track.missing);
        Ok(())
    }

    #[test]
    fn deleted_file_is_marked_missing_not_deleted() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let flac = root.join("Artist").join("Album").join("track.flac");
        let mp3 = root.join("Other").join("other.mp3");
        copy_fixture(TONE, &flac);
        copy_fixture(SECOND, &mp3);

        let first = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(first.added, 2);

        let mp3_path = canonical_string(&mp3);
        fs::remove_file(&mp3)?;

        let (tx, rx) = mpsc::channel();
        let second = scan(&[root.clone()], tmp.db(), Some(&tx))?;
        assert_eq!(second.missing, 1);
        assert_eq!(second.added, 0);
        assert_eq!(second.updated, 0);
        assert_eq!(second.unchanged, 1);
        assert_eq!(
            rx.try_iter()
                .filter(|event| matches!(event, ScanEvent::Missing { .. }))
                .count(),
            1
        );

        let conn = tmp.db().lock();
        assert_eq!(track_count(&conn)?, 2);
        let track = tracks::find_by_path(&conn, &mp3_path)?.expect("row kept");
        assert!(track.missing);

        // A third scan does not re-count the already-missing file.
        drop(conn);
        let third = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(third.missing, 0);
        assert_eq!(third.unchanged, 1);
        Ok(())
    }

    #[test]
    fn new_album_gets_music_library() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let flac = root.join("Artist").join("Album").join("track.flac");
        copy_fixture(TONE, &flac);

        let first = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(first.added, 1);

        let mp3 = root
            .join("Other Artist")
            .join("Other Album")
            .join("other.mp3");
        copy_fixture(SECOND, &mp3);
        let second = scan(&[root.clone()], tmp.db(), None)?;
        assert_eq!(second.added, 1);
        assert_eq!(second.unchanged, 1);

        let conn = tmp.db().lock();
        let music_id = libraries::find_or_create(&conn, "Music")?;

        let mp3_path = canonical_string(&mp3);
        let mp3_track = tracks::find_by_path(&conn, &mp3_path)?.expect("mp3 track");
        let album_id = mp3_track.album_id.expect("album id");
        assert!(albums::libraries_for(&conn, album_id)?.contains(&music_id));

        let flac_path = canonical_string(&flac);
        let flac_track = tracks::find_by_path(&conn, &flac_path)?.expect("flac track");
        assert_ne!(flac_track.album_id, Some(album_id));
        Ok(())
    }
}
