//! DAO for the `tracks` table and its `track_artists` join table.

use std::collections::{HashMap, HashSet};

use anyhow::Context;
use rusqlite::{Connection, Row, params};

use super::artists;

/// Rows of the `tracks` table.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub dir: String,
    pub filename: String,
    pub album_id: Option<i64>,
    pub title: String,
    pub track_number: Option<i32>,
    pub total_tracks: Option<i32>,
    pub disc_number: Option<i32>,
    pub total_discs: Option<i32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub performer: Option<String>,
    pub comment: Option<String>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i32>,
    pub duration_ms: Option<i64>,
    pub codec: Option<String>,
    pub song_gain_db: Option<f64>,
    pub mtime_ms: Option<i64>,
    pub size_bytes: Option<i64>,
    pub missing: bool,
    pub added_at: i64,
    pub updated_at: i64,
}

/// Scalar track columns plus the ordered `(role, artist name)` pairs stored in
/// `track_artists`. `role` must be `"artist"`, `"composer"` or `"performer"`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackUpsert {
    pub path: String,
    pub dir: String,
    pub filename: String,
    pub album_id: Option<i64>,
    pub title: String,
    pub track_number: Option<i32>,
    pub total_tracks: Option<i32>,
    pub disc_number: Option<i32>,
    pub total_discs: Option<i32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub performer: Option<String>,
    pub comment: Option<String>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i32>,
    pub duration_ms: Option<i64>,
    pub codec: Option<String>,
    pub song_gain_db: Option<f64>,
    pub mtime_ms: Option<i64>,
    pub size_bytes: Option<i64>,
    pub missing: bool,
    pub added_at: i64,
    pub updated_at: i64,
    pub track_artists: Vec<(String, String)>,
}

const TRACK_COLUMNS: &str = "id, path, dir, filename, album_id, title, track_number, \
    total_tracks, disc_number, total_discs, year, genre, composer, performer, comment, \
    bitrate, sample_rate, channels, duration_ms, codec, song_gain_db, mtime_ms, \
    size_bytes, missing, added_at, updated_at";

/// Looks up a track by its unique file path.
pub fn find_by_path(conn: &Connection, path: &str) -> anyhow::Result<Option<Track>> {
    let sql = format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE path = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map(params![path], track_from_row)?;
    Ok(rows.next().transpose()?)
}

/// Looks up a track by id.
pub fn find_by_id(conn: &Connection, id: i64) -> anyhow::Result<Option<Track>> {
    let sql = format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map(params![id], track_from_row)?;
    Ok(rows.next().transpose()?)
}

/// Inserts a new track and its `track_artists` rows in one transaction.
///
/// `path` is unique, so an existing path is reported as an error.
pub fn insert(conn: &Connection, upsert: &TrackUpsert) -> anyhow::Result<i64> {
    if find_by_path(conn, &upsert.path)?.is_some() {
        anyhow::bail!("track with path {:?} already exists", upsert.path);
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO tracks (path, dir, filename, album_id, title, track_number, \
         total_tracks, disc_number, total_discs, year, genre, composer, performer, \
         comment, bitrate, sample_rate, channels, duration_ms, codec, song_gain_db, \
         mtime_ms, size_bytes, missing, added_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
         ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
        params![
            &upsert.path,
            &upsert.dir,
            &upsert.filename,
            upsert.album_id,
            &upsert.title,
            upsert.track_number,
            upsert.total_tracks,
            upsert.disc_number,
            upsert.total_discs,
            upsert.year,
            &upsert.genre,
            &upsert.composer,
            &upsert.performer,
            &upsert.comment,
            upsert.bitrate,
            upsert.sample_rate,
            upsert.channels,
            upsert.duration_ms,
            &upsert.codec,
            upsert.song_gain_db,
            upsert.mtime_ms,
            upsert.size_bytes,
            upsert.missing,
            upsert.added_at,
            upsert.updated_at,
        ],
    )
    .with_context(|| format!("failed to insert track {:?}", upsert.path))?;
    let id = tx.last_insert_rowid();
    replace_track_artists(&tx, id, &upsert.track_artists)?;
    tx.commit()?;
    Ok(id)
}

/// Replaces every scalar column of the track and rebuilds its `track_artists`
/// rows in one transaction.
pub fn update(conn: &Connection, id: i64, upsert: &TrackUpsert) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let affected = tx.execute(
        "UPDATE tracks SET path = ?1, dir = ?2, filename = ?3, album_id = ?4, \
         title = ?5, track_number = ?6, total_tracks = ?7, disc_number = ?8, \
         total_discs = ?9, year = ?10, genre = ?11, composer = ?12, performer = ?13, \
         comment = ?14, bitrate = ?15, sample_rate = ?16, channels = ?17, \
         duration_ms = ?18, codec = ?19, song_gain_db = ?20, mtime_ms = ?21, \
         size_bytes = ?22, missing = ?23, added_at = ?24, updated_at = ?25 \
         WHERE id = ?26",
        params![
            &upsert.path,
            &upsert.dir,
            &upsert.filename,
            upsert.album_id,
            &upsert.title,
            upsert.track_number,
            upsert.total_tracks,
            upsert.disc_number,
            upsert.total_discs,
            upsert.year,
            &upsert.genre,
            &upsert.composer,
            &upsert.performer,
            &upsert.comment,
            upsert.bitrate,
            upsert.sample_rate,
            upsert.channels,
            upsert.duration_ms,
            &upsert.codec,
            upsert.song_gain_db,
            upsert.mtime_ms,
            upsert.size_bytes,
            upsert.missing,
            upsert.added_at,
            upsert.updated_at,
            id,
        ],
    )?;
    if affected == 0 {
        anyhow::bail!("track {id} not found");
    }
    replace_track_artists(&tx, id, &upsert.track_artists)?;
    tx.commit()?;
    Ok(())
}

