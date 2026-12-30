//! Applies tag editor changes: files first, then the database.

use std::path::{Path, PathBuf};

use crate::db::Db;
use crate::db::dao::{albums, libraries, tracks};
use crate::metadata::{self, TagEdits};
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
    /// Libraries to add the tracks' albums to (`true`) or take them out of.
    pub libraries: Vec<(i64, bool)>,
}

/// Writes the edits. A file that cannot be written does not stop the others;
/// the returned messages say what went wrong.
pub fn apply(db: &Db, edits: &[TrackEdit], app: &LibraryEdits) -> anyhow::Result<Vec<String>> {
    let mut errors = Vec::new();
    let mut written: Vec<(i64, &Path, ScannedFile)> = Vec::new();
    for edit in edits {
        if edit.tags == TagEdits::default() {
            continue;
        }
        // Slow, so the database is not locked meanwhile.
        match metadata::write(&edit.path, &edit.tags).and_then(|()| scan::read_file(&edit.path)) {
            Ok(file) => written.push((edit.track_id, &edit.path, file)),
            Err(err) => errors.push(format!("{err:#}")),
        }
    }

    let conn = db.lock();
    if !written.is_empty() {
        let files: Vec<_> = written
            .iter()
            .map(|(id, path, file)| (*id, *path, file))
            .collect();
        let music_id = libraries::find_or_create(&conn, "Music")?;
        scan::store_changed(&conn, &files, music_id, scan::now_ms())?;
    }

    // Only now, because the tags decide which albums the tracks are in.
    let mut album_ids = Vec::new();
    for edit in edits {
        if let Some(gain) = app.track_gain_db {
            tracks::set_gain(&conn, edit.track_id, gain)?;
        }
        if let Some(track) = tracks::find_by_id(&conn, edit.track_id)? {
            album_ids.extend(track.album_id);
        }
    }
    album_ids.sort_unstable();
    album_ids.dedup();
    for album_id in album_ids {
        if let Some(gain) = app.album_gain_db {
            albums::set_gain(&conn, album_id, gain)?;
        }
        if !app.libraries.is_empty() {
            let mut ids = albums::libraries_for(&conn, album_id)?;
            for (library, member) in &app.libraries {
                ids.retain(|id| id != library);
                if *member {
                    ids.push(*library);
                }
            }
            albums::set_libraries(&conn, album_id, &ids)?;
        }
    }
    Ok(errors)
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
        let errors = apply(db.db(), &edit(&rows[..1], tags), &LibraryEdits::default()).unwrap();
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
    fn a_failing_file_is_reported_and_the_rest_is_saved() {
        let (db, rows) = library();
        std::fs::remove_file(&rows[1].path).unwrap();
        let settings = LibraryEdits {
            track_gain_db: Some(Some(2.5)),
            ..Default::default()
        };
        let errors = apply(db.db(), &edit(&rows, album("New")), &settings).unwrap();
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
}
