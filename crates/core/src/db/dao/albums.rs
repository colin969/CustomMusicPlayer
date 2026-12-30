//! DAO for the `albums` table and `album_artists`.

use std::collections::HashSet;

use anyhow::Context;
use rusqlite::{Connection, Row, params};

use super::artists;

/// A row of the `albums` table.
#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub id: i64,
    pub key: String,
    pub title: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub album_gain_db: Option<f64>,
    pub cover_path: Option<String>,
    pub cover_hash: Option<String>,
}

/// Values used to create an album together with its ordered album artists.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumUpsert {
    pub key: String,
    pub title: String,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub album_gain_db: Option<f64>,
    pub cover_path: Option<String>,
    pub cover_hash: Option<String>,
    pub album_artists: Vec<String>,
}

/// Returns the id of the album with `key`, creating the album (plus its
/// `album_artists` rows) in one transaction when absent.
///
/// An existing album is returned untouched: app-owned fields such as
/// `album_gain_db` and cover metadata are never clobbered.
pub fn find_or_create(conn: &Connection, upsert: &AlbumUpsert) -> anyhow::Result<i64> {
    let tx = conn.unchecked_transaction()?;
    if let Some(id) = by_key(&tx, &upsert.key)? {
        return Ok(id);
    }

    tx.execute(
        "INSERT INTO albums (key, title, year, genre, album_gain_db, cover_path, cover_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &upsert.key,
            &upsert.title,
            upsert.year,
            &upsert.genre,
            upsert.album_gain_db,
            &upsert.cover_path,
            &upsert.cover_hash,
        ],
    )
    .with_context(|| format!("failed to insert album {:?}", upsert.key))?;
    let album_id = tx.last_insert_rowid();

    let mut seen_artists = HashSet::new();
    let mut position = 0i64;
    for name in &upsert.album_artists {
        let artist_id = artists::find_or_create(&tx, name)?;
        if seen_artists.insert(artist_id) {
            tx.execute(
                "INSERT INTO album_artists (album_id, artist_id, position)
                 VALUES (?1, ?2, ?3)",
                params![album_id, artist_id, position],
            )?;
            position += 1;
        }
    }

    tx.commit()?;
    Ok(album_id)
}

/// Gives an album a new identity, keeping its id and with it everything that
/// refers to it: volume offset and saved filters.
pub fn rename(
    conn: &Connection,
    album_id: i64,
    key: &str,
    title: &str,
    album_artists: &[String],
) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE albums SET key = ?2, title = ?3 WHERE id = ?1",
        params![album_id, key, title],
    )?;
    tx.execute(
        "DELETE FROM album_artists WHERE album_id = ?1",
        params![album_id],
    )?;
    for (position, name) in album_artists.iter().enumerate() {
        let artist_id = artists::find_or_create(&tx, name)?;
        tx.execute(
            "INSERT OR IGNORE INTO album_artists (album_id, artist_id, position)
             VALUES (?1, ?2, ?3)",
            params![album_id, artist_id, position as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Deletes the album if no track, not even a missing one, belongs to it.
pub fn delete_if_empty(conn: &Connection, album_id: i64) -> anyhow::Result<()> {
    conn.execute(
        "DELETE FROM albums WHERE id = ?1
         AND NOT EXISTS (SELECT 1 FROM tracks WHERE album_id = ?1)",
        params![album_id],
    )?;
    Ok(())
}

/// Looks up an album id by its stable `key`.
pub fn by_key(conn: &Connection, key: &str) -> anyhow::Result<Option<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM albums WHERE key = ?1")?;
    let mut rows = stmt.query_map(params![key], |row| row.get::<_, i64>(0))?;
    Ok(rows.next().transpose()?)
}

/// Loads an album by id.
pub fn by_id(conn: &Connection, id: i64) -> anyhow::Result<Option<Album>> {
    let mut stmt = conn.prepare(
        "SELECT id, key, title, year, genre, album_gain_db, cover_path, cover_hash
         FROM albums WHERE id = ?1",
    )?;
    let mut rows = stmt.query_map(params![id], album_from_row)?;
    Ok(rows.next().transpose()?)
}

/// Sets (or clears) the app-owned album gain offset.
pub fn set_gain(conn: &Connection, album_id: i64, gain_db: Option<f64>) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE albums SET album_gain_db = ?2 WHERE id = ?1",
        params![album_id, gain_db],
    )?;
    Ok(())
}

