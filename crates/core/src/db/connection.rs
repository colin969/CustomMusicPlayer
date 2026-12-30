//! Connection handling for the application's SQLite database.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::Connection;

use super::migrations;

/// A SQLite connection shared behind a mutex.
///
/// Every connection is configured with `journal_mode=WAL` (so the UI can read
/// while a background scan writes) and `foreign_keys=ON` (so the cascades
/// declared in the schema are enforced), then any pending migrations are
/// applied before the handle is returned.
#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    /// Opens (creating if necessary) the database file at `path`, configures
    /// the connection and applies pending migrations.
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open database at {}", path.display()))?;
        Self::from_connection(conn)
    }

    /// Opens a private in-memory database and applies all migrations.
    pub fn open_in_memory() -> anyhow::Result<Self> {
        let conn = Connection::open_in_memory().context("failed to open in-memory database")?;
        Self::from_connection(conn)
    }

    fn from_connection(mut conn: Connection) -> anyhow::Result<Self> {
        configure_connection(&conn)?;
        migrations::migrate(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Returns a clone of the shared connection handle.
    pub fn connection(&self) -> Arc<Mutex<Connection>> {
        Arc::clone(&self.conn)
    }

    /// Locks the shared connection. Poisoning is recovered from so a panicking
    /// test or worker thread does not permanently brick the database handle.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Applies the per-connection PRAGMAs. Called for every opened connection.
fn configure_connection(conn: &Connection) -> anyhow::Result<()> {
    // WAL is persistent for file databases; in-memory databases cannot use it
    // and simply report "memory" back, so the returned mode is not asserted.
    let _mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
        .context("failed to enable WAL journal mode")?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .context("failed to enable foreign key enforcement")?;
    Ok(())
}

/// A migrated [`Db`] living in a unique temporary directory that is removed
/// when this guard is dropped. Intended for tests.
pub struct TempDb {
    dir: PathBuf,
    path: PathBuf,
    db: Db,
}

impl TempDb {
    /// Creates a unique temporary directory, opens `library.db` inside it
    /// (applying migrations) and returns the guard.
    pub fn new() -> anyhow::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "custom-music-player-t04-{}-{}-{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create temp dir {}", dir.display()))?;
        let path = dir.join("library.db");
        let db = Db::open(&path)?;
        Ok(Self { dir, path, db })
    }

    /// The opened database handle.
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Path to the database file inside the temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The temporary directory holding the database file.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_file_enables_wal_and_foreign_keys() -> anyhow::Result<()> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
        assert_eq!(fk, 1);
        Ok(())
    }

    #[test]
    fn reopening_file_keeps_wal() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "custom-music-player-t04-reopen-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let path = dir.join("library.db");

        for _ in 0..2 {
            let db = Db::open(&path)?;
            let conn = db.lock();
            let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
            assert_eq!(mode.to_ascii_lowercase(), "wal");
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
