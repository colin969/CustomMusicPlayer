//! Library scanning.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
    /// Known files found under another path.
    pub moved: usize,
    /// Files that could not be read; they are skipped, not fatal.
    pub failed: usize,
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
    Failed {
        path: PathBuf,
        error: String,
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

    let existing = load_existing(&db.lock())?;
    let found: HashSet<_> = candidates
        .iter()
        .map(|path| path.to_string_lossy())
        .collect();
    // Tracks whose file is gone, by size: a new file may be one of them.
    let mut gone: HashMap<i64, Vec<i64>> = HashMap::new();
    for (path, row) in &existing {
        if !found.contains(path.as_str()) && !Path::new(path).exists() {
            gone.entry(row.size_bytes).or_default().push(row.id);
        }
    }
    let mut maybe_moved = Vec::new();

    let mut stats = ScanStats::default();
    let now = now_ms();

    for (index, path) in candidates.iter().enumerate() {
        let existing_row = existing.get(path.to_string_lossy().as_ref());
        // File IO happens without the database lock.
        match read_if_changed(path, existing_row) {
            Ok(None) => stats.unchanged += 1,
            Ok(Some(file)) if existing_row.is_none() && gone.contains_key(&file.size) => {
                maybe_moved.push((path, file));
            }
            Ok(Some(file)) => {
                store_file(db, path, &file, existing_row, now)?;
                if existing_row.is_some() {
                    stats.updated += 1;
                    emit(progress, ScanEvent::Updated { path: path.clone() });
                } else {
                    stats.added += 1;
                    emit(progress, ScanEvent::Added { path: path.clone() });
                }
            }
            Err(err) => {
                stats.failed += 1;
                emit(
                    progress,
                    ScanEvent::Failed {
                        path: path.clone(),
                        error: format!("{err:#}"),
                    },
                );
            }
        }

        emit(
            progress,
            ScanEvent::Progress {
                scanned: index + 1,
                total,
                path: path.clone(),
            },
        );
    }

    let moved = store_moved(db, maybe_moved, &gone, now, &mut stats, progress)?;

    // Deleted, or in a folder that is no longer part of the library. Hidden
    // rather than removed, so offsets and playlists survive its return.
    let mut missing_paths: Vec<&String> = existing
        .iter()
        .filter(|(path_str, row)| {
            !row.missing && !found.contains(path_str.as_str()) && !moved.contains(&row.id)
        })
        .map(|(path_str, _)| path_str)
        .collect();
    missing_paths.sort();
    for path_str in missing_paths {
        let row = &existing[path_str];
        tracks::mark_missing(&db.lock(), row.id, true)?;
        stats.missing += 1;
        emit(
            progress,
            ScanEvent::Missing {
                path: PathBuf::from(path_str),
            },
        );
    }

    emit(
        progress,
        ScanEvent::Finished {
            stats: stats.clone(),
        },
    );
    Ok(stats)
}

/// Gives moved or renamed files back their track, and with it playlists and
/// offsets. Files that are not certainly one of the `gone` tracks are added as
/// new ones. Returns the ids of the tracks that were found again.
fn store_moved(
    db: &Db,
    files: Vec<(&PathBuf, ScannedFile)>,
    gone: &HashMap<i64, Vec<i64>>,
    now: i64,
    stats: &mut ScanStats,
    progress: Option<&Sender<ScanEvent>>,
) -> anyhow::Result<HashSet<i64>> {
    let mut moved: Vec<(i64, &Path, &ScannedFile)> = Vec::new();
    let mut new = Vec::new();
    {
        let mut matches = Vec::new();
        let mut claims: HashMap<i64, usize> = HashMap::new();
        for (_, file) in &files {
            let conn = db.lock();
            let mut same = Vec::new();
            for &id in gone.get(&file.size).into_iter().flatten() {
                if is_same_track(&conn, id, file)? {
                    *claims.entry(id).or_default() += 1;
                    same.push(id);
                }
            }
            matches.push(same);
        }
        for ((path, file), same) in files.iter().zip(matches) {
            match same.as_slice() {
                [id] if claims[id] == 1 => moved.push((*id, path.as_path(), file)),
                _ => new.push((*path, file)),
            }
        }
    }
    // The tags are the same, so the album is too, and the files can go one by
    // one. The window may use the database in between.
    for file in &moved {
        store_changed(&db.lock(), &[*file], now)?;
    }
    for (path, file) in new {
        store_file(db, path, file, None, now)?;
        stats.added += 1;
        emit(progress, ScanEvent::Added { path: path.clone() });
    }
    stats.moved = moved.len();
    for (_, path, _) in &moved {
        emit(
            progress,
            ScanEvent::Updated {
                path: path.to_path_buf(),
            },
        );
    }
    Ok(moved.iter().map(|(id, ..)| *id).collect())
}

