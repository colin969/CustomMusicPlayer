//! Metadata reading and writing backed by [`lofty`].
//!
//! Tags that may hold multiple values (`Artist`, `Album Artist`, `Composer`,
//! `Performer`, `Genre`) are stored as `;`-separated strings and exposed as
//! vectors via [`split_multi`].

use std::path::{Path, PathBuf};

use anyhow::Context;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::tag::{Accessor, ItemKey, Tag};

const MULTI_SEPARATOR: &str = "; ";

/// Metadata read from an audio file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMetadata {
    pub path: PathBuf,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub album_artists: Vec<String>,
    pub composers: Vec<String>,
    pub performers: Vec<String>,
    pub genre: String,
    pub year: Option<i32>,
    pub track_number: Option<u32>,
    pub total_tracks: Option<u32>,
    pub disc_number: Option<u32>,
    pub total_discs: Option<u32>,
    pub comment: String,
    pub duration_ms: u64,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub channels: u8,
    pub codec: String,
}

/// Fields the tag editor may change. `None` fields are left untouched.
#[derive(Debug, Clone, Default)]
pub struct TagEdits {
    pub title: Option<String>,
    pub artists: Option<Vec<String>>,
    pub album: Option<String>,
    pub album_artists: Option<Vec<String>>,
    pub composers: Option<Vec<String>>,
    pub performers: Option<Vec<String>>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_number: Option<u32>,
    pub total_tracks: Option<u32>,
    pub disc_number: Option<u32>,
    pub total_discs: Option<u32>,
    pub comment: Option<String>,
}

/// Reads metadata from `path`, using lofty's primary tag (falling back to the
/// first available tag) and audio properties.
pub fn read(path: &Path) -> anyhow::Result<TrackMetadata> {
    let tagged_file = lofty::read_from_path(path)
        .with_context(|| format!("failed to read metadata from {}", path.display()))?;
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());
    let properties = tagged_file.properties();

    let (track_number, total_tracks) = tag
        .map(|tag| read_number_pair(tag, ItemKey::TrackNumber, ItemKey::TrackTotal))
        .unwrap_or((None, None));
    let (disc_number, total_discs) = tag
        .map(|tag| read_number_pair(tag, ItemKey::DiscNumber, ItemKey::DiscTotal))
        .unwrap_or((None, None));

    Ok(TrackMetadata {
        path: path.to_path_buf(),
        title: get_text(tag, ItemKey::TrackTitle),
        artists: tag_multi(tag, ItemKey::TrackArtist),
        album: get_text(tag, ItemKey::AlbumTitle),
        album_artists: tag_multi(tag, ItemKey::AlbumArtist),
        composers: tag_multi(tag, ItemKey::Composer),
        performers: tag_multi(tag, ItemKey::Performer),
        genre: tag_multi(tag, ItemKey::Genre).join(MULTI_SEPARATOR),
        year: read_year(tag),
        track_number,
        total_tracks,
        disc_number,
        total_discs,
        comment: get_text(tag, ItemKey::Comment),
        duration_ms: properties.duration().as_millis() as u64,
        bitrate: properties.audio_bitrate().unwrap_or(0),
        sample_rate: properties.sample_rate().unwrap_or(0),
        channels: properties.channels().unwrap_or(0),
        codec: codec_name(tagged_file.file_type()).to_owned(),
    })
}

/// Splits a multi-value tag string on `;`, trims each part, drops empty parts
/// and removes duplicates (case-sensitively) while preserving first-seen order.
pub fn split_multi(s: &str) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for part in s.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !values.iter().any(|v| v == part) {
            values.push(part.to_owned());
        }
    }
    values
}

