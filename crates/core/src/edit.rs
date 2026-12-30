//! Applies tag editor changes, and takes them back: files first, then the
//! database.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

use crate::db::Db;
use crate::db::dao::{albums, libraries, tracks};
use crate::metadata::{self, TagBackup, TagEdits};
use crate::scan::{self, ScannedFile};

/// The edit for one track.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackEdit {
    pub track_id: i64,
    pub path: PathBuf,
    pub tags: TagEdits,
}

/// App-owned settings, which are not stored in the files. `None` is unchanged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryEdits {
    /// Volume offset of each track; `Some(None)` clears it.
    pub track_gain_db: Option<Option<f64>>,
    /// Volume offset of the tracks' albums.
    pub album_gain_db: Option<Option<f64>>,
    /// Libraries to add the tracks to (`true`) or take them out of.
    pub libraries: Vec<(i64, bool)>,
}

/// What [`apply`], [`undo`] or [`redo`](undo) did.
#[derive(Debug)]
pub struct Outcome {
    /// What went wrong, one message per file. The other files are done.
    pub errors: Vec<String>,
    /// Pass to [`undo`] to take it back. `None` if nothing was changed.
    pub step: Option<Step>,
}

/// The state before a change, for undoing it. Undoing returns the opposite
/// step, for redoing it.
#[derive(Debug)]
pub struct Step {
    tracks: Vec<Before>,
    /// Volume offsets of the albums the tracks were moved into: other tracks
    /// may have been there already.
    albums: Vec<(i64, Option<f64>)>,
}

/// Two changes must not rewrite the same file at once.
static BUSY: Mutex<()> = Mutex::new(());

fn wait_for_turn() -> MutexGuard<'static, ()> {
    BUSY.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Step {
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }
}

#[derive(Debug)]
struct Before {
    track_id: i64,
    /// Replaced tags, and time and size of the file after that change. The
    /// file must still have those, or someone else has changed it since.
    tags: Option<(TagBackup, (i64, i64))>,
    settings: Settings,
}

/// App-owned settings of a track and its album.
#[derive(Debug, Clone, PartialEq)]
struct Settings {
    track_gain_db: Option<f64>,
    libraries: Vec<i64>,
    /// Volume offset of the album, if the track is in one.
    album_gain_db: Option<Option<f64>>,
}

impl Settings {
    fn of(conn: &Connection, track_id: i64) -> anyhow::Result<Option<Self>> {
        let Some(track) = tracks::find_by_id(conn, track_id)? else {
            return Ok(None);
        };
        let album_gain_db = match track.album_id {
            Some(id) => Some(album_gain(conn, id)?),
            None => None,
        };
        Ok(Some(Self {
            track_gain_db: track.song_gain_db,
            libraries: tracks::libraries_for(conn, track_id)?,
            album_gain_db,
        }))
    }
}

fn album_gain(conn: &Connection, id: i64) -> anyhow::Result<Option<f64>> {
    Ok(albums::by_id(conn, id)?.and_then(|album| album.album_gain_db))
}

/// The albums the tracks are in now.
fn albums_of(conn: &Connection, ids: impl Iterator<Item = i64>) -> anyhow::Result<Vec<i64>> {
    let mut found = BTreeSet::new();
    for id in ids {
        if let Some(track) = tracks::find_by_id(conn, id)? {
            found.extend(track.album_id);
        }
    }
    Ok(found.into_iter().collect())
}

/// A file that was written, read back for the library.
struct Written {
    track_id: i64,
    path: PathBuf,
    file: ScannedFile,
    backup: TagBackup,
}

/// Reads the settings of the tracks before anything changes.
fn settings_of(
    conn: &Connection,
    ids: impl Iterator<Item = i64>,
) -> anyhow::Result<Vec<(i64, Settings)>> {
    let mut all = Vec::new();
    for id in ids {
        if let Some(settings) = Settings::of(conn, id)? {
            all.push((id, settings));
        }
    }
    Ok(all)
}