/// Lists the album's artist names ordered by their `position`.
pub fn album_artists(conn: &Connection, album_id: i64) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT ar.name
         FROM album_artists aa
         JOIN artists ar ON ar.id = aa.artist_id
         WHERE aa.album_id = ?1
         ORDER BY aa.position, aa.artist_id",
    )?;
    let rows = stmt.query_map(params![album_id], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn album_from_row(row: &Row<'_>) -> rusqlite::Result<Album> {
    Ok(Album {
        id: row.get(0)?,
        key: row.get(1)?,
        title: row.get(2)?,
        year: row.get(3)?,
        genre: row.get(4)?,
        album_gain_db: row.get(5)?,
        cover_path: row.get(6)?,
        cover_hash: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;

    fn upsert(key: &str, artists: &[&str]) -> AlbumUpsert {
        AlbumUpsert {
            key: key.to_string(),
            title: "Album Title".to_string(),
            year: Some(2020),
            genre: Some("Rock".to_string()),
            album_gain_db: None,
            cover_path: None,
            cover_hash: None,
            album_artists: artists.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn create_album_with_ordered_artists() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let id = find_or_create(&conn, &upsert("key-1", &["A", "B"]))?;
        assert_eq!(by_key(&conn, "key-1")?, Some(id));
        assert_eq!(by_key(&conn, "missing")?, None);

        assert_eq!(album_artists(&conn, id)?, ["A", "B"]);
        let positions: Vec<(String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT ar.name, aa.position
                 FROM album_artists aa
                 JOIN artists ar ON ar.id = aa.artist_id
                 WHERE aa.album_id = ?1
                 ORDER BY aa.position",
            )?;
            let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r?);
            }
            v
        };
        assert_eq!(positions, [("A".to_string(), 0), ("B".to_string(), 1)]);

        let artist_count: i64 = conn.query_row("SELECT COUNT(*) FROM artists", [], |r| r.get(0))?;
        assert_eq!(artist_count, 2);
        let mut stmt = conn.prepare("SELECT name FROM artists ORDER BY name")?;
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        assert_eq!(names, ["A", "B"]);

        let album = by_id(&conn, id)?.expect("album row");
        assert_eq!(album.key, "key-1");
        assert_eq!(album.title, "Album Title");
        assert_eq!(album.year, Some(2020));
        assert_eq!(album.genre.as_deref(), Some("Rock"));
        assert_eq!(album.album_gain_db, None);
        assert_eq!(by_id(&conn, 999_999)?, None);
        Ok(())
    }

    #[test]
    fn find_or_create_is_idempotent_and_preserves_app_metadata() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let id = find_or_create(&conn, &upsert("key-1", &["A", "B"]))?;
        set_gain(&conn, id, Some(-6.5))?;

        let again = find_or_create(&conn, &upsert("key-1", &["C"]))?;
        assert_eq!(again, id);
        assert_eq!(album_artists(&conn, id)?, ["A", "B"]);
        assert_eq!(by_id(&conn, id)?.unwrap().album_gain_db, Some(-6.5));
        Ok(())
    }

    #[test]
    fn set_gain_updates_album_gain_db() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let id = find_or_create(&conn, &upsert("key-1", &["A"]))?;
        assert_eq!(by_id(&conn, id)?.unwrap().album_gain_db, None);

        set_gain(&conn, id, Some(-3.25))?;
        assert_eq!(by_id(&conn, id)?.unwrap().album_gain_db, Some(-3.25));

        set_gain(&conn, id, None)?;
        assert_eq!(by_id(&conn, id)?.unwrap().album_gain_db, None);
        Ok(())
    }

    #[test]
    fn deleting_album_cascades_to_join_tables() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let id = find_or_create(&conn, &upsert("key-1", &["A", "B"]))?;
        conn.execute("DELETE FROM albums WHERE id = ?1", params![id])?;

        let join_artists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM album_artists WHERE album_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        assert_eq!(join_artists, 0);

        // Artist rows themselves are shared and must survive the cascade.
        let artists_left: i64 = conn.query_row("SELECT COUNT(*) FROM artists", [], |r| r.get(0))?;
        assert_eq!(artists_left, 2);
        Ok(())
    }
}
