//! DAO for the `libraries` table.

use anyhow::Context;
use rusqlite::{Connection, params};

/// Returns the id of the library named `name` (matched case-insensitively),
/// inserting a new row if none exists.
pub fn find_or_create(conn: &Connection, name: &str) -> anyhow::Result<i64> {
    if let Some(id) = find_by_name(conn, name)? {
        return Ok(id);
    }
    conn.execute(
        "INSERT OR IGNORE INTO libraries (name) VALUES (?1)",
        params![name],
    )
    .with_context(|| format!("failed to insert library {name:?}"))?;
    find_by_name(conn, name)?
        .ok_or_else(|| anyhow::anyhow!("library {name:?} missing after insert"))
}

/// Returns the library's name for `id`, if the row exists.
pub fn by_id(conn: &Connection, id: i64) -> anyhow::Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT name FROM libraries WHERE id = ?1")?;
    let mut rows = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
    Ok(rows.next().transpose()?)
}

/// Lists all libraries as `(id, name)`, ordered by name.
pub fn list(conn: &Connection) -> anyhow::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, name FROM libraries ORDER BY name COLLATE NOCASE")?;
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
    let mut stmt = conn.prepare("SELECT id FROM libraries WHERE name = ?1 COLLATE NOCASE")?;
    let mut rows = stmt.query_map(params![name], |row| row.get::<_, i64>(0))?;
    Ok(rows.next().transpose()?)
}

/// The library tracks of new albums get, or `None` if the user removed it.
pub fn default_id(conn: &Connection) -> anyhow::Result<Option<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM libraries WHERE is_default = 1")?;
    let mut rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
    Ok(rows.next().transpose()?)
}

/// Renames a library. Fails if the name is taken.
pub fn rename(conn: &Connection, id: i64, name: &str) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE libraries SET name = ?2 WHERE id = ?1",
        params![id, name],
    )?;
    Ok(())
}

/// Deletes a library. Its tracks stay, without this tag.
pub fn delete(conn: &Connection, id: i64) -> anyhow::Result<()> {
    conn.execute("DELETE FROM libraries WHERE id = ?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;

    #[test]
    fn seeded_libraries_present() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let names: Vec<String> = list(&conn)?.into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["ASMR", "Audiobook", "Music", "Soundtrack"]);
        Ok(())
    }

    #[test]
    fn find_or_create_is_case_insensitive() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let music = find_or_create(&conn, "Music")?;
        let same = find_or_create(&conn, "MUSIC")?;
        assert_eq!(music, same);
        assert_eq!(by_id(&conn, music)?.as_deref(), Some("Music"));

        let jazz = find_or_create(&conn, "Jazz")?;
        assert_eq!(by_id(&conn, jazz)?.as_deref(), Some("Jazz"));
        assert_ne!(jazz, music);
        assert_eq!(by_id(&conn, 999_999)?, None);

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM libraries", [], |r| r.get(0))?;
        assert_eq!(count, 5);
        Ok(())
    }
}