/// Sets or clears the soft-delete flag.
pub fn mark_missing(conn: &Connection, id: i64, missing: bool) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE tracks SET missing = ?2 WHERE id = ?1",
        params![id, missing],
    )?;
    Ok(())
}

/// Sets or clears the app-owned per-track gain offset.
pub fn set_gain(conn: &Connection, track_id: i64, gain_db: Option<f64>) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE tracks SET song_gain_db = ?2 WHERE id = ?1",
        params![track_id, gain_db],
    )?;
    Ok(())
}

/// Returns `(track_id, path, mtime_ms, size_bytes)` for every track, used by
/// the scanner's cheap change detection.
pub fn list_paths_mtime_size(conn: &Connection) -> anyhow::Result<Vec<(i64, String, i64, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, COALESCE(mtime_ms, 0), COALESCE(size_bytes, 0)
         FROM tracks ORDER BY path",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Lists the artist names attached to the track for `role`, ordered by their
/// `position`.
pub fn artists_for(conn: &Connection, track_id: i64, role: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT ar.name
         FROM track_artists ta
         JOIN artists ar ON ar.id = ta.artist_id
         WHERE ta.track_id = ?1 AND ta.role = ?2
         ORDER BY ta.position, ar.id",
    )?;
    let rows = stmt.query_map(params![track_id, role], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn replace_track_artists(
    conn: &Connection,
    track_id: i64,
    entries: &[(String, String)],
) -> anyhow::Result<()> {
    conn.execute(
        "DELETE FROM track_artists WHERE track_id = ?1",
        params![track_id],
    )?;
    let mut positions: HashMap<&str, i64> = HashMap::new();
    let mut seen: HashSet<(i64, &str)> = HashSet::new();
    for (role, name) in entries {
        let role_str = role.as_str();
        if !matches!(role_str, "artist" | "composer" | "performer") {
            anyhow::bail!("invalid track artist role {role:?}");
        }
        let artist_id = artists::find_or_create(conn, name)?;
        if !seen.insert((artist_id, role_str)) {
            continue;
        }
        let position = positions.entry(role_str).or_insert(0);
        conn.execute(
            "INSERT INTO track_artists (track_id, artist_id, role, position)
             VALUES (?1, ?2, ?3, ?4)",
            params![track_id, artist_id, role, *position],
        )?;
        *position += 1;
    }
    Ok(())
}

fn track_from_row(row: &Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        path: row.get(1)?,
        dir: row.get(2)?,
        filename: row.get(3)?,
        album_id: row.get(4)?,
        title: row.get(5)?,
        track_number: row.get(6)?,
        total_tracks: row.get(7)?,
        disc_number: row.get(8)?,
        total_discs: row.get(9)?,
        year: row.get(10)?,
        genre: row.get(11)?,
        composer: row.get(12)?,
        performer: row.get(13)?,
        comment: row.get(14)?,
        bitrate: row.get(15)?,
        sample_rate: row.get(16)?,
        channels: row.get(17)?,
        duration_ms: row.get(18)?,
        codec: row.get(19)?,
        song_gain_db: row.get(20)?,
        mtime_ms: row.get(21)?,
        size_bytes: row.get(22)?,
        missing: row.get(23)?,
        added_at: row.get(24)?,
        updated_at: row.get(25)?,
    })
}

