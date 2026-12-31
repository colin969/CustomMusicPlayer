//! DAO for the `artists` table.

use anyhow::Context;
use rusqlite::{Connection, params};

/// Returns the id of the artist named `name` (matched case-insensitively),
/// inserting a new row if none exists.
pub fn find_or_create(conn: &Connection, name: &str) -> anyhow::Result<i64> {
    if let Some(id) = find_by_name(conn, name)? {
        return Ok(id);
    }
    conn.execute(
        "INSERT OR IGNORE INTO artists (name) VALUES (?1)",
        params![name],
    )
    .with_context(|| format!("failed to insert artist {name:?}"))?;
    find_by_name(conn, name)?.ok_or_else(|| anyhow::anyhow!("artist {name:?} missing after insert"))
}

/// Returns the artist's name for `id`, if the row exists.
pub fn by_id(conn: &Connection, id: i64) -> anyhow::Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT name FROM artists WHERE id = ?1")?;
    let mut rows = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
    Ok(rows.next().transpose()?)
}

/// The English name the user gave the artist, if any.
pub fn english_name(conn: &Connection, id: i64) -> anyhow::Result<Option<String>> {
    let sql = "SELECT english_name FROM artists WHERE id = ?1";
    Ok(conn.query_row(sql, params![id], |row| row.get(0))?)
}

/// Sets the English name, or removes it if it is empty. Files do not change.
pub fn set_english_name(conn: &Connection, id: i64, name: &str) -> anyhow::Result<()> {
    let name = Some(name.trim()).filter(|name| !name.is_empty());
    conn.execute(
        "UPDATE artists SET english_name = ?2 WHERE id = ?1",
        params![id, name],
    )?;
    Ok(())
}

/// A few files by this artist alone, whose sort tags may hold a Latin name.
pub fn sample_files(conn: &Connection, id: i64) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT t.path FROM tracks t JOIN album_artists aa ON aa.album_id = t.album_id
         WHERE aa.artist_id = ?1 AND t.missing = 0
           AND (SELECT COUNT(*) FROM album_artists o WHERE o.album_id = t.album_id) = 1
         GROUP BY t.album_id ORDER BY t.id LIMIT 3",
    )?;
    let paths = stmt.query_map(params![id], |row| row.get(0))?;
    Ok(paths.collect::<rusqlite::Result<_>>()?)
}

/// Lists all artists as `(id, name)`, ordered by name.
pub fn list(conn: &Connection) -> anyhow::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, name FROM artists ORDER BY name COLLATE NOCASE")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn find_by_name(conn: &Connection, name: &str) -> anyhow::Result<Option<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM artists WHERE name = ?1 COLLATE NOCASE")?;
    let mut rows = stmt.query_map(params![name], |row| row.get::<_, i64>(0))?;
    Ok(rows.next().transpose()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;

    #[test]
    fn find_or_create_is_case_insensitive() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let first = find_or_create(&conn, "a")?;
        let second = find_or_create(&conn, "A")?;
        let third = find_or_create(&conn, "a")?;
        assert_eq!(first, second);
        assert_eq!(first, third);

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM artists", [], |row| row.get(0))?;
        assert_eq!(count, 1);
        assert_eq!(by_id(&conn, first)?.as_deref(), Some("a"));
        assert_eq!(by_id(&conn, 999_999)?, None);
        Ok(())
    }

    #[test]
    fn list_orders_by_name() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let zed = find_or_create(&conn, "Zed")?;
        let amy = find_or_create(&conn, "amy")?;
        let bob = find_or_create(&conn, "Bob")?;

        let listed = list(&conn)?;
        let names: Vec<&str> = listed.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["amy", "Bob", "Zed"]);
        assert_eq!(listed[0].0, amy);
        assert_eq!(listed[1].0, bob);
        assert_eq!(listed[2].0, zed);
        Ok(())
    }
}