fn write_all(
    files: Vec<(
        i64,
        PathBuf,
        impl FnOnce(&Path) -> anyhow::Result<TagBackup>,
    )>,
    errors: &mut Vec<String>,
) -> Vec<Written> {
    let mut written: Vec<Written> = Vec::new();
    for (track_id, path, write) in files {
        let result = write(&path).and_then(|backup| Ok((backup, scan::read_file(&path)?)));
        match result {
            Ok((mut backup, file)) => {
                if let Some(last) = written.last() {
                    backup.share_pictures(&last.backup);
                }
                written.push(Written {
                    track_id,
                    path,
                    file,
                    backup,
                });
            }
            Err(err) => errors.push(format!("{err:#}")),
        }
    }
    written
}

fn store_all(conn: &Connection, written: &[Written]) -> anyhow::Result<()> {
    let files: Vec<_> = written
        .iter()
        .map(|w| (w.track_id, w.path.as_path(), &w.file))
        .collect();
    scan::store_changed(conn, &files, scan::now_ms())
}

fn step(
    before: Vec<(i64, Settings)>,
    albums: Vec<(i64, Option<f64>)>,
    written: Vec<Written>,
) -> Option<Step> {
    let mut tags: HashMap<i64, _> = written
        .into_iter()
        .map(|w| (w.track_id, (w.backup, (w.file.mtime, w.file.size))))
        .collect();
    let tracks: Vec<_> = before
        .into_iter()
        .map(|(track_id, settings)| Before {
            track_id,
            tags: tags.remove(&track_id),
            settings,
        })
        .collect();
    (!tracks.is_empty()).then_some(Step { tracks, albums })
}

/// Writes the edits. A file that cannot be written does not stop the others.
pub fn apply(db: &Db, edits: &[TrackEdit], app: &LibraryEdits) -> anyhow::Result<Outcome> {
    let _turn = wait_for_turn();
    let mut errors = Vec::new();
    let before = settings_of(&db.lock(), edits.iter().map(|edit| edit.track_id))?;
    // Slow, so the database is not locked meanwhile.
    let files = edits
        .iter()
        .filter(|edit| edit.tags != TagEdits::default())
        .map(|edit| {
            let write = |path: &Path| metadata::write_with_backup(path, &edit.tags);
            (edit.track_id, edit.path.clone(), write)
        })
        .collect();
    let written = write_all(files, &mut errors);

    let conn = db.lock();
    store_all(&conn, &written)?;

    // Only now, because the tags decide which albums the tracks are in.
    if let Some(gain) = app.track_gain_db {
        for edit in edits {
            tracks::set_gain(&conn, edit.track_id, gain)?;
        }
    }
    if !app.libraries.is_empty() {
        for edit in edits {
            let mut ids = tracks::libraries_for(&conn, edit.track_id)?;
            for (library, member) in &app.libraries {
                ids.retain(|id| id != library);
                if *member {
                    ids.push(*library);
                }
            }
            tracks::set_libraries(&conn, edit.track_id, &ids)?;
        }
    }
    let mut albums_before = Vec::new();
    for album_id in albums_of(&conn, edits.iter().map(|edit| edit.track_id))? {
        albums_before.push((album_id, album_gain(&conn, album_id)?));
        if let Some(gain) = app.album_gain_db {
            albums::set_gain(&conn, album_id, gain)?;
        }
    }
    let changed = !written.is_empty() || *app != LibraryEdits::default();
    Ok(Outcome {
        errors,
        step: if changed {
            step(before, albums_before, written)
        } else {
            None
        },
    })
}