/// Replaces the libraries the track is in.
pub fn set_libraries(conn: &Connection, track_id: i64, library_ids: &[i64]) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM track_libraries WHERE track_id = ?1",
        params![track_id],
    )?;
    for library_id in library_ids {
        tx.execute(
            "INSERT OR IGNORE INTO track_libraries (track_id, library_id) VALUES (?1, ?2)",
            params![track_id, library_id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Ids of the libraries the track is in, in ascending order.
pub fn libraries_for(conn: &Connection, track_id: i64) -> anyhow::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT library_id FROM track_libraries WHERE track_id = ?1 ORDER BY library_id",
    )?;
    let ids = stmt.query_map(params![track_id], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// How many of the tracks are in each library. Libraries with none are left out.
pub fn library_counts(conn: &Connection, track_ids: &[i64]) -> anyhow::Result<Vec<(i64, usize)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT library_id, COUNT(*) FROM track_libraries
         WHERE track_id IN (SELECT value FROM json_each(?1)) GROUP BY library_id",
    )?;
    let counts = stmt.query_map([serde_json::to_string(track_ids)?], |row| {
        Ok((row.get(0)?, row.get::<_, i64>(1)? as usize))
    })?;
    Ok(counts.collect::<rusqlite::Result<_>>()?)
}

/// The libraries all tracks of an album are in, or `None` if they differ or
/// there are no tracks.
pub fn common_libraries(conn: &Connection, album_id: i64) -> anyhow::Result<Option<Vec<i64>>> {
    let mut stmt = conn.prepare_cached("SELECT id FROM tracks WHERE album_id = ?1")?;
    let ids = stmt.query_map(params![album_id], |row| row.get::<_, i64>(0))?;
    let mut common = None;
    for id in ids {
        let libraries = libraries_for(conn, id?)?;
        if *common.get_or_insert_with(|| libraries.clone()) != libraries {
            return Ok(None);
        }
    }
    Ok(common)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;

    fn sample(path: &str) -> TrackUpsert {
        TrackUpsert {
            path: path.to_string(),
            dir: "/music/artist/album".to_string(),
            filename: "track.flac".to_string(),
            album_id: None,
            title: "Track Title".to_string(),
            track_number: Some(1),
            total_tracks: Some(10),
            disc_number: Some(1),
            total_discs: Some(1),
            year: Some(2021),
            genre: Some("Rock".to_string()),
            composer: Some("Y".to_string()),
            performer: None,
            comment: None,
            bitrate: Some(1_411_200),
            sample_rate: Some(44_100),
            channels: Some(2),
            duration_ms: Some(210_000),
            codec: Some("flac".to_string()),
            song_gain_db: None,
            mtime_ms: Some(1_700_000_000_000),
            size_bytes: Some(25_000_000),
            missing: false,
            added_at: 1_000,
            updated_at: 1_000,
            track_artists: Vec::new(),
        }
    }

    fn raw_track_artists(
        conn: &Connection,
        track_id: i64,
    ) -> anyhow::Result<Vec<(String, String, i64)>> {
        let mut stmt = conn.prepare(
            "SELECT ar.name, ta.role, ta.position
             FROM track_artists ta
             JOIN artists ar ON ar.id = ta.artist_id
             WHERE ta.track_id = ?1
             ORDER BY ta.role, ta.position",
        )?;
        let rows = stmt.query_map(params![track_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    #[test]
    fn insert_and_read_track_with_roles() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let mut up = sample("/music/a.flac");
        up.track_artists = vec![
            ("artist".to_string(), "X".to_string()),
            ("composer".to_string(), "Y".to_string()),
            ("artist".to_string(), "Z".to_string()),
        ];
        let id = insert(&conn, &up)?;

        let by_id = find_by_id(&conn, id)?.expect("track row");
        let by_path = find_by_path(&conn, "/music/a.flac")?.expect("track row");
        assert_eq!(by_id, by_path);
        assert_eq!(by_id.title, "Track Title");
        assert_eq!(by_id.dir, "/music/artist/album");
        assert_eq!(by_id.filename, "track.flac");
        assert_eq!(by_id.track_number, Some(1));
        assert_eq!(by_id.total_tracks, Some(10));
        assert_eq!(by_id.disc_number, Some(1));
        assert_eq!(by_id.total_discs, Some(1));
        assert_eq!(by_id.year, Some(2021));
        assert_eq!(by_id.genre.as_deref(), Some("Rock"));
        assert_eq!(by_id.composer.as_deref(), Some("Y"));
        assert_eq!(by_id.bitrate, Some(1_411_200));
        assert_eq!(by_id.sample_rate, Some(44_100));
        assert_eq!(by_id.channels, Some(2));
        assert_eq!(by_id.duration_ms, Some(210_000));
        assert_eq!(by_id.codec.as_deref(), Some("flac"));
        assert_eq!(by_id.mtime_ms, Some(1_700_000_000_000));
        assert_eq!(by_id.size_bytes, Some(25_000_000));
        assert!(!by_id.missing);
        assert_eq!(by_id.added_at, 1_000);
        assert_eq!(by_id.updated_at, 1_000);
        assert_eq!(by_id.song_gain_db, None);
        assert_eq!(by_id.album_id, None);

        assert_eq!(artists_for(&conn, id, "artist")?, ["X", "Z"]);
        assert_eq!(artists_for(&conn, id, "composer")?, ["Y"]);
        assert!(artists_for(&conn, id, "performer")?.is_empty());

        let join = raw_track_artists(&conn, id)?;
        assert_eq!(
            join,
            [
                ("X".to_string(), "artist".to_string(), 0),
                ("Z".to_string(), "artist".to_string(), 1),
                ("Y".to_string(), "composer".to_string(), 0),
            ]
        );
        Ok(())
    }

    #[test]
    fn insert_rejects_duplicate_path() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        insert(&conn, &sample("/music/a.flac"))?;
        assert!(insert(&conn, &sample("/music/a.flac")).is_err());
        assert!(find_by_id(&conn, 999_999)?.is_none());
        assert!(find_by_path(&conn, "/music/nope.flac")?.is_none());
        Ok(())
    }

    #[test]
    fn update_replaces_scalars_and_artists() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let mut up = sample("/music/a.flac");
        up.track_artists = vec![
            ("artist".to_string(), "X".to_string()),
            ("composer".to_string(), "Y".to_string()),
            ("artist".to_string(), "Z".to_string()),
        ];
        let id = insert(&conn, &up)?;

        let mut changed = sample("/music/a.flac");
        changed.title = "New Title".to_string();
        changed.updated_at = 2_000;
        changed.missing = true;
        changed.track_artists = vec![
            ("artist".to_string(), "W".to_string()),
            ("performer".to_string(), "V".to_string()),
        ];
        update(&conn, id, &changed)?;

        let track = find_by_id(&conn, id)?.expect("track row");
        assert_eq!(track.title, "New Title");
        assert_eq!(track.updated_at, 2_000);
        assert!(track.missing);

        assert_eq!(artists_for(&conn, id, "artist")?, ["W"]);
        assert!(artists_for(&conn, id, "composer")?.is_empty());
        assert_eq!(artists_for(&conn, id, "performer")?, ["V"]);
        assert_eq!(
            raw_track_artists(&conn, id)?,
            [
                ("W".to_string(), "artist".to_string(), 0),
                ("V".to_string(), "performer".to_string(), 0),
            ]
        );

        let join_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM track_artists WHERE track_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        assert_eq!(join_count, 2);

        // A track with no artists clears the join rows entirely.
        changed.track_artists = Vec::new();
        update(&conn, id, &changed)?;
        assert!(raw_track_artists(&conn, id)?.is_empty());

        assert!(update(&conn, 999_999, &changed).is_err());
        Ok(())
    }

    #[test]
    fn mark_missing_and_set_gain() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let id = insert(&conn, &sample("/music/a.flac"))?;
        mark_missing(&conn, id, true)?;
        assert!(find_by_id(&conn, id)?.unwrap().missing);
        mark_missing(&conn, id, false)?;
        assert!(!find_by_id(&conn, id)?.unwrap().missing);

        set_gain(&conn, id, Some(-8.0))?;
        assert_eq!(find_by_id(&conn, id)?.unwrap().song_gain_db, Some(-8.0));
        set_gain(&conn, id, None)?;
        assert_eq!(find_by_id(&conn, id)?.unwrap().song_gain_db, None);
        Ok(())
    }

    #[test]
    fn list_paths_mtime_size_returns_all_tracks() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let a = insert(&conn, &sample("/music/b.flac"))?;
        let b = insert(&conn, &sample("/music/a.flac"))?;
        let mut no_meta = sample("/music/c.flac");
        no_meta.mtime_ms = None;
        no_meta.size_bytes = None;
        let c = insert(&conn, &no_meta)?;

        let rows = list_paths_mtime_size(&conn)?;
        assert_eq!(
            rows,
            [
                (
                    b,
                    "/music/a.flac".to_string(),
                    1_700_000_000_000,
                    25_000_000
                ),
                (
                    a,
                    "/music/b.flac".to_string(),
                    1_700_000_000_000,
                    25_000_000
                ),
                (c, "/music/c.flac".to_string(), 0, 0),
            ]
        );
        Ok(())
    }

    #[test]
    fn deleting_track_cascades_to_track_artists() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let mut up = sample("/music/a.flac");
        up.track_artists = vec![
            ("artist".to_string(), "X".to_string()),
            ("composer".to_string(), "Y".to_string()),
        ];
        let id = insert(&conn, &up)?;
        conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;

        let join_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM track_artists WHERE track_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        assert_eq!(join_count, 0);
        assert!(find_by_id(&conn, id)?.is_none());
        Ok(())
    }
}
