//! Libraries set on folders. Newly scanned tracks join those of every folder
//! above them. Tracks that are already in the library do not change.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

use crate::db::dao::tracks;
use crate::scan::is_hidden_or_denied;

/// The libraries set on each folder, by canonical path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderLibraries(BTreeMap<PathBuf, BTreeSet<i64>>);

impl FolderLibraries {
    pub fn load(conn: &Connection) -> anyhow::Result<Self> {
        let mut stmt = conn.prepare_cached("SELECT path, library_id FROM folder_libraries")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
        let mut folders = Self::default();
        for row in rows {
            let (path, library) = row?;
            folders.0.entry(path.into()).or_default().insert(library);
        }
        Ok(folders)
    }

    /// Libraries set on this very folder.
    pub fn own(&self, folder: &Path) -> BTreeSet<i64> {
        self.0.get(folder).cloned().unwrap_or_default()
    }

    /// Libraries that a file or folder gets from the folders above it.
    pub fn inherited(&self, path: &Path) -> BTreeSet<i64> {
        let above = path.ancestors().skip(1);
        above.flat_map(|folder| self.own(folder)).collect()
    }

    /// The nearest folder above `path` that has the library.
    pub fn source<'a>(&self, path: &'a Path, library: i64) -> Option<&'a Path> {
        let mut above = path.ancestors().skip(1);
        above.find(|folder| {
            self.0
                .get(*folder)
                .is_some_and(|set| set.contains(&library))
        })
    }
}

/// Adds a folder to a library, or takes it out.
pub fn set(conn: &Connection, folder: &Path, library: i64, on: bool) -> anyhow::Result<()> {
    let sql = if on {
        "INSERT OR IGNORE INTO folder_libraries (path, library_id) VALUES (?1, ?2)"
    } else {
        "DELETE FROM folder_libraries WHERE path = ?1 AND library_id = ?2"
    };
    conn.execute(sql, params![folder.to_string_lossy(), library])?;
    Ok(())
}

