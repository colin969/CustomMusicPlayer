//! Query engine: filters, facets, and track rows.

use std::cmp::Reverse;
use std::collections::HashMap;

use anyhow::Result;
use rusqlite::Row;
use rusqlite::types::Value;

use crate::db::Db;

/// Active sidebar/search filters. Empty fields impose no restriction.
///
/// `artist_id` matches the album artist (the sidebar "Artist" facet).
/// `album_id` matches a single album. A track matches `library_ids`
/// when it is in at least one of them, or in every one with `all_libraries`.
/// Tracks in any of `excluded_library_ids` never match.
/// `search` is an FTS query string (empty = no search).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FilterState {
    pub artist_id: Option<i64>,
    pub album_id: Option<i64>,
    pub library_ids: Vec<i64>,
    #[serde(default)]
    pub all_libraries: bool,
    /// Tracks in any of these are left out, whatever else matches.
    #[serde(default)]
    pub excluded_library_ids: Vec<i64>,
    pub search: String,
}

/// One row returned by [`tracks`]: the track columns plus joined album/artist
/// display strings and the effective gain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackRow {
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
    pub album_gain_db: Option<f64>,
    pub mtime_ms: Option<i64>,
    pub size_bytes: Option<i64>,
    pub missing: bool,
    pub added_at: i64,
    pub updated_at: i64,
    pub album_title: String,
    pub album_artists: String,
    /// The same with English names in front, if one of them has any.
    pub album_artists_english: Option<String>,
    pub artists: String,
    pub gain_db: f64,
}

/// An album-artist facet entry with the number of matching tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistFacet {
    pub id: i64,
    /// As shown: with the English name in front, if there is one.
    pub name: String,
    pub count: i64,
}

/// An album facet entry with the number of matching tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumFacet {
    pub id: i64,
    pub title: String,
    pub count: i64,
}

