//! Versioned schema migrations for the SQLite database.
//!
//! Applied migrations are recorded in the `schema_version` table (one row per
//! applied version). [`migrate`] applies every migration whose version is
//! greater than the currently recorded maximum, in ascending order, each
//! inside its own transaction. To evolve the schema, append a new
//! [`Migration`] to [`MIGRATIONS`]; never edit or reorder an already-released
//! entry.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::{Connection, params};

/// A single, immutable schema change.
pub struct Migration {
    /// Strictly increasing version number; recorded in `schema_version`.
    pub version: i64,
    /// SQL batch applied atomically when this migration runs.
    pub sql: &'static str,
}

/// Ordered list of all migrations. Append-only.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: MIGRATION_1_INITIAL_SCHEMA,
    },
    Migration {
        version: 2,
        sql: MIGRATION_2_PLAYLISTS,
    },
    Migration {
        version: 3,
        sql: MIGRATION_3_DEFAULT_LIBRARY,
    },
    Migration {
        version: 4,
        sql: MIGRATION_4_PLAYLIST_ORDER,
    },
    Migration {
        version: 5,
        sql: MIGRATION_5_TRACK_LIBRARIES,
    },
    Migration {
        version: 6,
        sql: MIGRATION_6_FOLDER_LIBRARIES,
    },
    Migration {
        version: 7,
        sql: MIGRATION_7_ENGLISH_NAMES,
    },
];

/// Brings the database up to the latest schema version.
///
/// Safe to call repeatedly: already-applied migrations are skipped.
pub fn migrate(conn: &mut Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_version (
             version INTEGER PRIMARY KEY,
             applied_at INTEGER NOT NULL
         );",
    )
    .context("failed to create schema_version table")?;

    let current = schema_version(conn)?;
    for migration in MIGRATIONS {
        if migration.version <= current {
            continue;
        }
        let tx = conn
            .transaction()
            .context("failed to start migration transaction")?;
        tx.execute_batch(migration.sql)
            .with_context(|| format!("migration {} failed to apply", migration.version))?;
        tx.execute(
            "INSERT INTO schema_version (version, applied_at) VALUES (?1, ?2)",
            params![migration.version, now_millis()],
        )
        .with_context(|| format!("failed to record migration {}", migration.version))?;
        tx.commit()
            .with_context(|| format!("failed to commit migration {}", migration.version))?;
    }
    Ok(())
}