/// Libraries for a new track: those of the folders it is in, and those that
/// all tracks of its album were given besides the ones from their own folders.
pub(crate) fn for_new_track(
    conn: &Connection,
    path: &Path,
    album_id: i64,
) -> anyhow::Result<Vec<i64>> {
    let folders = FolderLibraries::load(conn)?;
    let mut stmt = conn.prepare_cached("SELECT id, path FROM tracks WHERE album_id = ?1")?;
    let rows = stmt.query_map([album_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut common: Option<BTreeSet<i64>> = None;
    for row in rows {
        let (id, other) = row?;
        let from_folders = folders.inherited(Path::new(&other));
        let mut given: BTreeSet<i64> = tracks::libraries_for(conn, id)?.into_iter().collect();
        given.retain(|library| !from_folders.contains(library));
        if let Some(common) = &common {
            given.retain(|library| common.contains(library));
        }
        let done = given.is_empty();
        common = Some(given);
        if done {
            break;
        }
    }
    let mut libraries = folders.inherited(path);
    libraries.extend(common.unwrap_or_default());
    Ok(libraries.into_iter().collect())
}

/// A folder as listed for browsing.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// Canonical, as in the paths of scanned tracks.
    pub path: PathBuf,
    pub name: String,
    pub has_children: bool,
    /// Has libraries, or folders in it do, but is not on the disk (now).
    pub missing: bool,
}

/// The folders in `parent` that a scan would look into, by name. Reads the
/// disk, so call it in the background.
pub fn children(parent: &Path, folders: &FolderLibraries) -> Vec<Folder> {
    let mut list: Vec<Folder> = subfolders(parent)
        .filter_map(|(name, path)| {
            let path = fs::canonicalize(path).ok()?;
            let has_children = subfolders(&path).next().is_some();
            Some(Folder {
                path,
                name,
                has_children,
                missing: false,
            })
        })
        .collect();
    for marked in folders.0.keys() {
        let Some(below) = marked
            .strip_prefix(parent)
            .ok()
            .and_then(|rest| rest.iter().next())
        else {
            continue;
        };
        let path = parent.join(below);
        if list.iter().all(|folder| folder.path != path) && !path.exists() {
            list.push(Folder {
                name: below.to_string_lossy().into_owned(),
                has_children: folders.0.keys().any(|k| *k != path && k.starts_with(&path)),
                path,
                missing: true,
            });
        }
    }
    list.sort_by_cached_key(|folder| (folder.name.to_lowercase(), folder.name.clone()));
    list
}

fn subfolders(parent: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    entries.filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        // Follows links, like a scan. Only those need another look at the disk.
        let kind = entry.file_type().ok()?;
        let is_dir = kind.is_dir() || (kind.is_symlink() && path.is_dir());
        (is_dir && !is_hidden_or_denied(&name)).then_some((name, path))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::db::dao::libraries;
    use crate::scan;

    const TONE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.flac");
    const SECOND: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/second.mp3");

    struct Library {
        db: TempDb,
        root: PathBuf,
    }

    impl Library {
        fn new() -> Self {
            let db = TempDb::new().unwrap();
            let root = fs::canonicalize(db.dir()).unwrap().join("music");
            fs::create_dir(&root).unwrap();
            Self { db, root }
        }

        fn library(&self, name: &str) -> i64 {
            libraries::find_or_create(&self.db.db().lock(), name).unwrap()
        }

        fn set(&self, folder: &str, library: i64, on: bool) {
            // Joining "" would add a slash.
            let path = match folder {
                "" => self.root.clone(),
                folder => self.root.join(folder),
            };
            set(&self.db.db().lock(), &path, library, on).unwrap();
        }

        /// Copies a file in and scans.
        fn add(&self, from: &str, to: &str) {
            let path = self.root.join(to);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::copy(from, path).unwrap();
            self.scan();
        }

        fn scan(&self) -> scan::ScanStats {
            scan::scan(std::slice::from_ref(&self.root), self.db.db(), None).unwrap()
        }

        fn track(&self, path: &str) -> i64 {
            let path = self.root.join(path).to_string_lossy().into_owned();
            let conn = self.db.db().lock();
            tracks::find_by_path(&conn, &path).unwrap().unwrap().id
        }

        fn of(&self, path: &str) -> Vec<i64> {
            let id = self.track(path);
            tracks::libraries_for(&self.db.db().lock(), id).unwrap()
        }
    }

    #[test]
    fn new_tracks_get_the_libraries_of_all_folders_above() {
        let lib = Library::new();
        let (music, asmr) = (lib.library("Music"), lib.library("ASMR"));
        let vtuber = lib.library("Vtuber");
        lib.set("", music, true);
        lib.set("Vtubers", vtuber, true);
        lib.set("Vtubers/Artist/Album", asmr, true);
        // Neither a longer name nor a neighbour counts.
        lib.add(SECOND, "Vtubers 2/a.mp3");
        lib.add(TONE, "Vtubers/Artist/Album/b.flac");
        assert_eq!(lib.of("Vtubers 2/a.mp3"), [music]);
        let mut all = [music, asmr, vtuber];
        all.sort();
        assert_eq!(lib.of("Vtubers/Artist/Album/b.flac"), all);
    }

    #[test]
    fn known_tracks_keep_their_libraries() {
        let lib = Library::new();
        let vtuber = lib.library("Vtuber");
        lib.add(TONE, "A/1.flac");
        assert!(lib.of("A/1.flac").is_empty(), "no folder, no library");
        lib.set("A", vtuber, true);
        lib.scan();
        assert!(lib.of("A/1.flac").is_empty());
        // Changed on disk, then moved.
        let file = fs::File::options()
            .write(true)
            .open(lib.root.join("A/1.flac"));
        file.unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(lib.scan().updated, 1);
        assert!(lib.of("A/1.flac").is_empty());
        fs::create_dir(lib.root.join("A/B")).unwrap();
        fs::rename(lib.root.join("A/1.flac"), lib.root.join("A/B/1.flac")).unwrap();
        assert_eq!(lib.scan().moved, 1);
        assert!(lib.of("A/B/1.flac").is_empty());
        // And taking a folder out leaves its tracks alone.
        lib.add(SECOND, "A/2.mp3");
        lib.set("A", vtuber, false);
        lib.scan();
        assert_eq!(lib.of("A/2.mp3"), [vtuber]);
    }

    #[test]
    fn libraries_do_not_spread_to_other_folders_through_the_album() {
        let lib = Library::new();
        let (asmr, vtuber) = (lib.library("ASMR"), lib.library("Vtuber"));
        lib.set("Disc 1", vtuber, true);
        lib.add(TONE, "Disc 1/1.flac");
        lib.add(TONE, "Disc 2/1.flac");
        assert_eq!(lib.of("Disc 1/1.flac"), [vtuber]);
        assert!(lib.of("Disc 2/1.flac").is_empty());
        // Those given by hand to the whole album do.
        for (path, set) in [
            ("Disc 1/1.flac", vec![asmr, vtuber]),
            ("Disc 2/1.flac", vec![asmr]),
        ] {
            let id = lib.track(path);
            tracks::set_libraries(&lib.db.db().lock(), id, &set).unwrap();
        }
        lib.add(TONE, "Disc 3/1.flac");
        assert_eq!(lib.of("Disc 3/1.flac"), [asmr]);
    }

    #[test]
    fn a_deleted_library_leaves_the_folders() {
        let lib = Library::new();
        let vtuber = lib.library("Vtuber");
        lib.set("A", vtuber, true);
        lib.set("A", vtuber, true);
        let conn = lib.db.db().lock();
        let folders = FolderLibraries::load(&conn).unwrap();
        let below = lib.root.join("A/B/C");
        assert_eq!(folders.source(&below, vtuber), Some(&*lib.root.join("A")));
        assert_eq!(folders.source(&lib.root.join("A"), vtuber), None);
        libraries::delete(&conn, vtuber).unwrap();
        assert_eq!(FolderLibraries::load(&conn).unwrap(), Default::default());
    }

    #[test]
    fn lists_folders_and_marked_ones_that_are_gone() {
        let lib = Library::new();
        for dir in ["b/inner", "A", ".hidden", "$RECYCLE.BIN"] {
            fs::create_dir_all(lib.root.join(dir)).unwrap();
        }
        fs::write(lib.root.join("file.txt"), "").unwrap();
        lib.set("Gone/Album", lib.library("Vtuber"), true);
        lib.set("b", lib.library("Vtuber"), true);
        let folders = FolderLibraries::load(&lib.db.db().lock()).unwrap();
        let list: Vec<_> = children(&lib.root, &folders)
            .into_iter()
            .map(|f| (f.name, f.has_children, f.missing))
            .collect();
        assert_eq!(
            list,
            [
                ("A".to_string(), false, false),
                ("b".to_string(), true, false),
                ("Gone".to_string(), true, true),
            ]
        );
        let gone = children(&lib.root.join("Gone"), &folders);
        assert_eq!((gone.len(), gone[0].has_children), (1, false));
    }
}