fn is_same_track(conn: &Connection, id: i64, file: &ScannedFile) -> anyhow::Result<bool> {
    let Some(track) = tracks::find_by_id(conn, id)? else {
        return Ok(false);
    };
    let Some(album_id) = track.album_id else {
        return Ok(false);
    };
    let (title, album_artists) = album_identity(&file.meta);
    let new = build_track_upsert(Path::new(""), &file.meta, album_id, 0, file.size, 0, 0);
    Ok(track.size_bytes == new.size_bytes
        && track.duration_ms == new.duration_ms
        && track.title == new.title
        && track.track_number == new.track_number
        && track.disc_number == new.disc_number
        && track.year == new.year
        && track.composer == new.composer
        && track.codec == new.codec
        && tracks::artists_for(conn, id, "artist")? == file.meta.artists
        && albums::by_key(conn, &album_key(&title, &album_artists))? == Some(album_id))
}

pub(crate) struct ScannedFile {
    pub meta: metadata::TrackMetadata,
    pub mtime: i64,
    pub size: i64,
}

/// Modification time and size, as stored for change detection.
pub(crate) fn file_stamp(path: &Path) -> anyhow::Result<(i64, i64)> {
    let info = fs::metadata(path).with_context(|| format!("failed to stat {}", path.display()))?;
    Ok((mtime_ms(&info), info.len() as i64))
}

/// Reads the file's tags, or returns `None` when its mtime and size still
/// match the indexed row.
fn read_if_changed(
    path: &Path,
    existing: Option<&ExistingTrack>,
) -> anyhow::Result<Option<ScannedFile>> {
    let fs_meta =
        fs::metadata(path).with_context(|| format!("failed to stat {}", path.display()))?;
    let mtime = mtime_ms(&fs_meta);
    let size = fs_meta.len() as i64;
    if existing.is_some_and(|row| !row.missing && row.mtime_ms == mtime && row.size_bytes == size) {
        return Ok(None);
    }
    let meta = metadata::read(path)?;
    Ok(Some(ScannedFile { meta, mtime, size }))
}

/// Reads a file whether or not it changed.
pub(crate) fn read_file(path: &Path) -> anyhow::Result<ScannedFile> {
    read_if_changed(path, None)?.context("file was not read")
}

/// Writes one scanned file, holding the database lock only for that file so
/// the UI can query between files.
fn store_file(
    db: &Db,
    path: &Path,
    file: &ScannedFile,
    existing: Option<&ExistingTrack>,
    now: i64,
) -> anyhow::Result<()> {
    let conn = db.lock();
    match existing {
        Some(row) => store_changed(&conn, &[(row.id, path, file)], now),
        None => {
            let (title, album_artists) = album_identity(&file.meta);
            let album_id = create_album(&conn, &file.meta, title, album_artists, None)?;
            let upsert =
                build_track_upsert(path, &file.meta, album_id, file.mtime, file.size, now, now);
            // Along with the rest of its album, unless that is mixed.
            let libraries = match tracks::common_libraries(&conn, album_id)? {
                Some(libraries) => libraries,
                None => libraries::default_id(&conn)?.into_iter().collect(),
            };
            let id = tracks::insert(&conn, &upsert)?;
            tracks::set_libraries(&conn, id, &libraries)
        }
    }
}

/// Updates known tracks after their files changed. Tracks whose album was
/// renamed should come in one call: if that is the whole album, it keeps its
/// identity instead of being replaced by a new one.
pub(crate) fn store_changed(
    conn: &Connection,
    files: &[(i64, &Path, &ScannedFile)],
    now: i64,
) -> anyhow::Result<()> {
    // (old album, new key) -> tracks
    let mut moves: BTreeMap<(Option<i64>, String), Vec<usize>> = BTreeMap::new();
    let mut before = Vec::new();
    for (ix, (id, _, file)) in files.iter().enumerate() {
        let track = tracks::find_by_id(conn, *id)?.context("track is not in the library")?;
        let (title, album_artists) = album_identity(&file.meta);
        moves
            .entry((track.album_id, album_key(&title, &album_artists)))
            .or_default()
            .push(ix);
        before.push(track);
    }
    for ((old_album, key), members) in &moves {
        let meta = &files[members[0]].2.meta;
        let (title, album_artists) = album_identity(meta);
        let target = albums::by_key(conn, key)?;
        let track_count = |album: i64| -> anyhow::Result<usize> {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM tracks WHERE album_id = ?1",
                [album],
                |row| row.get::<_, i64>(0),
            )? as usize)
        };
        let album_id = match (*old_album, target) {
            // Same identity; spelling or capitals may still differ.
            (Some(old), Some(target)) if old == target => {
                albums::rename(conn, old, key, &title, &album_artists)?;
                old
            }
            (_, Some(target)) => target,
            (Some(old), None) if track_count(old)? == members.len() => {
                albums::rename(conn, old, key, &title, &album_artists)?;
                old
            }
            (old, None) => create_album(conn, meta, title, album_artists, old)?,
        };
        for &ix in members {
            let (id, path, file) = files[ix];
            let mut upsert =
                build_track_upsert(path, &file.meta, album_id, file.mtime, file.size, now, now);
            upsert.added_at = before[ix].added_at;
            upsert.song_gain_db = before[ix].song_gain_db;
            tracks::update(conn, id, &upsert)?;
        }
        if let Some(old) = old_album {
            albums::delete_if_empty(conn, *old)?;
        }
    }
    Ok(())
}