/// Takes a change back. Files that something else changed since are left
/// alone and reported. The returned step does the change again.
pub fn undo(db: &Db, step_back: &Step) -> anyhow::Result<Outcome> {
    let _turn = wait_for_turn();
    let mut errors = Vec::new();
    let mut targets = Vec::new();
    let mut files = Vec::new();
    {
        let conn = db.lock();
        for before in &step_back.tracks {
            // The file may have been moved since.
            let Some(track) = tracks::find_by_id(&conn, before.track_id)? else {
                continue;
            };
            let path = PathBuf::from(track.path);
            if let Some((backup, stamp)) = &before.tags {
                if scan::file_stamp(&path).ok() != Some(*stamp) {
                    errors.push(format!("{} was changed by another program", path.display()));
                    continue;
                }
                let restore = |path: &Path| metadata::restore(path, backup);
                files.push((before.track_id, path, restore));
            }
            targets.push(before);
        }
    }
    let mut now = settings_of(&db.lock(), targets.iter().map(|before| before.track_id))?;
    let mut albums_now = Vec::new();
    for (id, _) in &step_back.albums {
        let conn = db.lock();
        if albums::by_id(&conn, *id)?.is_some() {
            albums_now.push((*id, album_gain(&conn, *id)?));
        }
    }
    let written = write_all(files, &mut errors);
    let done: HashSet<i64> = written.iter().map(|w| w.track_id).collect();
    targets.retain(|before| before.tags.is_none() || done.contains(&before.track_id));
    let undone: HashSet<i64> = targets.iter().map(|before| before.track_id).collect();
    now.retain(|(id, _)| undone.contains(id));

    let conn = db.lock();
    store_all(&conn, &written)?;
    let known: Vec<i64> = libraries::list(&conn)?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    if !targets.is_empty() {
        for (id, gain) in &step_back.albums {
            albums::set_gain(&conn, *id, *gain)?;
        }
    }
    let mut done = HashSet::new();
    for before in targets {
        let settings = &before.settings;
        tracks::set_gain(&conn, before.track_id, settings.track_gain_db)?;
        // Without libraries that were removed since.
        let members = settings.libraries.iter().copied();
        let members: Vec<i64> = members.filter(|id| known.contains(id)).collect();
        tracks::set_libraries(&conn, before.track_id, &members)?;
        let album = tracks::find_by_id(&conn, before.track_id)?.and_then(|track| track.album_id);
        if let (Some(album), Some(gain)) = (album, settings.album_gain_db)
            && done.insert(album)
        {
            albums::set_gain(&conn, album, gain)?;
        }
    }
    Ok(Outcome {
        errors,
        step: step(now, albums_now, written),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::playlists;
    use crate::query::{self, FilterState, TrackRow};

    /// Three scanned FLAC files of one album.
    fn library() -> (TempDb, Vec<TrackRow>) {
        let db = TempDb::new().unwrap();
        let dir = db.dir().join("music");
        std::fs::create_dir(&dir).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac");
        for n in 1..=3u32 {
            let path = dir.join(format!("{n}.flac"));
            std::fs::copy(&fixture, &path).unwrap();
            let tags = TagEdits {
                title: Some(format!("Song {n}")),
                track_number: Some(Some(n)),
                album: Some("Old".into()),
                album_artists: Some("Aki".into()),
                ..Default::default()
            };
            metadata::write(&path, &tags).unwrap();
        }
        scan::scan(&[dir], db.db(), None).unwrap();
        let rows = all(&db);
        assert_eq!(rows.len(), 3);
        (db, rows)
    }

    fn all(db: &TempDb) -> Vec<TrackRow> {
        query::tracks(db.db(), &FilterState::default()).unwrap()
    }

    fn edit(rows: &[TrackRow], tags: TagEdits) -> Vec<TrackEdit> {
        rows.iter()
            .map(|row| TrackEdit {
                track_id: row.id,
                path: row.path.clone().into(),
                tags: tags.clone(),
            })
            .collect()
    }

    fn album(title: &str) -> TagEdits {
        TagEdits {
            album: Some(title.into()),
            ..Default::default()
        }
    }

    #[test]
    fn edits_reach_the_file_and_the_library_and_the_next_scan_agrees() {
        let (db, rows) = library();
        let tags = TagEdits {
            title: Some("夜明け".into()),
            artists: Some("Bo; Cy".into()),
            year: Some(None),
            ..Default::default()
        };
        let errors = apply(db.db(), &edit(&rows[..1], tags), &LibraryEdits::default())
            .unwrap()
            .errors;
        assert!(errors.is_empty(), "{errors:?}");

        let file = metadata::read(Path::new(&rows[0].path)).unwrap();
        assert_eq!((file.title.as_str(), file.year), ("夜明け", None));
        let row = all(&db).into_iter().find(|r| r.id == rows[0].id).unwrap();
        assert_eq!(
            (row.title.as_str(), row.artists.as_str()),
            ("夜明け", "Bo; Cy")
        );
        assert_eq!(row.added_at, rows[0].added_at);
        let stats = scan::scan(&[db.dir().join("music")], db.db(), None).unwrap();
        assert_eq!((stats.unchanged, stats.updated), (3, 0));
    }

    #[test]
    fn renaming_a_whole_album_keeps_its_id_and_settings() {
        let (db, rows) = library();
        let settings = LibraryEdits {
            album_gain_db: Some(Some(-4.0)),
            ..Default::default()
        };
        apply(db.db(), &edit(&rows, TagEdits::default()), &settings).unwrap();
        apply(
            db.db(),
            &edit(&rows, album("New")),
            &LibraryEdits::default(),
        )
        .unwrap();
        for row in all(&db) {
            assert_eq!((row.album_id, row.gain_db), (rows[0].album_id, -4.0));
            assert_eq!(row.album_title, "New");
        }
        let search = |text: &str| {
            let filter = FilterState {
                search: text.into(),
                ..Default::default()
            };
            query::tracks(db.db(), &filter).unwrap().len()
        };
        assert_eq!((search("New"), search("Old")), (3, 0));
    }

    #[test]
    fn splitting_an_album_copies_its_settings_and_merging_removes_the_empty_one() {
        let (db, rows) = library();
        let asmr = libraries::find_or_create(&db.db().lock(), "ASMR").unwrap();
        let settings = LibraryEdits {
            album_gain_db: Some(Some(-4.0)),
            libraries: vec![(asmr, true)],
            ..Default::default()
        };
        apply(db.db(), &edit(&rows, TagEdits::default()), &settings).unwrap();
        apply(
            db.db(),
            &edit(&rows[..1], album("New")),
            &LibraryEdits::default(),
        )
        .unwrap();
        let split = all(&db).into_iter().find(|r| r.id == rows[0].id).unwrap();
        assert_ne!(split.album_id, rows[0].album_id);
        assert_eq!(split.gain_db, -4.0);
        let in_asmr = FilterState {
            library_ids: vec![asmr],
            ..Default::default()
        };
        assert_eq!(query::tracks(db.db(), &in_asmr).unwrap().len(), 3);

        apply(
            db.db(),
            &edit(&rows[1..], album("new")),
            &LibraryEdits::default(),
        )
        .unwrap();
        assert!(all(&db).iter().all(|r| r.album_id == split.album_id));
        let old = albums::by_id(&db.db().lock(), rows[0].album_id.unwrap()).unwrap();
        assert!(old.is_none());
    }

    #[test]
    fn one_track_of_an_album_can_change_libraries() {
        let (db, rows) = library();
        let asmr = libraries::find_or_create(&db.db().lock(), "ASMR").unwrap();
        let before = state(&db);
        let settings = LibraryEdits {
            libraries: vec![(asmr, true)],
            ..Default::default()
        };
        let done = apply(db.db(), &edit(&rows[1..2], TagEdits::default()), &settings).unwrap();
        let filter = FilterState {
            library_ids: vec![asmr],
            ..Default::default()
        };
        let found = query::tracks(db.db(), &filter).unwrap();
        assert_eq!(found.iter().map(|r| r.id).collect::<Vec<_>>(), [rows[1].id]);
        undo(db.db(), &done.step.unwrap()).unwrap();
        assert_eq!(state(&db), before);
    }

    #[test]
    fn a_failing_file_is_reported_and_the_rest_is_saved() {
        let (db, rows) = library();
        std::fs::remove_file(&rows[1].path).unwrap();
        let settings = LibraryEdits {
            track_gain_db: Some(Some(2.5)),
            ..Default::default()
        };
        let errors = apply(db.db(), &edit(&rows, album("New")), &settings)
            .unwrap()
            .errors;
        assert_eq!(errors.len(), 1);
        let saved = all(&db).iter().filter(|r| r.album_title == "New").count();
        assert_eq!(saved, 2);
        assert!(all(&db).iter().all(|r| r.gain_db == 2.5));
    }

    #[test]
    fn playlists_keep_edited_tracks_in_order() {
        let (db, rows) = library();
        let id = playlists::create_manual(db.db(), "Mix").unwrap();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        playlists::add_tracks(db.db(), id, &ids).unwrap();
        playlists::set_order(db.db(), id, &[ids[2], ids[0]]).unwrap();
        apply(
            db.db(),
            &edit(&rows, album("New")),
            &LibraryEdits::default(),
        )
        .unwrap();
        let playlist = playlists::list(db.db()).unwrap().remove(0);
        let order: Vec<i64> = playlists::tracks_of(db.db(), &playlist)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(order, [ids[2], ids[0], ids[1]]);
    }

    /// Everything about the library that an undo has to bring back.
    fn state(db: &TempDb) -> Vec<(String, String, Vec<i64>, Option<f64>, f64, Vec<u8>)> {
        all(db)
            .into_iter()
            .map(|row| {
                let ids = tracks::libraries_for(&db.db().lock(), row.id).unwrap();
                let meta = metadata::read(Path::new(&row.path)).unwrap();
                let cover = metadata::extract_cover(Path::new(&row.path)).unwrap();
                (
                    format!("{} {:?} {:?}", meta.title, meta.raw, meta.year),
                    format!("{} {:?}", row.album_title, row.track_number),
                    ids,
                    row.song_gain_db,
                    row.gain_db,
                    cover.unwrap_or_default(),
                )
            })
            .collect()
    }

    #[test]
    fn undo_and_redo_bring_back_tags_covers_and_settings() {
        let (db, rows) = library();
        let asmr = libraries::find_or_create(&db.db().lock(), "ASMR").unwrap();
        let cover = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cover.png");
        let before = state(&db);
        let album_id = rows[0].album_id;
        // Splits two tracks off, with everything else changed as well.
        let tags = TagEdits {
            title: Some("Same".into()),
            artists: Some("X;Y".into()),
            year: Some(Some(1999)),
            track_number: Some(None),
            cover: Some(Some(std::fs::read(cover).unwrap())),
            ..album("Split")
        };
        let app = LibraryEdits {
            track_gain_db: Some(Some(-3.0)),
            album_gain_db: Some(Some(-6.0)),
            libraries: vec![(asmr, true)],
        };
        let done = apply(db.db(), &edit(&rows[..2], tags), &app).unwrap();
        assert!(done.errors.is_empty());
        let after = state(&db);
        assert_ne!(after, before);

        let undone = undo(db.db(), &done.step.unwrap()).unwrap();
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert_eq!(state(&db), before);
        assert!(all(&db).iter().all(|row| row.album_id == album_id));

        let redone = undo(db.db(), &undone.step.unwrap()).unwrap();
        assert_eq!(state(&db), after);
        undo(db.db(), &redone.step.unwrap()).unwrap();
        assert_eq!(state(&db), before);
        // The library agrees with the files.
        let stats = scan::scan(&[db.dir().join("music")], db.db(), None).unwrap();
        assert_eq!((stats.unchanged, stats.updated), (3, 0));
    }

    #[test]
    fn undo_restores_the_album_that_tracks_were_moved_into() {
        let (db, rows) = library();
        apply(
            db.db(),
            &edit(&rows[2..], album("Other")),
            &Default::default(),
        )
        .unwrap();
        let before = state(&db);
        let app = LibraryEdits {
            album_gain_db: Some(Some(-6.0)),
            ..Default::default()
        };
        let done = apply(db.db(), &edit(&rows[..1], album("Other")), &app).unwrap();
        let after = state(&db);
        let undone = undo(db.db(), &done.step.unwrap()).unwrap();
        assert_eq!(state(&db), before);
        undo(db.db(), &undone.step.unwrap()).unwrap();
        assert_eq!(state(&db), after);
    }

    #[test]
    fn undo_leaves_files_alone_that_changed_since() {
        let (db, rows) = library();
        let done = apply(db.db(), &edit(&rows, album("New")), &Default::default()).unwrap();
        let path = PathBuf::from(&rows[0].path);
        let other = TagEdits {
            comment: Some("a much longer comment from another program".into()),
            ..Default::default()
        };
        metadata::write(&path, &other).unwrap();
        let bytes = std::fs::read(&path).unwrap();

        let undone = undo(db.db(), &done.step.unwrap()).unwrap();
        assert_eq!(undone.errors.len(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(
            metadata::read(Path::new(&rows[1].path)).unwrap().album,
            "Old"
        );
        assert_eq!(undone.step.unwrap().track_count(), 2);
    }
}