/// Returns the highest applied migration version, or `0` if the database has
/// never been migrated.
pub fn schema_version(conn: &Connection) -> anyhow::Result<i64> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_version')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(0);
    }
    let version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |row| row.get(0),
    )?;
    Ok(version)
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Migration 1: the full schema from PLAN.md §4.4 (tables, indexes, FTS5
/// search table + sync triggers) plus the seeded default libraries.
///
/// FTS5 choice: PLAN.md sketches `track_search` as a contentless FTS5 table
/// (`content=''`). A contentless table cannot be updated or deleted by rowid
/// without re-supplying the exact old tokens, which does not work for
/// trigger-driven updates where only the rowid is known. We therefore use a
/// regular (content-bearing) FTS5 table instead. The table name, the four
/// searchable columns and the `rowid == tracks.id` mapping are unchanged, so
/// search results map directly back to tracks (`track_search.rowid = tracks.id`).
///
/// The `track_search_source` view centralises the per-track FTS document
/// (title, album title, album + track artist names, composer names) so every
/// trigger can refresh rows with a single DELETE + INSERT pair.
const MIGRATION_1_INITIAL_SCHEMA: &str = r#"
CREATE TABLE libraries (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE artists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE albums (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,            -- stable identity (§4.3)
    title TEXT NOT NULL,
    year INTEGER,
    genre TEXT,
    album_gain_db REAL,                  -- NULL = no album offset
    cover_path TEXT,                     -- cached art file in cache dir
    cover_hash TEXT                      -- content hash for cache invalidation
);

CREATE TABLE album_artists (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL DEFAULT 0, -- preserve order of "A; B"
    PRIMARY KEY (album_id, artist_id)
);

CREATE TABLE album_libraries (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (album_id, library_id)
);

CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    dir TEXT NOT NULL,
    filename TEXT NOT NULL,
    album_id INTEGER REFERENCES albums(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    track_number INTEGER,
    total_tracks INTEGER,
    disc_number INTEGER,
    total_discs INTEGER,
    year INTEGER,
    genre TEXT,
    composer TEXT,          -- display string; normalized rows live in track_artists
    performer TEXT,
    comment TEXT,
    bitrate INTEGER,        -- bits/sec
    sample_rate INTEGER,
    channels INTEGER,
    duration_ms INTEGER,
    codec TEXT,
    song_gain_db REAL,      -- NULL = inherit album offset
    mtime_ms INTEGER,       -- for change detection
    size_bytes INTEGER,
    missing INTEGER NOT NULL DEFAULT 0,  -- soft-delete (see §7)
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE track_artists (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('artist','composer','performer')),
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (track_id, artist_id, role)
);

-- Indexes for the common read paths
CREATE INDEX idx_tracks_album     ON tracks(album_id);
CREATE INDEX idx_tracks_missing   ON tracks(missing);
CREATE INDEX idx_tracks_title     ON tracks(title COLLATE NOCASE);
CREATE INDEX idx_album_artists_artist ON album_artists(artist_id);
CREATE INDEX idx_track_artists_artist ON track_artists(artist_id);
CREATE INDEX idx_album_libraries_lib   ON album_libraries(library_id);

-- Full-text search document for one track (see the FTS5 note above).
CREATE VIEW track_search_source AS
SELECT
    t.id AS track_id,
    t.title AS title,
    COALESCE(al.title, '') AS album_title,
    COALESCE(
        (SELECT group_concat(name, '; ') FROM (
            SELECT name, MIN(pos) AS pos FROM (
                SELECT ar.name AS name, ta.position AS pos
                FROM track_artists ta
                JOIN artists ar ON ar.id = ta.artist_id
                WHERE ta.track_id = t.id AND ta.role = 'artist'
                UNION ALL
                SELECT ar.name AS name, aa.position AS pos
                FROM album_artists aa
                JOIN artists ar ON ar.id = aa.artist_id
                WHERE aa.album_id = t.album_id
            )
            GROUP BY name
            ORDER BY pos
        )),
        ''
    ) AS artist_names,
    COALESCE(
        (SELECT group_concat(name, '; ') FROM (
            SELECT ar.name AS name, MIN(ta.position) AS pos
            FROM track_artists ta
            JOIN artists ar ON ar.id = ta.artist_id
            WHERE ta.track_id = t.id AND ta.role = 'composer'
            GROUP BY ar.name
            ORDER BY pos
        )),
        ''
    ) AS composer_names
FROM tracks t
LEFT JOIN albums al ON al.id = t.album_id;

-- Full-text search (title / album title / artist / composer).
-- Regular (content-bearing) FTS5 table; rowid equals tracks.id.
CREATE VIRTUAL TABLE track_search USING fts5(
    title, album_title, artist_names, composer_names
);

-- Sync triggers: rebuild affected rows from track_search_source.
CREATE TRIGGER trg_tracks_search_insert AFTER INSERT ON tracks BEGIN
    DELETE FROM track_search WHERE rowid = NEW.id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = NEW.id;
END;

CREATE TRIGGER trg_tracks_search_update AFTER UPDATE OF title, album_id ON tracks BEGIN
    DELETE FROM track_search WHERE rowid = NEW.id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = NEW.id;
END;

CREATE TRIGGER trg_tracks_search_delete AFTER DELETE ON tracks BEGIN
    DELETE FROM track_search WHERE rowid = OLD.id;
END;

CREATE TRIGGER trg_track_artists_search_insert AFTER INSERT ON track_artists BEGIN
    DELETE FROM track_search WHERE rowid = NEW.track_id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = NEW.track_id;
END;

CREATE TRIGGER trg_track_artists_search_update AFTER UPDATE ON track_artists BEGIN
    DELETE FROM track_search WHERE rowid = NEW.track_id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = NEW.track_id;
    DELETE FROM track_search WHERE rowid = OLD.track_id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = OLD.track_id;
END;

CREATE TRIGGER trg_track_artists_search_delete AFTER DELETE ON track_artists BEGIN
    DELETE FROM track_search WHERE rowid = OLD.track_id;
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id = OLD.track_id;
END;

CREATE TRIGGER trg_album_artists_search_insert AFTER INSERT ON album_artists BEGIN
    DELETE FROM track_search WHERE rowid IN (SELECT id FROM tracks WHERE album_id = NEW.album_id);
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (SELECT id FROM tracks WHERE album_id = NEW.album_id);
END;

CREATE TRIGGER trg_album_artists_search_update AFTER UPDATE ON album_artists BEGIN
    DELETE FROM track_search WHERE rowid IN (SELECT id FROM tracks WHERE album_id = NEW.album_id);
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (SELECT id FROM tracks WHERE album_id = NEW.album_id);
    DELETE FROM track_search WHERE rowid IN (SELECT id FROM tracks WHERE album_id = OLD.album_id);
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (SELECT id FROM tracks WHERE album_id = OLD.album_id);
END;

CREATE TRIGGER trg_album_artists_search_delete AFTER DELETE ON album_artists BEGIN
    DELETE FROM track_search WHERE rowid IN (SELECT id FROM tracks WHERE album_id = OLD.album_id);
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (SELECT id FROM tracks WHERE album_id = OLD.album_id);
END;

CREATE TRIGGER trg_albums_search_update AFTER UPDATE OF title ON albums BEGIN
    DELETE FROM track_search WHERE rowid IN (SELECT id FROM tracks WHERE album_id = NEW.id);
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (SELECT id FROM tracks WHERE album_id = NEW.id);
END;

CREATE TRIGGER trg_artists_search_update AFTER UPDATE OF name ON artists BEGIN
    DELETE FROM track_search WHERE rowid IN (
        SELECT track_id FROM track_artists WHERE artist_id = NEW.id
        UNION
        SELECT t.id FROM tracks t
        JOIN album_artists aa ON aa.album_id = t.album_id
        WHERE aa.artist_id = NEW.id
    );
    INSERT INTO track_search(rowid, title, album_title, artist_names, composer_names)
    SELECT track_id, title, album_title, artist_names, composer_names
    FROM track_search_source WHERE track_id IN (
        SELECT track_id FROM track_artists WHERE artist_id = NEW.id
        UNION
        SELECT t.id FROM tracks t
        JOIN album_artists aa ON aa.album_id = t.album_id
        WHERE aa.artist_id = NEW.id
    );
END;

-- seeded: Music, Soundtrack, Audiobook, ASMR (user-extensible)
INSERT OR IGNORE INTO libraries(name) VALUES ('Music'), ('Soundtrack'), ('Audiobook'), ('ASMR');
"#;

/// Migration 2: playlists (PLAN.md §4.5). Manual playlists store ordered rows
/// in `playlist_tracks`; dynamic playlists store a serialized `FilterState` in
/// `playlists.filter_json`.
const MIGRATION_2_PLAYLISTS: &str = r#"
CREATE TABLE playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('manual','dynamic')),
    filter_json TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);