/// Writes `edits` back to `path`, leaving `None` fields untouched.
pub fn write(path: &Path, edits: &TagEdits) -> anyhow::Result<()> {
    let mut tagged_file = lofty::read_from_path(path)
        .with_context(|| format!("failed to read metadata from {}", path.display()))?;
    let tag_type = tagged_file.primary_tag_type();
    if tagged_file.tag(tag_type).is_none() {
        tagged_file.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged_file
        .tag_mut(tag_type)
        .context("failed to prepare tag for writing")?;
    apply_edits(tag, edits);

    tagged_file
        .save_to_path(path, WriteOptions::default())
        .with_context(|| format!("failed to write metadata to {}", path.display()))?;
    Ok(())
}

/// Returns the raw bytes of the embedded cover picture, preferring a front
/// cover and falling back to any embedded picture.
pub fn extract_cover(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    let tagged_file = lofty::read_from_path(path)
        .with_context(|| format!("failed to read cover art from {}", path.display()))?;
    for tag in tagged_file.tags() {
        if let Some(picture) = tag.get_picture_type(PictureType::CoverFront) {
            return Ok(Some(picture.data().to_vec()));
        }
    }
    for tag in tagged_file.tags() {
        if let Some(picture) = tag.pictures().first() {
            return Ok(Some(picture.data().to_vec()));
        }
    }
    Ok(None)
}

fn apply_edits(tag: &mut Tag, edits: &TagEdits) {
    if let Some(title) = &edits.title {
        tag.set_title(title.clone());
    }
    if let Some(album) = &edits.album {
        tag.set_album(album.clone());
    }
    if let Some(genre) = &edits.genre {
        tag.set_genre(genre.clone());
    }
    if let Some(comment) = &edits.comment {
        tag.set_comment(comment.clone());
    }
    if let Some(artists) = &edits.artists {
        insert_multi(tag, ItemKey::TrackArtist, artists);
    }
    if let Some(album_artists) = &edits.album_artists {
        insert_multi(tag, ItemKey::AlbumArtist, album_artists);
    }
    if let Some(composers) = &edits.composers {
        insert_multi(tag, ItemKey::Composer, composers);
    }
    if let Some(performers) = &edits.performers {
        insert_multi(tag, ItemKey::Performer, performers);
    }
    if let Some(year) = edits.year {
        tag.remove_key(ItemKey::Year);
        let _ = tag.insert_text(ItemKey::RecordingDate, year.to_string());
    }
    if let Some(number) = edits.track_number {
        tag.set_track(number);
    }
    if let Some(total) = edits.total_tracks {
        tag.set_track_total(total);
    }
    if let Some(number) = edits.disc_number {
        tag.set_disk(number);
    }
    if let Some(total) = edits.total_discs {
        tag.set_disk_total(total);
    }
}

fn insert_multi(tag: &mut Tag, key: ItemKey, values: &[String]) {
    let joined = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(MULTI_SEPARATOR);
    if joined.is_empty() {
        tag.remove_key(key);
    } else {
        let _ = tag.insert_text(key, joined);
    }
}

fn get_text(tag: Option<&Tag>, key: ItemKey) -> String {
    tag.and_then(|tag| tag.get_string(key))
        .unwrap_or_default()
        .to_owned()
}

fn tag_multi(tag: Option<&Tag>, key: ItemKey) -> Vec<String> {
    let Some(tag) = tag else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for raw in tag.get_strings(key) {
        for value in split_multi(raw) {
            if !values.iter().any(|existing| existing == &value) {
                values.push(value);
            }
        }
    }
    values
}

fn read_year(tag: Option<&Tag>) -> Option<i32> {
    let tag = tag?;
    if let Some(timestamp) = tag.date() {
        return Some(i32::from(timestamp.year));
    }
    tag.get_string(ItemKey::RecordingDate)
        .or_else(|| tag.get_string(ItemKey::Year))
        .and_then(parse_year)
}

fn parse_year(s: &str) -> Option<i32> {
    s.split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())
        .and_then(|part| part.parse::<i32>().ok())
        .filter(|year| (1000..=9999).contains(year))
}

fn read_number_pair(
    tag: &Tag,
    number_key: ItemKey,
    total_key: ItemKey,
) -> (Option<u32>, Option<u32>) {
    let raw_number = tag.get_string(number_key).map(str::trim);
    let mut number = raw_number.and_then(parse_u32);
    let mut total = tag.get_string(total_key).and_then(parse_u32);
    if let Some(raw) = raw_number
        && let Some((left, right)) = raw.split_once('/')
    {
        number = parse_u32(left);
        if total.is_none() {
            total = parse_u32(right);
        }
    }
    (number, total)
}