/// Turns a user search string into a safe FTS5 query: every whitespace-separated
/// token becomes a quoted phrase, joined by spaces (implicit AND). Embedded
/// quotes are doubled. Returns `None` when the input has no tokens.
fn sanitized_search(search: &str) -> Option<String> {
    let tokens: Vec<String> = search
        .split_whitespace()
        .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

/// Builds the optional filter clauses (all prefixed with ` AND `) and pushes
/// their bind values onto `params` in the same order. The SQL expects the
/// `albums` table aliased `a` and the `tracks` table aliased `t`.
fn filter_clauses(
    filter: &FilterState,
    include_artist: bool,
    include_album: bool,
    include_libs: bool,
    include_search: bool,
    params: &mut Vec<Value>,
) -> String {
    let mut sql = String::new();

    if include_artist {
        if let Some(artist_id) = filter.artist_id {
            sql.push_str(" AND a.id IN (SELECT album_id FROM album_artists WHERE artist_id = ?)");
            params.push(Value::Integer(artist_id));
        }
    }

    if include_album {
        if let Some(album_id) = filter.album_id {
            sql.push_str(" AND a.id = ?");
            params.push(Value::Integer(album_id));
        }
    }

    if include_libs && filter.all_libraries {
        for library_id in &filter.library_ids {
            sql.push_str(
                " AND t.id IN (SELECT track_id FROM track_libraries WHERE library_id = ?)",
            );
            params.push(Value::Integer(*library_id));
        }
    } else if include_libs && !filter.library_ids.is_empty() {
        let placeholders = vec!["?"; filter.library_ids.len()].join(", ");
        sql.push_str(&format!(
            " AND t.id IN (SELECT track_id FROM track_libraries \
             WHERE library_id IN ({placeholders}))"
        ));
        for library_id in &filter.library_ids {
            params.push(Value::Integer(*library_id));
        }
    }
    if include_libs && !filter.excluded_library_ids.is_empty() {
        let placeholders = vec!["?"; filter.excluded_library_ids.len()].join(", ");
        sql.push_str(&format!(
            " AND t.id NOT IN (SELECT track_id FROM track_libraries \
             WHERE library_id IN ({placeholders}))"
        ));
        for library_id in &filter.excluded_library_ids {
            params.push(Value::Integer(*library_id));
        }
    }

    if include_search {
        if let Some(search) = sanitized_search(&filter.search) {
            sql.push_str(
                " AND t.id IN (SELECT rowid FROM track_search WHERE track_search MATCH ?)",
            );
            params.push(Value::Text(search));
        }
    }

    sql
}

/// Returns the matching non-missing tracks ordered by album title, album,
/// disc number, track number, then track title (titles case-insensitive). The
/// album id keeps same-titled albums apart.
pub fn tracks(db: &Db, filter: &FilterState) -> Result<Vec<TrackRow>> {
    let mut params: Vec<Value> = Vec::new();
    let clauses = filter_clauses(filter, true, true, true, true, &mut params);
    select_tracks(db, &clauses, params)
}

/// What the albums in the track table are sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Album,
    /// Album artist, by the English name if there is one.
    Artist,
    Year,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Sort {
    pub by: SortKey,
    pub descending: bool,
}

/// Sorts the result of [`tracks`] by whole albums; the tracks within them keep
/// their order. Equal albums stay sorted by title, and those without an artist
/// or year come last either way.
pub fn sort_albums(tracks: Vec<TrackRow>, sort: Sort) -> Vec<TrackRow> {
    if sort == Sort::default() {
        return tracks;
    }
    let mut albums: Vec<Vec<TrackRow>> = Vec::new();
    for track in tracks {
        match albums.last_mut() {
            Some(album) if album[0].album_id == track.album_id => album.push(track),
            _ => albums.push(vec![track]),
        }
    }
    match sort.by {
        SortKey::Album => albums.reverse(),
        SortKey::Artist => sort_by_value(&mut albums, sort.descending, |album| {
            let artist = album[0].album_artists_english.as_ref();
            let artist = artist.unwrap_or(&album[0].album_artists).trim();
            (!artist.is_empty()).then(|| artist.to_lowercase())
        }),
        SortKey::Year => sort_by_value(&mut albums, sort.descending, |album| {
            album.iter().filter_map(|track| track.year).min()
        }),
    }
    albums.into_iter().flatten().collect()
}

fn sort_by_value<V: Ord>(
    albums: &mut [Vec<TrackRow>],
    descending: bool,
    value: impl Fn(&[TrackRow]) -> Option<V>,
) {
    if descending {
        // `None` is the smallest, so reversed it comes last.
        albums.sort_by_cached_key(|album| Reverse(value(album)));
    } else {
        albums.sort_by_cached_key(|album| {
            let value = value(album);
            (value.is_none(), value)
        });
    }
}

/// The members of a manual playlist, in playlist order.
pub(crate) fn playlist_tracks(db: &Db, playlist_id: i64, order: &[i64]) -> Result<Vec<TrackRow>> {
    let clause = " AND t.id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)";
    let mut rows = select_tracks(db, clause, vec![Value::Integer(playlist_id)])?;
    let position: HashMap<i64, usize> = order.iter().copied().zip(0..).collect();
    rows.sort_by_key(|row| position.get(&row.id).copied());
    Ok(rows)
}

/// These tracks, in library order. Unknown and missing ones are left out.
pub fn tracks_by_ids(db: &Db, ids: &[i64]) -> Result<Vec<TrackRow>> {
    let list: Vec<String> = ids.iter().map(i64::to_string).collect();
    let clause = " AND t.id IN (SELECT value FROM json_each(?))";
    let list = Value::Text(format!("[{}]", list.join(",")));
    select_tracks(db, clause, vec![list])
}

/// How an artist is shown: "English (Original)" if there is an English name.
/// Expects the `artists` table aliased `ar`.
const SHOWN_ARTIST: &str = "CASE WHEN ar.english_name IS NULL THEN ar.name \
     ELSE ar.english_name || ' (' || ar.name || ')' END";

/// `clauses` are ANDed to the query; see `filter_clauses` for the aliases.
fn select_tracks(db: &Db, clauses: &str, params: Vec<Value>) -> Result<Vec<TrackRow>> {
    let sql = format!(
        "WITH names AS MATERIALIZED ( \
             SELECT aa.album_id, group_concat(ar.name, '; ' ORDER BY aa.position) AS names, \
             CASE WHEN COUNT(ar.english_name) > 0 THEN \
             group_concat({SHOWN_ARTIST}, '; ' ORDER BY aa.position) END AS english \
             FROM album_artists aa JOIN artists ar ON ar.id = aa.artist_id \
             GROUP BY aa.album_id) \
         SELECT t.id, t.path, t.dir, t.filename, t.album_id, t.title, t.track_number, \
         t.total_tracks, t.disc_number, t.total_discs, t.year, t.genre, t.composer, \
         t.performer, t.comment, t.bitrate, t.sample_rate, t.channels, t.duration_ms, \
         t.codec, t.song_gain_db, t.mtime_ms, t.size_bytes, t.missing, t.added_at, \
         t.updated_at, \
         a.title AS album_title, \
         CAST(COALESCE(t.song_gain_db, a.album_gain_db, 0.0) AS REAL) AS gain_db, \
         COALESCE(names.names, '') AS album_artists, \
         COALESCE((SELECT group_concat(ar.name, '; ') FROM ( \
             SELECT ar.name FROM track_artists ta \
             JOIN artists ar ON ar.id = ta.artist_id \
             WHERE ta.track_id = t.id AND ta.role = 'artist' ORDER BY ta.position \
         ) ar), '') AS artists, a.album_gain_db, names.english \
         FROM tracks t \
         JOIN albums a ON a.id = t.album_id \
         LEFT JOIN names ON names.album_id = a.id \
         WHERE t.missing = 0{clauses} \
         ORDER BY a.title COLLATE NOCASE, a.id, t.disc_number, t.track_number, \
                  t.title COLLATE NOCASE"
    );

    let conn = db.lock();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), track_row_from_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Album-artist facet with track counts, scoped by the album, library and
/// search filters (not by `artist_id` itself).
pub fn artists(db: &Db, filter: &FilterState) -> Result<Vec<ArtistFacet>> {
    let mut params: Vec<Value> = Vec::new();
    let clauses = filter_clauses(filter, false, true, true, true, &mut params);

    let sql = format!(
        "SELECT ar.id, {SHOWN_ARTIST}, COUNT(DISTINCT t.id) \
         FROM artists ar \
         JOIN album_artists aa ON aa.artist_id = ar.id \
         JOIN albums a ON a.id = aa.album_id \
         JOIN tracks t ON t.album_id = a.id \
         WHERE t.missing = 0{clauses} \
         GROUP BY ar.id \
         ORDER BY COALESCE(ar.english_name, ar.name) COLLATE NOCASE, ar.id"
    );

    let conn = db.lock();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        Ok(ArtistFacet {
            id: row.get(0)?,
            name: row.get(1)?,
            count: row.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Album facet with track counts, scoped by the artist, library and search
/// filters (not by `album_id` itself).
pub fn albums(db: &Db, filter: &FilterState) -> Result<Vec<AlbumFacet>> {
    let mut params: Vec<Value> = Vec::new();
    let clauses = filter_clauses(filter, true, false, true, true, &mut params);

    let sql = format!(
        "SELECT a.id, a.title, COUNT(DISTINCT t.id) \
         FROM albums a \
         JOIN tracks t ON t.album_id = a.id \
         WHERE t.missing = 0{clauses} \
         GROUP BY a.id \
         ORDER BY a.title COLLATE NOCASE"
    );

    let conn = db.lock();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        Ok(AlbumFacet {
            id: row.get(0)?,
            title: row.get(1)?,
            count: row.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn track_row_from_row(row: &Row<'_>) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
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
        album_title: row.get(26)?,
        gain_db: row.get(27)?,
        album_gain_db: row.get(30)?,
        album_artists: row.get(28)?,
        album_artists_english: row.get(31)?,
        artists: row.get(29)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::db::dao::albums::{self, AlbumUpsert};
    use crate::db::dao::libraries;
    use crate::db::dao::tracks::{self, TrackUpsert};

    struct Seeded {
        tmp: TempDb,
        lib_music: i64,
        lib_soundtrack: i64,
        artist_one: i64,
        artist_two: i64,
        album_a: i64,
        album_b: i64,
        album_c: i64,
        track_a_one: i64,
        track_a_two: i64,
        track_b_disc_one: i64,
        track_c_distinctive: i64,
    }

    fn album_upsert(key: &str, title: &str, artists: &[&str]) -> AlbumUpsert {
        AlbumUpsert {
            key: key.to_string(),
            title: title.to_string(),
            year: Some(2020),
            genre: Some("Rock".to_string()),
            album_gain_db: None,
            cover_path: None,
            cover_hash: None,
            album_artists: artists.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn track_upsert(
        album_id: i64,
        path: &str,
        title: &str,
        disc_number: i32,
        track_number: i32,
        track_artists: &[&str],
    ) -> TrackUpsert {
        let (dir, filename) = match path.rsplit_once('/') {
            Some((dir, filename)) => (dir.to_string(), filename.to_string()),
            None => (String::new(), path.to_string()),
        };
        TrackUpsert {
            path: path.to_string(),
            dir,
            filename,
            album_id: Some(album_id),
            title: title.to_string(),
            track_number: Some(track_number),
            total_tracks: Some(10),
            disc_number: Some(disc_number),
            total_discs: Some(2),
            year: Some(2020),
            genre: Some("Rock".to_string()),
            composer: None,
            performer: None,
            comment: None,
            bitrate: Some(320_000),
            sample_rate: Some(44_100),
            channels: Some(2),
            duration_ms: Some(180_000),
            codec: Some("flac".to_string()),
            song_gain_db: None,
            mtime_ms: Some(1_000),
            size_bytes: Some(1_000),
            missing: false,
            added_at: 100,
            updated_at: 100,
            track_artists: track_artists
                .iter()
                .map(|name| ("artist".to_string(), name.to_string()))
                .collect(),
        }
    }

    fn insert_track(
        conn: &rusqlite::Connection,
        album_id: i64,
        path: &str,
        title: &str,
        disc_number: i32,
        track_number: i32,
        track_artists: &[&str],
    ) -> anyhow::Result<i64> {
        tracks::insert(
            conn,
            &track_upsert(
                album_id,
                path,
                title,
                disc_number,
                track_number,
                track_artists,
            ),
        )
    }

    fn seed() -> anyhow::Result<Seeded> {
        let tmp = TempDb::new()?;
        let conn = tmp.db().lock();

        let lib_music = libraries::find_or_create(&conn, "Music")?;
        let lib_soundtrack = libraries::find_or_create(&conn, "Soundtrack")?;

        let album_a =
            albums::find_or_create(&conn, &album_upsert("album-a", "Album A", &["Artist One"]))?;
        let album_b =
            albums::find_or_create(&conn, &album_upsert("album-b", "Album B", &["Artist Two"]))?;
        let album_c = albums::find_or_create(
            &conn,
            &album_upsert("album-c", "Album C", &["Artist Three", "Artist Four"]),
        )?;

        let artist_one = crate::db::dao::artists::find_or_create(&conn, "Artist One")?;
        let artist_two = crate::db::dao::artists::find_or_create(&conn, "Artist Two")?;

        // Insert in scrambled order; ordering is asserted by the queries.
        let track_a_two = insert_track(
            &conn,
            album_a,
            "/music/album-a/two.flac",
            "A Two",
            1,
            2,
            &[],
        )?;
        let track_a_one = insert_track(
            &conn,
            album_a,
            "/music/album-a/one.flac",
            "A One",
            1,
            1,
            &["Track Singer", "Second Singer"],
        )?;

        insert_track(
            &conn,
            album_b,
            "/music/album-b/disc2.flac",
            "B Disc Two",
            2,
            1,
            &[],
        )?;
        let track_b_disc_one = insert_track(
            &conn,
            album_b,
            "/music/album-b/disc1.flac",
            "B Disc One",
            1,
            1,
            &[],
        )?;

        insert_track(
            &conn,
            album_c,
            "/music/album-c/other.flac",
            "C Other",
            1,
            1,
            &[],
        )?;
        let track_c_distinctive = insert_track(
            &conn,
            album_c,
            "/music/album-c/distinctive.flac",
            "C Distinctive",
            1,
            1,
            &[],
        )?;

        for (album, library) in [
            (album_a, lib_music),
            (album_b, lib_soundtrack),
            (album_c, lib_music),
            (album_c, lib_soundtrack),
        ] {
            conn.execute(
                "INSERT INTO track_libraries (track_id, library_id)
                 SELECT id, ?2 FROM tracks WHERE album_id = ?1",
                [album, library],
            )?;
        }
        drop(conn);

        Ok(Seeded {
            tmp,
            lib_music,
            lib_soundtrack,
            artist_one,
            artist_two,
            album_a,
            album_b,
            album_c,
            track_a_one,
            track_a_two,
            track_b_disc_one,
            track_c_distinctive,
        })
    }

    fn titles(rows: &[TrackRow]) -> Vec<&str> {
        rows.iter().map(|row| row.title.as_str()).collect()
    }

    fn album_titles(rows: &[TrackRow]) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for row in rows {
            if !out.contains(&row.album_title.as_str()) {
                out.push(row.album_title.as_str());
            }
        }
        out
    }

    #[test]
    fn tracks_are_ordered_by_album_disc_track_and_title() -> anyhow::Result<()> {
        let seeded = seed()?;
        let rows = tracks(seeded.tmp.db(), &FilterState::default())?;

        assert_eq!(
            titles(&rows),
            [
                "A One",
                "A Two",
                "B Disc One",
                "B Disc Two",
                "C Distinctive",
                "C Other",
            ]
        );
        assert_eq!(album_titles(&rows), ["Album A", "Album B", "Album C"]);

        let a_one = &rows[0];
        assert_eq!(a_one.id, seeded.track_a_one);
        assert_eq!(a_one.path, "/music/album-a/one.flac");
        assert_eq!(a_one.dir, "/music/album-a");
        assert_eq!(a_one.filename, "one.flac");
        assert_eq!(a_one.album_id, Some(seeded.album_a));
        assert_eq!(a_one.track_number, Some(1));
        assert_eq!(a_one.disc_number, Some(1));
        assert!(!a_one.missing);
        assert_eq!(a_one.album_title, "Album A");
        assert_eq!(a_one.album_artists, "Artist One");
        assert_eq!(a_one.artists, "Track Singer; Second Singer");
        assert_eq!(a_one.gain_db, 0.0);

        let a_two = &rows[1];
        assert_eq!(a_two.id, seeded.track_a_two);
        assert_eq!(a_two.artists, "");
        assert_eq!(a_two.album_artists, "Artist One");

        let c_row = rows
            .iter()
            .find(|row| row.title == "C Distinctive")
            .expect("album C row");
        assert_eq!(c_row.album_artists, "Artist Three; Artist Four");
        Ok(())
    }

    #[test]
    fn artist_filter_returns_only_that_album_artists_tracks() -> anyhow::Result<()> {
        let seeded = seed()?;
        let filter = FilterState {
            artist_id: Some(seeded.artist_one),
            ..Default::default()
        };
        let rows = tracks(seeded.tmp.db(), &filter)?;
        assert_eq!(titles(&rows), ["A One", "A Two"]);

        let filter = FilterState {
            artist_id: Some(seeded.artist_two),
            ..Default::default()
        };
        let rows = tracks(seeded.tmp.db(), &filter)?;
        assert_eq!(titles(&rows), ["B Disc One", "B Disc Two"]);
        Ok(())
    }

    #[test]
    fn library_filter_can_split_an_album() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();
        tracks::set_libraries(&db.lock(), seeded.track_a_two, &[])?;
        let filter = FilterState {
            library_ids: vec![seeded.lib_music],
            ..Default::default()
        };
        assert_eq!(
            titles(&super::tracks(db, &filter)?),
            ["A One", "C Distinctive", "C Other"]
        );
        assert_eq!(tracks(db, &filter)?.len(), 3);
        let album = &albums(db, &filter)?[0];
        assert_eq!((album.id, album.count), (seeded.album_a, 1));
        let artist = &artists(db, &filter)?;
        let artist = artist.iter().find(|a| a.id == seeded.artist_one);
        assert_eq!(artist.map(|a| a.count), Some(1));
        Ok(())
    }

    #[test]
    fn excluded_libraries_are_left_out() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();
        // Album A is in Music, B in Soundtrack and C in both.
        let filter = |wanted: &[i64], all_libraries| FilterState {
            library_ids: wanted.to_vec(),
            all_libraries,
            excluded_library_ids: vec![seeded.lib_soundtrack],
            ..Default::default()
        };
        let music = [seeded.lib_music];
        for filter in [filter(&music, false), filter(&music, true)] {
            assert_eq!(titles(&tracks(db, &filter)?), ["A One", "A Two"]);
            assert_eq!(tracks(db, &filter)?.len(), 2);
            assert_eq!(albums(db, &filter)?.len(), 1);
        }

        // On its own it leaves everything else, even what is in no library.
        let id = tracks(db, &filter(&[], false))?[0].id;
        db.lock()
            .execute("DELETE FROM track_libraries WHERE track_id = ?1", [id])?;
        assert_eq!(
            titles(&tracks(db, &filter(&[], false))?),
            ["A One", "A Two"]
        );
        Ok(())
    }

    #[test]
    fn library_filter_matches_any_or_all_and_empty_means_everything() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        let music_only = FilterState {
            library_ids: vec![seeded.lib_music],
            ..Default::default()
        };
        let rows = tracks(db, &music_only)?;
        assert_eq!(album_titles(&rows), ["Album A", "Album C"]);
        assert_eq!(
            titles(&rows),
            ["A One", "A Two", "C Distinctive", "C Other"]
        );

        let soundtrack_only = FilterState {
            library_ids: vec![seeded.lib_soundtrack],
            ..Default::default()
        };
        let rows = tracks(db, &soundtrack_only)?;
        assert_eq!(album_titles(&rows), ["Album B", "Album C"]);
        assert_eq!(
            titles(&rows),
            ["B Disc One", "B Disc Two", "C Distinctive", "C Other"]
        );

        let both = FilterState {
            library_ids: vec![seeded.lib_music, seeded.lib_soundtrack],
            ..Default::default()
        };
        let rows = tracks(db, &both)?;
        assert_eq!(album_titles(&rows), ["Album A", "Album B", "Album C"]);
        assert_eq!(rows.len(), 6);

        let all = tracks(db, &FilterState::default())?;
        assert_eq!(titles(&rows), titles(&all));

        // Only what is in both.
        let mut every = FilterState {
            all_libraries: true,
            ..both
        };
        assert_eq!(titles(&tracks(db, &every)?), ["C Distinctive", "C Other"]);
        assert_eq!(tracks(db, &every)?.len(), 2);
        assert_eq!(albums(db, &every)?.len(), 1);
        every.library_ids.clear();
        assert_eq!(tracks(db, &every)?.len(), all.len());

        // Filters saved before there was a choice match any and exclude none.
        let old = r#"{"artist_id":null,"album_id":null,"library_ids":[1],"search":""}"#;
        let old = serde_json::from_str::<FilterState>(old)?;
        assert!(!old.all_libraries && old.excluded_library_ids.is_empty());
        Ok(())
    }

    #[test]
    fn artist_facets_count_tracks_and_shrink_with_filters() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        let facet = artists(db, &FilterState::default())?;
        let names: Vec<&str> = facet.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["Artist Four", "Artist One", "Artist Three", "Artist Two"]
        );
        assert!(facet.iter().all(|f| f.count == 2));

        // Scoped by album_id: only Album B's album artist remains.
        let filter = FilterState {
            album_id: Some(seeded.album_b),
            ..Default::default()
        };
        let facet = artists(db, &filter)?;
        assert_eq!(
            facet,
            vec![ArtistFacet {
                id: seeded.artist_two,
                name: "Artist Two".to_string(),
                count: 2,
            }]
        );

        // NOT scoped by artist_id itself.
        let filter = FilterState {
            artist_id: Some(seeded.artist_one),
            ..Default::default()
        };
        let facet = artists(db, &filter)?;
        assert_eq!(facet.len(), 4);

        // Scoped by library_ids.
        let filter = FilterState {
            library_ids: vec![seeded.lib_soundtrack],
            ..Default::default()
        };
        let facet = artists(db, &filter)?;
        let names: Vec<&str> = facet.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Artist Four", "Artist Three", "Artist Two"]);

        // Scoped by search.
        let filter = FilterState {
            search: "distinctive".to_string(),
            ..Default::default()
        };
        let facet = artists(db, &filter)?;
        let names: Vec<&str> = facet.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Artist Four", "Artist Three"]);
        assert!(facet.iter().all(|f| f.count == 1));
        Ok(())
    }

    #[test]
    fn album_facets_count_tracks_and_shrink_with_filters() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        let facet = albums(db, &FilterState::default())?;
        assert_eq!(
            facet,
            vec![
                AlbumFacet {
                    id: seeded.album_a,
                    title: "Album A".to_string(),
                    count: 2,
                },
                AlbumFacet {
                    id: seeded.album_b,
                    title: "Album B".to_string(),
                    count: 2,
                },
                AlbumFacet {
                    id: seeded.album_c,
                    title: "Album C".to_string(),
                    count: 2,
                },
            ]
        );

        // Scoped by artist_id.
        let filter = FilterState {
            artist_id: Some(seeded.artist_one),
            ..Default::default()
        };
        let facet = albums(db, &filter)?;
        assert_eq!(
            facet,
            vec![AlbumFacet {
                id: seeded.album_a,
                title: "Album A".to_string(),
                count: 2,
            }]
        );

        // Scoped by library_ids.
        let filter = FilterState {
            library_ids: vec![seeded.lib_soundtrack],
            ..Default::default()
        };
        let facet = albums(db, &filter)?;
        let titles: Vec<&str> = facet.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["Album B", "Album C"]);

        // NOT scoped by album_id itself.
        let filter = FilterState {
            album_id: Some(seeded.album_b),
            ..Default::default()
        };
        let facet = albums(db, &filter)?;
        assert_eq!(facet.len(), 3);

        // Scoped by search.
        let filter = FilterState {
            search: "distinctive".to_string(),
            ..Default::default()
        };
        let facet = albums(db, &filter)?;
        assert_eq!(
            facet,
            vec![AlbumFacet {
                id: seeded.album_c,
                title: "Album C".to_string(),
                count: 1,
            }]
        );
        Ok(())
    }

    #[test]
    fn search_filters_tracks_and_ignores_malformed_syntax() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        let filter = FilterState {
            search: "distinctive".to_string(),
            ..Default::default()
        };
        let rows = tracks(db, &filter)?;
        assert_eq!(titles(&rows), ["C Distinctive"]);
        assert_eq!(rows[0].id, seeded.track_c_distinctive);

        // Multiple tokens are ANDed.
        let filter = FilterState {
            search: "album distinctive".to_string(),
            ..Default::default()
        };
        let rows = tracks(db, &filter)?;
        assert_eq!(titles(&rows), ["C Distinctive"]);

        // No matches yields no rows.
        let filter = FilterState {
            search: "zzz-no-such-token".to_string(),
            ..Default::default()
        };
        assert!(tracks(db, &filter)?.is_empty());

        // FTS5-significant syntax is sanitized instead of erroring.
        for garbage in ["\"unterminated", "(((", "* AND", "title:"] {
            let filter = FilterState {
                search: garbage.to_string(),
                ..Default::default()
            };
            assert!(tracks(db, &filter)?.is_empty(), "search {garbage:?}");
        }

        // Empty and whitespace-only searches impose no constraint.
        let all = tracks(db, &FilterState::default())?;
        let filter = FilterState {
            search: "   ".to_string(),
            ..Default::default()
        };
        assert_eq!(titles(&tracks(db, &filter)?), titles(&all));
        Ok(())
    }

    #[test]
    fn gain_db_prefers_song_then_album_then_zero() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        {
            let conn = db.lock();
            albums::set_gain(&conn, seeded.album_a, Some(-3.0))?;
            tracks::set_gain(&conn, seeded.track_a_one, Some(-7.5))?;
        }

        let rows = tracks(db, &FilterState::default())?;
        let find = |title: &str| rows.iter().find(|row| row.title == title).expect("row");

        let a_one = find("A One");
        assert_eq!(a_one.song_gain_db, Some(-7.5));
        assert!((a_one.gain_db - (-7.5)).abs() < 1e-9);

        let a_two = find("A Two");
        assert_eq!(a_two.song_gain_db, None);
        assert_eq!(a_two.album_gain_db, Some(-3.0));
        assert!((a_two.gain_db - (-3.0)).abs() < 1e-9);

        let b_one = find("B Disc One");
        assert_eq!(b_one.song_gain_db, None);
        assert_eq!(b_one.gain_db, 0.0);
        Ok(())
    }

    #[test]
    fn missing_tracks_are_excluded_from_rows_and_facets() -> anyhow::Result<()> {
        let seeded = seed()?;
        let db = seeded.tmp.db();

        {
            let conn = db.lock();
            tracks::mark_missing(&conn, seeded.track_b_disc_one, true)?;
        }

        let rows = tracks(db, &FilterState::default())?;
        assert_eq!(
            titles(&rows),
            ["A One", "A Two", "B Disc Two", "C Distinctive", "C Other",]
        );

        let album_facet = albums(db, &FilterState::default())?;
        let album_b = album_facet
            .iter()
            .find(|f| f.id == seeded.album_b)
            .expect("album B facet");
        assert_eq!(album_b.count, 1);

        let artist_facet = artists(db, &FilterState::default())?;
        let artist_two = artist_facet
            .iter()
            .find(|f| f.id == seeded.artist_two)
            .expect("artist two facet");
        assert_eq!(artist_two.count, 1);
        Ok(())
    }

    #[test]
    fn english_names_are_shown_and_sorted_by() -> anyhow::Result<()> {
        use crate::db::dao::artists as dao;
        let tmp = TempDb::new()?;
        let suisei = {
            let conn = tmp.db().lock();
            for (n, artist) in ["星街すいせい", "Zed", "Aki"].iter().enumerate() {
                let album = albums::find_or_create(&conn, &album_upsert(artist, "X", &[artist]))?;
                insert_track(
                    &conn,
                    album,
                    &format!("/m/{n}.flac"),
                    "T",
                    1,
                    1,
                    &[artist, "Bo"],
                )?;
            }
            dao::find_or_create(&conn, "星街すいせい")?
        };
        let names = || -> anyhow::Result<Vec<String>> {
            let list = artists(tmp.db(), &FilterState::default())?;
            Ok(list.into_iter().map(|artist| artist.name).collect())
        };
        assert_eq!(names()?, ["Aki", "Zed", "星街すいせい"]);

        dao::set_english_name(&tmp.db().lock(), suisei, " Hoshimachi Suisei ")?;
        assert_eq!(names()?, ["Aki", "Hoshimachi Suisei (星街すいせい)", "Zed"]);
        let filter = FilterState {
            artist_id: Some(suisei),
            ..Default::default()
        };
        let row = super::tracks(tmp.db(), &filter)?.remove(0);
        let shown = "Hoshimachi Suisei (星街すいせい)";
        assert_eq!(row.album_artists_english.as_deref(), Some(shown));
        assert_eq!(row.album_artists, "星街すいせい");
        assert_eq!(row.artists, "星街すいせい; Bo");
        let all = super::tracks(tmp.db(), &FilterState::default())?;
        assert_eq!(
            all.iter()
                .filter(|row| row.album_artists_english.is_some())
                .count(),
            1
        );
        // Files keep the original name, so a scan must still find the artist by it.
        assert_eq!(
            dao::find_or_create(&tmp.db().lock(), "星街すいせい")?,
            suisei
        );

        dao::set_english_name(&tmp.db().lock(), suisei, " ")?;
        assert_eq!(dao::english_name(&tmp.db().lock(), suisei)?, None);
        assert_eq!(names()?, ["Aki", "Zed", "星街すいせい"]);
        Ok(())
    }

    #[test]
    fn albums_are_sorted_as_a_whole() {
        let track = |id, album: i64, artist: &str, year| TrackRow {
            id,
            album_id: Some(album),
            album_artists: artist.into(),
            year,
            ..Default::default()
        };
        let mut tracks = vec![
            track(1, 1, "bo", Some(2001)),
            track(2, 1, "bo", Some(1999)),
            track(3, 2, "", None),
            track(4, 3, "星街すいせい", Some(2020)),
            track(5, 4, "Aki", Some(1999)),
        ];
        tracks[3].album_artists_english = Some("Hoshimachi Suisei (星街すいせい)".into());
        let order = |by, descending| -> Vec<i64> {
            let sorted = sort_albums(tracks.clone(), Sort { by, descending });
            sorted.iter().map(|track| track.id).collect()
        };
        assert_eq!(order(SortKey::Album, false), [1, 2, 3, 4, 5]);
        assert_eq!(order(SortKey::Album, true), [5, 4, 3, 1, 2]);
        assert_eq!(order(SortKey::Artist, false), [5, 1, 2, 4, 3]);
        assert_eq!(order(SortKey::Artist, true), [4, 1, 2, 5, 3]);
        // The first album counts as 1999 and stays before the other one.
        assert_eq!(order(SortKey::Year, false), [1, 2, 5, 4, 3]);
        assert_eq!(order(SortKey::Year, true), [4, 1, 2, 5, 3]);
    }
}