CREATE INDEX idx_playlist_tracks_playlist ON playlist_tracks(playlist_id);
"#;

/// Migration 3: marks the library that newly found albums get, so that it can
/// be renamed or removed like any other.
const MIGRATION_3_DEFAULT_LIBRARY: &str = r#"
ALTER TABLE libraries ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;
UPDATE libraries SET is_default = 1 WHERE name = 'Music' COLLATE NOCASE;
"#;

/// Migration 4: the user's order of the playlists. Ties sort by name.
const MIGRATION_4_PLAYLIST_ORDER: &str = "
ALTER TABLE playlists ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
";

/// Migration 5: libraries hold tracks instead of whole albums. Every track
/// starts in the libraries its album was in.
const MIGRATION_5_TRACK_LIBRARIES: &str = "
CREATE TABLE track_libraries (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (track_id, library_id)
) WITHOUT ROWID;
INSERT INTO track_libraries (track_id, library_id)
    SELECT t.id, al.library_id
    FROM tracks t JOIN album_libraries al ON al.album_id = t.album_id;
CREATE INDEX idx_track_libraries_lib ON track_libraries(library_id);
DROP TABLE album_libraries;
";

/// Migration 6: new tracks get the libraries of their folders instead of a
/// default one.
const MIGRATION_6_FOLDER_LIBRARIES: &str = "
CREATE TABLE folder_libraries (
    path TEXT NOT NULL,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (path, library_id)
) WITHOUT ROWID;
ALTER TABLE libraries DROP COLUMN is_default;
";

