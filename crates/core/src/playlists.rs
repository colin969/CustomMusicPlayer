//! Playlist storage and resolution.
//!
//! Manual playlists keep an ordered membership in `playlist_tracks`; dynamic
//! playlists store a serialized [`query::FilterState`] and are resolved live
//! against the current library.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use rusqlite::{Connection, Row, params};

use crate::db::Db;
use crate::db::dao::tracks;
use crate::query;

/// The two playlist flavours. The lowercase serde names match the values of
/// the `playlists.kind` table CHECK constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistKind {
    Manual,
    Dynamic,
}

/// A row of the `playlists` table.
#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub kind: PlaylistKind,
    pub filter_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn kind_from_str(raw: &str) -> anyhow::Result<PlaylistKind> {
    match raw {
        "manual" => Ok(PlaylistKind::Manual),
        "dynamic" => Ok(PlaylistKind::Dynamic),
        other => bail!("unknown playlist kind {other:?}"),
    }
}

struct RawPlaylist {
    id: i64,
    name: String,
    kind: String,
    filter_json: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl RawPlaylist {
    fn into_playlist(self) -> anyhow::Result<Playlist> {
        Ok(Playlist {
            id: self.id,
            name: self.name,
            kind: kind_from_str(&self.kind)?,
            filter_json: self.filter_json,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

fn raw_from_row(row: &Row<'_>) -> rusqlite::Result<RawPlaylist> {
    Ok(RawPlaylist {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        filter_json: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

fn find_playlist(conn: &Connection, id: i64) -> anyhow::Result<Option<Playlist>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, filter_json, created_at, updated_at \
         FROM playlists WHERE id = ?1",
    )?;
    let mut rows = stmt.query_map(params![id], raw_from_row)?;
    match rows.next().transpose()? {
        Some(raw) => Ok(Some(raw.into_playlist()?)),
        None => Ok(None),
    }
}

/// Creates an empty manual playlist and returns its id.
pub fn create_manual(db: &Db, name: &str) -> anyhow::Result<i64> {
    let conn = db.lock();
    let now = now_millis();
    conn.execute(
        "INSERT INTO playlists (name, kind, filter_json, created_at, updated_at, position) \
         VALUES (?1, 'manual', NULL, ?2, ?3, \
                 (SELECT COALESCE(MAX(position), 0) + 1 FROM playlists))",
        params![name, now, now],
    )
    .with_context(|| format!("failed to create manual playlist {name:?}"))?;
    Ok(conn.last_insert_rowid())
}

/// Creates a dynamic playlist whose members are resolved from `filter`.
pub fn create_dynamic(db: &Db, name: &str, filter: &query::FilterState) -> anyhow::Result<i64> {
    let filter_json =
        serde_json::to_string(filter).context("failed to serialize playlist filter")?;
    let conn = db.lock();
    let now = now_millis();
    conn.execute(
        "INSERT INTO playlists (name, kind, filter_json, created_at, updated_at, position) \
         VALUES (?1, 'dynamic', ?2, ?3, ?4, \
                 (SELECT COALESCE(MAX(position), 0) + 1 FROM playlists))",
        params![name, filter_json, now, now],
    )
    .with_context(|| format!("failed to create dynamic playlist {name:?}"))?;
    Ok(conn.last_insert_rowid())
}

/// Lists every playlist in the user's order; new ones come last.
pub fn list(db: &Db) -> anyhow::Result<Vec<Playlist>> {
    let conn = db.lock();
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, filter_json, created_at, updated_at \
         FROM playlists ORDER BY position, name COLLATE NOCASE, id",
    )?;
    let rows = stmt.query_map([], raw_from_row)?;
    let mut out = Vec::new();
    for raw in rows {
        out.push(raw?.into_playlist()?);
    }
    Ok(out)
}

/// Saves the order of the playlists themselves.
pub fn arrange(db: &Db, ids: &[i64]) -> anyhow::Result<()> {
    let conn = db.lock();
    let tx = conn.unchecked_transaction()?;
    for (position, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE playlists SET position = ?2 WHERE id = ?1",
            params![id, position as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// `order` with the `moving` ids taken out and put back, together and in their
/// old order, in front of what was at index `to`.
pub fn move_to(order: &[i64], moving: &[i64], to: usize) -> Vec<i64> {
    let to = to.min(order.len());
    let (block, rest): (Vec<i64>, Vec<i64>) = order.iter().partition(|id| moving.contains(id));
    let to = to - order[..to].iter().filter(|id| moving.contains(id)).count();
    [&rest[..to], &block, &rest[to..]].concat()
}

/// Renames a playlist and bumps its `updated_at` timestamp.
pub fn rename(db: &Db, id: i64, new_name: &str) -> anyhow::Result<()> {
    let conn = db.lock();
    let affected = conn
        .execute(
            "UPDATE playlists SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, new_name, now_millis()],
        )
        .with_context(|| format!("failed to rename playlist {id}"))?;
    if affected == 0 {
        bail!("playlist {id} does not exist");
    }
    Ok(())
}

/// Deletes a playlist; membership rows cascade away via the foreign key.
pub fn delete(db: &Db, id: i64) -> anyhow::Result<()> {
    let conn = db.lock();
    conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])
        .with_context(|| format!("failed to delete playlist {id}"))?;
    Ok(())
}

/// Appends `track_ids` to a manual playlist in the given order, continuing
/// after the current maximum position.
///
/// Track ids already present in the playlist are ignored, and ids that do not
/// exist in `tracks` are skipped so a batch add cannot fail partway through.
pub fn add_tracks(db: &Db, playlist_id: i64, track_ids: &[i64]) -> anyhow::Result<()> {
    let conn = db.lock();
    let tx = conn.unchecked_transaction()?;

    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM playlists WHERE id = ?1)",
        params![playlist_id],
        |row| row.get(0),
    )?;
    if !exists {
        bail!("playlist {playlist_id} does not exist");
    }

    let mut next_position: i64 = tx.query_row(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_tracks WHERE playlist_id = ?1",
        params![playlist_id],
        |row| row.get(0),
    )?;

    for &track_id in track_ids {
        if tracks::find_by_id(&tx, track_id)?.is_none() {
            continue;
        }
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position) \
             VALUES (?1, ?2, ?3)",
            params![playlist_id, track_id, next_position],
        )?;
        if inserted > 0 {
            next_position += 1;
        }
    }

    tx.commit()?;
    Ok(())
}

/// Removes a single track from a playlist. Missing memberships are a no-op.
pub fn remove_track(db: &Db, playlist_id: i64, track_id: i64) -> anyhow::Result<()> {
    let conn = db.lock();
    conn.execute(
        "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
        params![playlist_id, track_id],
    )
    .with_context(|| format!("failed to remove track {track_id} from playlist {playlist_id}"))?;
    Ok(())
}

/// Replaces the order of a manual playlist. Members not in `track_ids` keep
/// their relative order at the end.
pub fn set_order(db: &Db, playlist_id: i64, track_ids: &[i64]) -> anyhow::Result<()> {
    let mut order = track_ids.to_vec();
    order.extend(
        resolve(db, playlist_id)?
            .into_iter()
            .filter(|id| !track_ids.contains(id)),
    );
    let conn = db.lock();
    let tx = conn.unchecked_transaction()?;
    for (position, track_id) in order.iter().enumerate() {
        tx.execute(
            "UPDATE playlist_tracks SET position = ?3 WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id, position as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// The playlist's tracks, ready to display. Missing files are left out.
pub fn tracks_of(db: &Db, playlist: &Playlist) -> anyhow::Result<Vec<query::TrackRow>> {
    match playlist.kind {
        PlaylistKind::Manual => {
            query::playlist_tracks(db, playlist.id, &resolve(db, playlist.id)?).map_err(Into::into)
        }
        PlaylistKind::Dynamic => Ok(query::tracks(db, &saved_filter(playlist)?)?),
    }
}

fn saved_filter(playlist: &Playlist) -> anyhow::Result<query::FilterState> {
    let json = playlist
        .filter_json
        .as_ref()
        .with_context(|| format!("dynamic playlist {} has no filter", playlist.id))?;
    serde_json::from_str(json)
        .with_context(|| format!("failed to parse filter of playlist {}", playlist.id))
}

/// Resolves a playlist to an ordered list of track ids.
///
/// Manual playlists return their stored position order. Dynamic playlists run
/// the saved [`query::FilterState`] through [`query::tracks`] so they reflect
/// the current library. Errors when the playlist does not exist.
pub fn resolve(db: &Db, playlist_id: i64) -> anyhow::Result<Vec<i64>> {
    let playlist = {
        let conn = db.lock();
        find_playlist(&conn, playlist_id)?
    }
    .ok_or_else(|| anyhow::anyhow!("playlist {playlist_id} does not exist"))?;

    match playlist.kind {
        PlaylistKind::Manual => {
            let conn = db.lock();
            let mut stmt = conn.prepare(
                "SELECT track_id FROM playlist_tracks \
                 WHERE playlist_id = ?1 ORDER BY position",
            )?;
            let rows = stmt.query_map(params![playlist_id], |row| row.get::<_, i64>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row?);
            }
            Ok(ids)
        }
        PlaylistKind::Dynamic => {
            let filter = saved_filter(&playlist)?;
            let rows = query::tracks(db, &filter)?;
            Ok(rows.into_iter().map(|row| row.id).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::db::dao::albums::{self, AlbumUpsert};
    use crate::db::dao::libraries;
    use crate::db::dao::tracks::TrackUpsert;

    fn insert_track(
        conn: &Connection,
        album_id: i64,
        path: &str,
        title: &str,
        track_number: i32,
    ) -> anyhow::Result<i64> {
        let (dir, filename) = match path.rsplit_once('/') {
            Some((dir, filename)) => (dir.to_string(), filename.to_string()),
            None => (String::new(), path.to_string()),
        };
        tracks::insert(
            conn,
            &TrackUpsert {
                path: path.to_string(),
                dir,
                filename,
                album_id: Some(album_id),
                title: title.to_string(),
                track_number: Some(track_number),
                total_tracks: None,
                disc_number: Some(1),
                total_discs: None,
                year: None,
                genre: None,
                composer: None,
                performer: None,
                comment: None,
                bitrate: None,
                sample_rate: None,
                channels: None,
                duration_ms: None,
                codec: None,
                song_gain_db: None,
                mtime_ms: None,
                size_bytes: None,
                missing: false,
                added_at: 0,
                updated_at: 0,
                track_artists: Vec::new(),
            },
        )
    }

    struct Seeded {
        album_id: i64,
        library_id: i64,
        tracks: Vec<i64>,
    }

    fn seed(tmp: &TempDb) -> anyhow::Result<Seeded> {
        let conn = tmp.db().lock();
        let library_id = libraries::find_or_create(&conn, "Music")?;
        let album_id = albums::find_or_create(
            &conn,
            &AlbumUpsert {
                key: "playlist-seed-album".to_string(),
                title: "Seed Album".to_string(),
                year: Some(2020),
                genre: None,
                album_gain_db: None,
                cover_path: None,
                cover_hash: None,
                album_artists: vec!["Seed Artist".to_string()],
            },
        )?;
        let mut tracks = Vec::new();
        for (index, title) in ["Alpha", "Beta", "Gamma", "Delta"].iter().enumerate() {
            let path = format!("/music/{}.flac", title.to_ascii_lowercase());
            tracks.push(insert_track(
                &conn,
                album_id,
                &path,
                title,
                index as i32 + 1,
            )?);
        }
        for id in &tracks {
            crate::db::dao::tracks::set_libraries(&conn, *id, &[library_id])?;
        }
        Ok(Seeded {
            album_id,
            library_id,
            tracks,
        })
    }

    #[test]
    fn manual_order_round_trips() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let seeded = seed(&tmp)?;
        let db = tmp.db();
        let [a, b, c, d] = seeded.tracks[..] else {
            unreachable!("seed inserts four tracks")
        };

        let playlist = create_manual(db, "Favorites")?;
        add_tracks(db, playlist, &[a, b, c])?;
        assert_eq!(resolve(db, playlist)?, vec![a, b, c]);

        // Duplicates are ignored and do not perturb the stored order.
        add_tracks(db, playlist, &[b])?;
        assert_eq!(resolve(db, playlist)?, vec![a, b, c]);

        remove_track(db, playlist, b)?;
        assert_eq!(resolve(db, playlist)?, vec![a, c]);

        // New additions continue after the current maximum position.
        add_tracks(db, playlist, &[d])?;
        assert_eq!(resolve(db, playlist)?, vec![a, c, d]);

        let listed = list(db)?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, playlist);
        assert_eq!(listed[0].name, "Favorites");
        assert_eq!(listed[0].kind, PlaylistKind::Manual);
        assert_eq!(listed[0].filter_json, None);

        rename(db, playlist, "Renamed")?;
        assert_eq!(list(db)?[0].name, "Renamed");
        Ok(())
    }

    #[test]
    fn dynamic_reresolves_after_library_change() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let seeded = seed(&tmp)?;
        let db = tmp.db();

        let filter = query::FilterState {
            library_ids: vec![seeded.library_id],
            ..Default::default()
        };
        let playlist = create_dynamic(db, "Music only", &filter)?;

        let first = resolve(db, playlist)?;
        assert_eq!(first.len(), 4);
        for track_id in &seeded.tracks {
            assert!(first.contains(track_id));
        }

        let new_track = {
            let conn = db.lock();
            let id = insert_track(&conn, seeded.album_id, "/music/epsilon.flac", "Epsilon", 5)?;
            crate::db::dao::tracks::set_libraries(&conn, id, &[seeded.library_id])?;
            id
        };

        let second = resolve(db, playlist)?;
        assert_eq!(second.len(), 5);
        assert!(second.contains(&new_track));

        let listed = list(db)?;
        assert_eq!(listed[0].kind, PlaylistKind::Dynamic);
        assert!(listed[0].filter_json.is_some());
        Ok(())
    }

    #[test]
    fn delete_cascades_playlist_tracks() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let seeded = seed(&tmp)?;
        let db = tmp.db();
        let [a, b, ..] = seeded.tracks[..] else {
            unreachable!("seed inserts four tracks")
        };

        let playlist = create_manual(db, "Temporary")?;
        add_tracks(db, playlist, &[a, b])?;

        {
            let conn = db.lock();
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1",
                params![playlist],
                |row| row.get(0),
            )?;
            assert_eq!(count, 2);
        }

        delete(db, playlist)?;

        let conn = db.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist],
            |row| row.get(0),
        )?;
        assert_eq!(count, 0);
        drop(conn);
        assert!(list(db)?.is_empty());
        Ok(())
    }

    #[test]
    fn resolve_missing_playlist_errors() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let db = tmp.db();
        assert!(resolve(db, 999).is_err());
        Ok(())
    }

    #[test]
    fn blocks_move_together() {
        let order = [1, 2, 3, 4, 5];
        assert_eq!(move_to(&order, &[2, 4], 0), [2, 4, 1, 3, 5]);
        assert_eq!(move_to(&order, &[2, 4], 5), [1, 3, 5, 2, 4]);
        assert_eq!(move_to(&order, &[2, 4], 3), [1, 3, 2, 4, 5]);
        // Dropped onto itself.
        assert_eq!(move_to(&order, &[2], 1), order);
        assert_eq!(move_to(&order, &[2], 2), order);
    }

    #[test]
    fn playlists_can_be_arranged_and_new_ones_come_last() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let db = tmp.db();
        let b = create_manual(db, "B")?;
        let a = create_dynamic(db, "A", &Default::default())?;
        arrange(db, &[a, b])?;
        let c = create_manual(db, "0")?;
        let ids: Vec<i64> = list(db)?.iter().map(|playlist| playlist.id).collect();
        assert_eq!(ids, [a, b, c]);
        Ok(())
    }
}