fn parse_u32(s: &str) -> Option<u32> {
    s.trim().parse::<u32>().ok()
}

fn codec_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Aac => "AAC",
        FileType::Aiff => "AIFF",
        FileType::Ape => "APE",
        FileType::Dff => "DFF",
        FileType::Dsf => "DSF",
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        FileType::Mp4 => "MP4",
        FileType::Mpc => "MPC",
        FileType::Opus => "OPUS",
        FileType::Vorbis => "OGG",
        FileType::Speex => "SPEEX",
        FileType::Wav => "WAV",
        FileType::WavPack => "WV",
        FileType::Custom(name) => name,
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    fn temp_copy(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "custom-music-player-t06-{}-{}-{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        let dest = dir.join(name);
        fs::copy(fixture(name), &dest).expect("copy fixture");
        dest
    }

    #[test]
    fn split_multi_handles_separators_whitespace_and_duplicates() {
        assert_eq!(split_multi("A; B"), vec!["A", "B"]);
        assert_eq!(split_multi(" A ; B ; "), vec!["A", "B"]);
        assert_eq!(split_multi("A;A; B"), vec!["A", "B"]);
        assert_eq!(split_multi(""), Vec::<String>::new());
        assert_eq!(split_multi(" ; ; "), Vec::<String>::new());
        assert_eq!(split_multi("Single"), vec!["Single"]);
        assert_eq!(split_multi("A; a; A"), vec!["A", "a"]);
    }

    #[test]
    fn write_round_trip_changes_only_edited_field() -> anyhow::Result<()> {
        let path = temp_copy("tone.flac");
        let before = read(&path)?;
        assert_eq!(before.title, "Tone One");
        assert_eq!(before.year, Some(2020));

        let edits = TagEdits {
            title: Some("Edited Title".to_owned()),
            ..TagEdits::default()
        };
        write(&path, &edits)?;

        let tagged_file = lofty::read_from_path(&path)?;
        let tag = tagged_file
            .primary_tag()
            .context("tag missing after write")?;
        assert_eq!(tag.get_string(ItemKey::TrackTitle), Some("Edited Title"));
        assert_eq!(
            tag.get_string(ItemKey::RecordingDate)
                .or_else(|| tag.get_string(ItemKey::Year)),
            Some("2020")
        );

        let after = read(&path)?;
        assert_eq!(after.title, "Edited Title");
        assert_eq!(after.year, before.year);
        assert_eq!(after.album, before.album);
        assert_eq!(after.artists, before.artists);
        assert_eq!(after.album_artists, before.album_artists);
        assert_eq!(after.composers, before.composers);
        assert_eq!(after.comment, before.comment);
        assert_eq!(after.track_number, before.track_number);
        assert_eq!(after.disc_number, before.disc_number);

        let _ = fs::remove_dir_all(path.parent().unwrap());
        Ok(())
    }

    #[test]
    fn write_updates_multi_value_and_numeric_fields() -> anyhow::Result<()> {
        let path = temp_copy("tone.flac");
        let edits = TagEdits {
            artists: Some(vec!["X".to_owned(), "Y".to_owned()]),
            album_artists: Some(vec!["AA".to_owned(), "BB".to_owned()]),
            genre: Some("Rock; Jazz".to_owned()),
            year: Some(2024),
            track_number: Some(5),
            total_tracks: Some(9),
            disc_number: Some(2),
            total_discs: Some(3),
            comment: Some("Updated comment".to_owned()),
            ..TagEdits::default()
        };
        write(&path, &edits)?;

        let after = read(&path)?;
        assert_eq!(after.artists, vec!["X", "Y"]);
        assert_eq!(after.album_artists, vec!["AA", "BB"]);
        assert_eq!(after.genre, "Rock; Jazz");
        assert_eq!(after.year, Some(2024));
        assert_eq!(after.track_number, Some(5));
        assert_eq!(after.total_tracks, Some(9));
        assert_eq!(after.disc_number, Some(2));
        assert_eq!(after.total_discs, Some(3));
        assert_eq!(after.comment, "Updated comment");
        assert_eq!(after.title, "Tone One");

        let _ = fs::remove_dir_all(path.parent().unwrap());
        Ok(())
    }
}