/// Album title and artists, with stand-ins for missing tags.
fn album_identity(meta: &metadata::TrackMetadata) -> (String, Vec<String>) {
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
    (title, album_artists)
}

/// Finds or creates an album. A new one split off from `parent` starts with
/// its volume offset.
fn create_album(
    conn: &Connection,
    meta: &metadata::TrackMetadata,
    title: String,
    album_artists: Vec<String>,
    parent: Option<i64>,
) -> anyhow::Result<i64> {
    let album_gain_db = match parent {
        Some(parent) => albums::by_id(conn, parent)?.and_then(|album| album.album_gain_db),
        None => None,
    };
    let upsert = AlbumUpsert {
        key: album_key(&title, &album_artists),
        title,
        year: meta.year,
        genre: non_empty(&meta.genre),
        album_gain_db,
        cover_path: None,
        cover_hash: None,
        album_artists,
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

pub(crate) fn now_ms() -> i64 {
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
    use crate::db::dao::{libraries, tracks};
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
    fn unreadable_file_is_reported_and_does_not_stop_the_scan() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        copy_fixture(TONE, &root.join("a.flac"));
        fs::write(root.join("b-corrupt.flac"), b"not audio")?;
        copy_fixture(SECOND, &root.join("c.mp3"));

        let (tx, rx) = mpsc::channel();
        let stats = scan(&[root], tmp.db(), Some(&tx))?;
        assert_eq!((stats.added, stats.failed), (2, 1));
        assert!(rx.try_iter().any(|event| matches!(
            event,
            ScanEvent::Failed { path, .. } if path.ends_with("b-corrupt.flac")
        )));
        Ok(())
    }

    #[test]
    fn database_is_usable_while_a_scan_runs() -> anyhow::Result<()> {
        const FILES: i64 = 300;
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        for n in 0..FILES {
            copy_fixture(TONE, &root.join(format!("{n}.flac")));
        }

        let (tx, rx) = mpsc::channel();
        let db = tmp.db().clone();
        let worker = std::thread::spawn(move || scan(&[root], &db, Some(&tx)));
        rx.iter()
            .find(|event| matches!(event, ScanEvent::Added { .. }))
            .expect("a file is added");
        let seen = track_count(&tmp.db().lock())?;
        assert!(seen < FILES, "query had to wait for the whole scan");
        assert_eq!(worker.join().unwrap()?.added as i64, FILES);
        Ok(())
    }

    #[test]
    fn rescanning_a_changed_file_keeps_its_gain_offset() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        let file = root.join("a.flac");
        copy_fixture(TONE, &file);
        scan(&[root.clone()], tmp.db(), None)?;
        tmp.db()
            .lock()
            .execute("UPDATE tracks SET song_gain_db = -4.5, mtime_ms = 0", [])?;

        assert_eq!(scan(&[root], tmp.db(), None)?.updated, 1);
        let gain: Option<f64> =
            tmp.db()
                .lock()
                .query_row("SELECT song_gain_db FROM tracks", [], |row| row.get(0))?;
        assert_eq!(gain, Some(-4.5));
        Ok(())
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
        for id in [flac_track.id, mp3_track.id] {
            assert_eq!(tracks::libraries_for(&conn, id)?, [music_id]);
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
                failed: 0,
                moved: 0,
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
    fn moved_files_keep_their_track_but_copies_and_twins_do_not() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let db = tmp.db();
        let root = fs::canonicalize(tmp.dir())?.join("music");
        copy_fixture(TONE, &root.join("old/a.flac"));
        copy_fixture(SECOND, &root.join("old/b.mp3"));
        let roots = [root.clone()];
        scan(&roots, db, None)?;
        let id = |name: &str| -> anyhow::Result<Option<i64>> {
            let path = root.join(name);
            let track = tracks::find_by_path(&db.lock(), &path.to_string_lossy())?;
            Ok(track.filter(|track| !track.missing).map(|track| track.id))
        };
        let (a, b) = (id("old/a.flac")?.unwrap(), id("old/b.mp3")?.unwrap());
        tracks::set_gain(&db.lock(), a, Some(-4.0))?;
        let album = tracks::find_by_id(&db.lock(), a)?.unwrap().album_id;

        // A renamed folder and a renamed file.
        fs::rename(root.join("old"), root.join("new"))?;
        fs::rename(root.join("new/a.flac"), root.join("new/first.flac"))?;
        let stats = scan(&roots, db, None)?;
        assert_eq!((stats.moved, stats.added, stats.missing), (2, 0, 0));
        assert_eq!(id("new/first.flac")?, Some(a));
        assert_eq!(id("new/b.mp3")?, Some(b));
        let track = tracks::find_by_id(&db.lock(), a)?.unwrap();
        assert_eq!((track.song_gain_db, track.album_id), (Some(-4.0), album));

        // A copy is a second track.
        copy_fixture(TONE, &root.join("copy.flac"));
        let stats = scan(&roots, db, None)?;
        assert_eq!((stats.moved, stats.added), (0, 1));
        let copy = id("copy.flac")?.unwrap();
        assert_ne!(copy, a);

        // Two identical files that both moved cannot be told apart.
        fs::rename(root.join("copy.flac"), root.join("x.flac"))?;
        fs::rename(root.join("new/first.flac"), root.join("y.flac"))?;
        let stats = scan(&roots, db, None)?;
        assert_eq!((stats.moved, stats.added, stats.missing), (0, 2, 2));
        Ok(())
    }

    #[test]
    fn renamed_and_removed_default_libraries_do_not_come_back() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        fs::create_dir(&root)?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac");
        let default = libraries::default_id(&tmp.db().lock())?.unwrap();
        libraries::rename(&tmp.db().lock(), default, "Songs")?;
        fs::copy(&fixture, root.join("1.flac"))?;
        scan(&[root.clone()], tmp.db(), None)?;

        let names = || -> anyhow::Result<Vec<String>> {
            let list = libraries::list(&tmp.db().lock())?;
            Ok(list.into_iter().map(|(_, name)| name).collect())
        };
        assert_eq!(names()?, ["ASMR", "Audiobook", "Songs", "Soundtrack"]);
        let tagged: i64 = tmp.db().lock().query_row(
            "SELECT count(*) FROM track_libraries WHERE library_id = ?1",
            [default],
            |row| row.get(0),
        )?;
        assert_eq!(tagged, 1);

        libraries::delete(&tmp.db().lock(), default)?;
        fs::copy(fixture.with_file_name("second.mp3"), root.join("2.mp3"))?;
        assert_eq!(scan(&[root], tmp.db(), None)?.added, 1);
        assert_eq!(names()?, ["ASMR", "Audiobook", "Soundtrack"]);
        Ok(())
    }

    #[test]
    fn new_tracks_join_the_libraries_of_their_album() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let root = tmp.dir().join("music");
        fs::create_dir(&root)?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac");
        // Each scan finds one more file; returns the libraries of that one.
        let add = |n: u32| -> anyhow::Result<(i64, Vec<i64>)> {
            let path = root.join(format!("{n}.flac"));
            fs::copy(&fixture, &path)?;
            scan(&[root.clone()], tmp.db(), None)?;
            let conn = tmp.db().lock();
            let track = tracks::find_by_path(&conn, &canonical_string(&path))?.expect("track");
            Ok((track.id, tracks::libraries_for(&conn, track.id)?))
        };
        let (music, asmr) = {
            let conn = tmp.db().lock();
            let asmr = libraries::find_or_create(&conn, "ASMR")?;
            (libraries::default_id(&conn)?.unwrap(), asmr)
        };
        let (first, start) = add(1)?;
        assert_eq!(start, [music]);
        tracks::set_libraries(&tmp.db().lock(), first, &[asmr])?;
        let (second, same) = add(2)?;
        assert_eq!(same, [asmr]);
        tracks::set_libraries(&tmp.db().lock(), second, &[])?;
        assert_eq!(add(3)?.1, [music], "the album is mixed");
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
        assert_eq!(tracks::libraries_for(&conn, mp3_track.id)?, [music_id]);

        let flac_path = canonical_string(&flac);
        let flac_track = tracks::find_by_path(&conn, &flac_path)?.expect("flac track");
        assert_ne!(flac_track.album_id, Some(album_id));
        Ok(())
    }
}
