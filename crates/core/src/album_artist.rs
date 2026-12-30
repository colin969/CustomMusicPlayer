//! Finds albums that fall apart because their files disagree on the album
//! artist, or lack one, and suggests a common one.

use std::path::{Path, PathBuf};

use crate::db::Db;
use crate::edit::TrackEdit;
use crate::metadata::{self, TagEdits};

const VARIOUS: &str = "Various Artists";

/// Files in one folder with the same album title that are shown as several
/// albums.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub dir: PathBuf,
    pub album: String,
    /// The album artist to use for all of them.
    pub artist: String,
    pub files: Vec<File>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub track_id: i64,
    pub path: PathBuf,
    /// Album artist as stored in the file, often empty.
    pub album_artist: String,
    artists: Vec<String>,
}

impl Suggestion {
    /// The changes that give every file this album artist.
    pub fn edits(&self, artist: &str) -> Vec<TrackEdit> {
        self.files
            .iter()
            .filter(|file| file.album_artist != artist)
            .map(|file| TrackEdit {
                track_id: file.track_id,
                path: file.path.clone(),
                tags: TagEdits {
                    album_artists: Some(artist.into()),
                    ..Default::default()
                },
            })
            .collect()
    }
}

/// With `added_since` (milliseconds) only albums with a track added since then.
/// Reads the files, so call it in the background.
pub fn find(db: &Db, added_since: Option<i64>) -> anyhow::Result<Vec<Suggestion>> {
    let rows: Vec<(String, String, i64, String)> = {
        let conn = db.lock();
        let mut stmt = conn.prepare(
            "WITH split AS ( \
                 SELECT t.dir, a.title COLLATE NOCASE AS title \
                 FROM tracks t JOIN albums a ON a.id = t.album_id \
                 WHERE t.missing = 0 AND a.title <> 'Unknown Album' \
                 GROUP BY 1, 2 \
                 HAVING COUNT(DISTINCT a.id) > 1 AND MAX(t.added_at) >= ?1) \
             SELECT t.dir, a.title, t.id, t.path \
             FROM tracks t JOIN albums a ON a.id = t.album_id \
             JOIN split s ON s.dir = t.dir AND s.title = a.title COLLATE NOCASE \
             WHERE t.missing = 0 \
             ORDER BY t.dir, a.title COLLATE NOCASE, t.disc_number, t.track_number, t.path",
        )?;
        let since = added_since.unwrap_or(i64::MIN);
        let rows = stmt.query_map([since], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let mut found: Vec<Suggestion> = Vec::new();
    for (dir, album, track_id, path) in rows {
        // Unreadable now: the next scan reports it.
        let Ok(meta) = metadata::read(Path::new(&path)) else {
            continue;
        };
        let file = File {
            track_id,
            path: path.into(),
            album_artist: meta.raw.album_artists,
            artists: meta.artists,
        };
        match found.last_mut() {
            Some(last)
                if last.dir == Path::new(&dir) && last.album.eq_ignore_ascii_case(&album) =>
            {
                last.files.push(file)
            }
            _ => found.push(Suggestion {
                dir: dir.into(),
                album,
                artist: String::new(),
                files: vec![file],
            }),
        }
    }
    for suggestion in &mut found {
        suggestion.artist = common_artist(&suggestion.files);
    }
    found.retain(|suggestion| !suggestion.edits(&suggestion.artist).is_empty());
    Ok(found)
}

/// The one album artist some files have, else the artist all share, else
/// "Various Artists".
fn common_artist(files: &[File]) -> String {
    let mut given = files
        .iter()
        .map(|file| file.album_artist.trim())
        .filter(|artist| !artist.is_empty());
    if let Some(first) = given.next()
        && given.all(|artist| artist == first)
    {
        return first.into();
    }
    let main = |file: &File| {
        let artist = match file.album_artist.trim() {
            "" => file.artists.first().cloned().unwrap_or_default(),
            artist => artist.into(),
        };
        without_guests(&artist).to_string()
    };
    let first = files.first().map(main).unwrap_or_default();
    let shared = files
        .iter()
        .all(|file| main(file).to_lowercase() == first.to_lowercase());
    if shared && !first.is_empty() {
        first
    } else {
        VARIOUS.into()
    }
}

/// "Aki feat. Bo" -> "Aki"
fn without_guests(artist: &str) -> &str {
    let lower = artist.to_ascii_lowercase();
    [
        " feat.",
        " feat ",
        " ft.",
        " ft ",
        " featuring ",
        " (feat",
        " (ft",
    ]
    .iter()
    .filter_map(|mark| lower.find(mark))
    .min()
    .map_or(artist, |end| &artist[..end])
    .trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::edit::{self, LibraryEdits};
    use crate::query::{self, FilterState};
    use crate::scan;

    /// Files of album "Mix" with these (artist, album artist) tags.
    fn library(tags: &[(&str, &str)]) -> TempDb {
        let db = TempDb::new().unwrap();
        let dir = db.dir().join("music");
        std::fs::create_dir(&dir).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac");
        for (n, (artist, album_artist)) in tags.iter().enumerate() {
            let path = dir.join(format!("{n}.flac"));
            std::fs::copy(&fixture, &path).unwrap();
            let edits = TagEdits {
                title: Some(format!("Song {n}")),
                album: Some("Mix".into()),
                artists: Some(artist.to_string()),
                album_artists: Some(album_artist.to_string()),
                ..Default::default()
            };
            metadata::write(&path, &edits).unwrap();
        }
        scan::scan(&[dir], db.db(), None).unwrap();
        db
    }

    fn suggested(tags: &[(&str, &str)]) -> Vec<String> {
        let found = find(library(tags).db(), None).unwrap();
        found.into_iter().map(|found| found.artist).collect()
    }

    #[test]
    fn suggests_a_fitting_artist_for_split_albums_only() {
        assert_eq!(suggested(&[("Aki", ""), ("Bo", ""), ("Cy", "")]), [VARIOUS]);
        assert_eq!(suggested(&[("Aki", ""), ("Aki feat. Bo", "")]), ["Aki"]);
        assert_eq!(
            suggested(&[("Aki", "Team"), ("Bo", ""), ("Cy", "")]),
            ["Team"]
        );
        assert_eq!(suggested(&[("Aki", "One"), ("Bo", "Two")]), [VARIOUS]);
        assert!(suggested(&[("Aki", ""), ("Aki", "")]).is_empty());
        assert!(suggested(&[("Aki", "Team"), ("Bo", "Team")]).is_empty());
    }

    #[test]
    fn applying_it_joins_the_album() {
        let db = library(&[("Aki", ""), ("Bo", ""), ("Cy", VARIOUS)]);
        let found = find(db.db(), None).unwrap();
        assert_eq!(found[0].files.len(), 3);
        let edits = found[0].edits(VARIOUS);
        assert_eq!(edits.len(), 2, "one file has it already");
        edit::apply(db.db(), &edits, &LibraryEdits::default()).unwrap();
        let albums = query::albums(db.db(), &FilterState::default()).unwrap();
        assert_eq!(albums.len(), 1);
        assert!(find(db.db(), None).unwrap().is_empty());
    }

    #[test]
    fn only_new_tracks_when_asked() {
        let db = library(&[("Aki", ""), ("Bo", "")]);
        assert_eq!(find(db.db(), Some(0)).unwrap().len(), 1);
        assert!(find(db.db(), Some(i64::MAX)).unwrap().is_empty());
    }
}