/// Migration 7: names the user gives artists to find them by.
const MIGRATION_7_ENGLISH_NAMES: &str = "
ALTER TABLE artists ADD COLUMN english_name TEXT;
";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, TempDb};

    const EXPECTED_TABLES: &[&str] = &[
        "libraries",
        "artists",
        "albums",
        "album_artists",
        "track_libraries",
        "folder_libraries",
        "tracks",
        "track_artists",
        "track_search",
        "schema_version",
        "playlists",
        "playlist_tracks",
    ];

    const EXPECTED_INDEXES: &[&str] = &[
        "idx_tracks_album",
        "idx_tracks_missing",
        "idx_tracks_title",
        "idx_album_artists_artist",
        "idx_track_artists_artist",
        "idx_track_libraries_lib",
        "idx_playlist_tracks_playlist",
    ];

    const EXPECTED_TRIGGERS: &[&str] = &[
        "trg_tracks_search_insert",
        "trg_tracks_search_update",
        "trg_tracks_search_delete",
        "trg_track_artists_search_insert",
        "trg_track_artists_search_update",
        "trg_track_artists_search_delete",
        "trg_album_artists_search_insert",
        "trg_album_artists_search_update",
        "trg_album_artists_search_delete",
        "trg_albums_search_update",
        "trg_artists_search_update",
    ];

    fn object_exists(conn: &Connection, kind: &str, name: &str) -> anyhow::Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2)",
            params![kind, name],
            |row| row.get(0),
        )?)
    }

    #[test]
    fn fresh_db_applies_all_migrations() -> anyhow::Result<()> {
        let db = Db::open_in_memory()?;
        let conn = db.lock();

        assert_eq!(schema_version(&conn)?, MIGRATIONS.len() as i64);

        for table in EXPECTED_TABLES {
            assert!(
                object_exists(&conn, "table", table)?,
                "missing table {table}"
            );
        }
        for index in EXPECTED_INDEXES {
            assert!(
                object_exists(&conn, "index", index)?,
                "missing index {index}"
            );
        }
        for trigger in EXPECTED_TRIGGERS {
            assert!(
                object_exists(&conn, "trigger", trigger)?,
                "missing trigger {trigger}"
            );
        }

        // Default libraries are seeded.
        let libraries: Vec<String> = conn
            .prepare("SELECT name FROM libraries ORDER BY id")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        assert_eq!(libraries, ["Music", "Soundtrack", "Audiobook", "ASMR"]);
        Ok(())
    }

    #[test]
    fn tracks_take_over_the_libraries_of_their_album() -> anyhow::Result<()> {
        let conn = Connection::open_in_memory()?;
        for migration in &MIGRATIONS[..4] {
            conn.execute_batch(migration.sql)?;
        }
        conn.execute_batch(
            "INSERT INTO albums (id, key, title) VALUES (1, 'a', 'A'), (2, 'b', 'B');
             INSERT INTO album_libraries (album_id, library_id) VALUES (1, 1), (1, 3), (2, 2);
             INSERT INTO tracks (id, path, dir, filename, album_id, title, added_at, updated_at)
             VALUES (1, '1', '', '', 1, '', 0, 0), (2, '2', '', '', 1, '', 0, 0),
                    (3, '3', '', '', 2, '', 0, 0);",
        )?;
        conn.execute_batch(MIGRATIONS[4].sql)?;
        let rows: Vec<(i64, i64)> = conn
            .prepare("SELECT track_id, library_id FROM track_libraries ORDER BY 1, 2")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        assert_eq!(rows, [(1, 1), (1, 3), (2, 1), (2, 3), (3, 2)]);
        Ok(())
    }

    #[test]
    fn dropping_the_default_library_keeps_libraries_and_artists() -> anyhow::Result<()> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        for migration in &MIGRATIONS[..5] {
            conn.execute_batch(migration.sql)?;
        }
        conn.execute_batch(
            "INSERT INTO artists (id, name) VALUES (1, 'A');
             INSERT INTO tracks (id, path, dir, filename, title, added_at, updated_at)
             VALUES (1, '1', '', '', '', 0, 0);
             INSERT INTO track_libraries (track_id, library_id) VALUES (1, 1), (1, 3);",
        )?;
        for migration in &MIGRATIONS[5..] {
            conn.execute_batch(migration.sql)?;
        }
        let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0));
        assert_eq!(count("SELECT COUNT(*) FROM libraries")?, 4);
        assert_eq!(count("SELECT COUNT(*) FROM track_libraries")?, 2);
        let unnamed = "SELECT COUNT(*) FROM artists WHERE name = 'A' AND english_name IS NULL";
        assert_eq!(count(unnamed)?, 1);
        Ok(())
    }

    #[test]
    fn reopen_is_idempotent() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let path = tmp.path().to_path_buf();
        {
            let db = Db::open(&path)?;
            let mut conn = db.lock();
            assert_eq!(schema_version(&conn)?, MIGRATIONS.len() as i64);
            migrate(&mut conn)?;
            assert_eq!(schema_version(&conn)?, MIGRATIONS.len() as i64);
        }
        {
            let db = Db::open(&path)?;
            let mut conn = db.lock();
            migrate(&mut conn)?;
            assert_eq!(schema_version(&conn)?, MIGRATIONS.len() as i64);
            let rows: i64 =
                conn.query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0))?;
            assert_eq!(
                rows,
                MIGRATIONS.len() as i64,
                "applied migrations must not be recorded twice"
            );
        }
        Ok(())
    }

    #[test]
    fn schema_version_is_zero_for_unmigrated_db() -> anyhow::Result<()> {
        let conn = Connection::open_in_memory()?;
        assert_eq!(schema_version(&conn)?, 0);
        Ok(())
    }

    #[test]
    fn search_index_tracks_inserts_updates_and_deletes() -> anyhow::Result<()> {
        let db = Db::open_in_memory()?;
        let conn = db.lock();

        conn.execute_batch(
            "INSERT INTO artists(id, name) VALUES (1, 'Alpha'), (2, 'Beta'), (3, 'ComposerX');
             INSERT INTO albums(id, key, title) VALUES (10, 'k10', 'Great Album');
             INSERT INTO tracks(id, path, dir, filename, album_id, title, added_at, updated_at)
                 VALUES (1, '/music/a.mp3', '/music', 'a.mp3', 10, 'Hello World', 0, 0);
             INSERT INTO album_artists(album_id, artist_id, position) VALUES (10, 1, 0), (10, 2, 1);
             INSERT INTO track_artists(track_id, artist_id, role, position) VALUES (1, 3, 'composer', 0);",
        )?;

        let row: (i64, String, String, String, String) = conn.query_row(
            "SELECT rowid, title, album_title, artist_names, composer_names FROM track_search",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        assert_eq!(
            row,
            (
                1,
                "Hello World".into(),
                "Great Album".into(),
                "Alpha; Beta".into(),
                "ComposerX".into()
            )
        );

        // rowid maps back to the track id.
        let hit: i64 = conn.query_row(
            "SELECT rowid FROM track_search WHERE track_search MATCH 'composerx'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(hit, 1);

        // Renaming an album artist updates the search row.
        conn.execute("UPDATE artists SET name = 'Gamma' WHERE id = 2", [])?;
        let names: String = conn.query_row(
            "SELECT artist_names FROM track_search WHERE rowid = 1",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(names, "Alpha; Gamma");

        // Renaming an album updates the search row.
        conn.execute(
            "UPDATE albums SET title = 'Renamed Album' WHERE id = 10",
            [],
        )?;
        let album_title: String = conn.query_row(
            "SELECT album_title FROM track_search WHERE rowid = 1",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(album_title, "Renamed Album");

        // Renaming the track updates the search row.
        conn.execute("UPDATE tracks SET title = 'Bye Now' WHERE id = 1", [])?;
        let title: String =
            conn.query_row("SELECT title FROM track_search WHERE rowid = 1", [], |r| {
                r.get(0)
            })?;
        assert_eq!(title, "Bye Now");

        // Deleting the track removes its search row.
        conn.execute("DELETE FROM tracks WHERE id = 1", [])?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM track_search", [], |r| r.get(0))?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    fn deleting_album_clears_search_album_fields() -> anyhow::Result<()> {
        let db = Db::open_in_memory()?;
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO artists(id, name) VALUES (1, 'Alpha');
             INSERT INTO albums(id, key, title) VALUES (10, 'k10', 'Great Album');
             INSERT INTO tracks(id, path, dir, filename, album_id, title, added_at, updated_at)
                 VALUES (1, '/music/a.mp3', '/music', 'a.mp3', 10, 'Song', 0, 0);
             INSERT INTO album_artists(album_id, artist_id, position) VALUES (10, 1, 0);",
        )?;

        conn.execute("DELETE FROM albums WHERE id = 10", [])?;

        // ON DELETE SET NULL on tracks.album_id fires the track update trigger.
        let row: (Option<i64>, String, String) = conn.query_row(
            "SELECT (SELECT album_id FROM tracks WHERE id = 1), album_title, artist_names FROM track_search WHERE rowid = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(row, (None, String::new(), String::new()));
        Ok(())
    }

    #[test]
    fn migrations_are_ordered_and_unique() {
        let mut last = 0;
        for migration in MIGRATIONS {
            assert!(
                migration.version > last,
                "migration versions must be strictly increasing"
            );
            last = migration.version;
        }
    }
}
