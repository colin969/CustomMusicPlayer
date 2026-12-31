//! Metadata reading and writing backed by [`lofty`].
//!
//! Tags that may hold multiple values (`Artist`, `Album Artist`, `Composer`,
//! `Performer`, `Genre`) are stored as `;`-separated strings and exposed as
//! vectors via [`split_multi`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagItem};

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
    pub raw: RawTexts,
}

/// Fields that may hold several values, as they are in the file: neither
/// split, trimmed nor deduplicated. Separate entries are joined with `; `.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawTexts {
    pub artists: String,
    pub album_artists: String,
    pub composers: String,
    pub performers: String,
    pub genre: String,
}

/// Fields the tag editor may change. `None` fields are left untouched. For
/// texts an empty value, and for numbers and the cover `Some(None)`, removes
/// the field. Texts are written exactly as given: several values are separated
/// with `;` by whoever writes them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagEdits {
    pub title: Option<String>,
    pub artists: Option<String>,
    pub album: Option<String>,
    pub album_artists: Option<String>,
    pub composers: Option<String>,
    pub performers: Option<String>,
    pub genre: Option<String>,
    pub year: Option<Option<i32>>,
    pub track_number: Option<Option<u32>>,
    pub total_tracks: Option<Option<u32>>,
    pub disc_number: Option<Option<u32>>,
    pub total_discs: Option<Option<u32>>,
    pub comment: Option<String>,
    /// Encoded image (JPEG or PNG).
    pub cover: Option<Option<Vec<u8>>>,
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
        raw: RawTexts {
            artists: raw_text(tag, ItemKey::TrackArtist),
            album_artists: raw_text(tag, ItemKey::AlbumArtist),
            composers: raw_text(tag, ItemKey::Composer),
            performers: raw_text(tag, ItemKey::Performer),
            genre: raw_text(tag, ItemKey::Genre),
        },
    })
}

/// The album artist's name for sorting, if the file has one in Latin letters.
pub fn latin_album_artist(path: &Path) -> Option<String> {
    let file = lofty::read_from_path(path).ok()?;
    let tag = file.primary_tag().or_else(|| file.first_tag())?;
    let name = tag.get_string(ItemKey::AlbumArtistSortOrder)?.trim();
    let latin = name.chars().any(|c| c.is_ascii_alphabetic());
    // Accents are fine, but not Japanese, Cyrillic and so on.
    let only = name.chars().all(|c| c < '\u{250}');
    (latin && only).then(|| name.to_string())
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
///
/// The change is made to a copy that then replaces the file, so an error or
/// crash cannot leave a damaged file, and a track being played (which keeps
/// the old file open) is not disturbed.
pub fn write(path: &Path, edits: &TagEdits) -> anyhow::Result<()> {
    change(path, |tag| apply_edits(tag, edits))
}

/// Former content of some fields of a file, to undo an edit exactly: also
/// what [`TrackMetadata`] does not show, such as a full date behind the year.
#[derive(Debug, Clone)]
pub struct TagBackup {
    fields: Vec<(ItemKey, Vec<TagItem>)>,
    pictures: Option<Arc<Vec<Picture>>>,
}

impl TagBackup {
    /// Shares the covers with `other` if they are the same, which is usual
    /// within an album.
    pub fn share_pictures(&mut self, other: &TagBackup) {
        if self.pictures == other.pictures {
            self.pictures = other.pictures.clone();
        }
    }
}

/// Like [`write`], and returns what it replaced.
pub fn write_with_backup(path: &Path, edits: &TagEdits) -> anyhow::Result<TagBackup> {
    let mut keys = Vec::new();
    let mut touch = |edited: bool, of: &[ItemKey]| {
        if edited {
            keys.extend_from_slice(of);
        }
    };
    touch(edits.title.is_some(), &[ItemKey::TrackTitle]);
    touch(edits.artists.is_some(), &[ItemKey::TrackArtist]);
    touch(edits.album.is_some(), &[ItemKey::AlbumTitle]);
    touch(edits.album_artists.is_some(), &[ItemKey::AlbumArtist]);
    touch(edits.composers.is_some(), &[ItemKey::Composer]);
    touch(edits.performers.is_some(), &[ItemKey::Performer]);
    touch(edits.genre.is_some(), &[ItemKey::Genre]);
    touch(edits.comment.is_some(), &[ItemKey::Comment]);
    touch(
        edits.year.is_some(),
        &[ItemKey::Year, ItemKey::RecordingDate],
    );
    // One item may hold both, like "3/12".
    touch(
        edits.track_number.is_some() || edits.total_tracks.is_some(),
        &[ItemKey::TrackNumber, ItemKey::TrackTotal],
    );
    touch(
        edits.disc_number.is_some() || edits.total_discs.is_some(),
        &[ItemKey::DiscNumber, ItemKey::DiscTotal],
    );
    let mut backup = None;
    change(path, |tag| {
        backup = Some(back_up(tag, &keys, edits.cover.is_some()));
        apply_edits(tag, edits)
    })?;
    backup.context("nothing was written")
}

/// Puts the backed up fields back, and returns what it replaced.
pub fn restore(path: &Path, backup: &TagBackup) -> anyhow::Result<TagBackup> {
    let keys: Vec<ItemKey> = backup.fields.iter().map(|(key, _)| *key).collect();
    let mut replaced = None;
    change(path, |tag| {
        replaced = Some(back_up(tag, &keys, backup.pictures.is_some()));
        for (key, items) in &backup.fields {
            tag.remove_key(*key);
            for item in items {
                tag.push(item.clone());
            }
        }
        if let Some(pictures) = &backup.pictures {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
            for picture in pictures.iter() {
                tag.push_picture(picture.clone());
            }
        }
        Ok(())
    })?;
    replaced.context("nothing was written")
}

fn back_up(tag: &Tag, keys: &[ItemKey], pictures: bool) -> TagBackup {
    TagBackup {
        fields: keys
            .iter()
            .map(|key| (*key, tag.get_items(*key).cloned().collect()))
            .collect(),
        pictures: pictures.then(|| Arc::new(tag.pictures().to_vec())),
    }
}

fn change(path: &Path, edit: impl FnOnce(&mut Tag) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let tag_context = || format!("failed to write metadata to {}", path.display());
    let permissions = std::fs::metadata(path)
        .with_context(tag_context)?
        .permissions();
    anyhow::ensure!(!permissions.readonly(), "{} is read-only", path.display());
    let mut tagged_file = lofty::read_from_path(path)
        .with_context(|| format!("failed to read metadata from {}", path.display()))?;
    let tag_type = tagged_file.primary_tag_type();
    if tagged_file.tag(tag_type).is_none() {
        // Start from the file's other tag, if any: once a primary tag exists
        // it is the only one read.
        let mut tag = tagged_file
            .first_tag()
            .cloned()
            .unwrap_or_else(|| Tag::new(tag_type));
        tag.re_map(tag_type);
        tagged_file.insert_tag(tag);
    }
    let tag = tagged_file
        .tag_mut(tag_type)
        .context("failed to prepare tag for writing")?;
    edit(tag)?;

    let name = path.file_name().context("not a file path")?;
    let copy = path.with_file_name(format!(".{}.cmp-tmp", name.to_string_lossy()));
    let result = (|| {
        std::fs::copy(path, &copy)?;
        tagged_file.save_to_path(&copy, WriteOptions::default())?;
        std::fs::File::open(&copy)?.sync_all()?;
        std::fs::rename(&copy, path)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&copy);
    }
    result.with_context(tag_context)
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

fn apply_edits(tag: &mut Tag, edits: &TagEdits) -> anyhow::Result<()> {
    let texts = [
        (ItemKey::TrackTitle, &edits.title),
        (ItemKey::AlbumTitle, &edits.album),
        (ItemKey::TrackArtist, &edits.artists),
        (ItemKey::AlbumArtist, &edits.album_artists),
        (ItemKey::Composer, &edits.composers),
        (ItemKey::Performer, &edits.performers),
        (ItemKey::Genre, &edits.genre),
        (ItemKey::Comment, &edits.comment),
    ];
    for (key, value) in texts {
        if let Some(value) = value {
            tag.remove_key(key);
            if !value.trim().is_empty() {
                tag.insert_text(key, value.clone());
            }
        }
    }
    if let Some(year) = edits.year {
        tag.remove_key(ItemKey::Year);
        tag.remove_key(ItemKey::RecordingDate);
        if let Some(year) = year {
            tag.insert_text(ItemKey::RecordingDate, year.to_string());
        }
    }
    match edits.track_number {
        Some(Some(number)) => tag.set_track(number),
        Some(None) => tag.remove_track(),
        None => {}
    }
    match edits.total_tracks {
        Some(Some(total)) => tag.set_track_total(total),
        Some(None) => tag.remove_track_total(),
        None => {}
    }
    match edits.disc_number {
        Some(Some(number)) => tag.set_disk(number),
        Some(None) => tag.remove_disk(),
        None => {}
    }
    match edits.total_discs {
        Some(Some(total)) => tag.set_disk_total(total),
        Some(None) => tag.remove_disk_total(),
        None => {}
    }
    if let Some(cover) = &edits.cover {
        while !tag.pictures().is_empty() {
            tag.remove_picture(0);
        }
        if let Some(bytes) = cover {
            let mut picture = Picture::from_reader(&mut bytes.as_slice())
                .context("the cover is not a supported image")?;
            picture.set_pic_type(PictureType::CoverFront);
            tag.push_picture(picture);
        }
    }
    Ok(())
}

fn raw_text(tag: Option<&Tag>, key: ItemKey) -> String {
    let entries: Vec<&str> = tag
        .map(|tag| tag.get_strings(key).collect())
        .unwrap_or_default();
    entries.join(MULTI_SEPARATOR)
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
            artists: Some("X; Y".to_owned()),
            album_artists: Some("AA;BB".to_owned()),
            genre: Some("Rock; Jazz".to_owned()),
            year: Some(Some(2024)),
            track_number: Some(Some(5)),
            total_tracks: Some(Some(9)),
            disc_number: Some(Some(2)),
            total_discs: Some(Some(3)),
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

    /// Tags this app does not know must come through an edit untouched.
    #[test]
    fn write_keeps_unknown_tags_and_leaves_no_copy_behind() -> anyhow::Result<()> {
        use lofty::config::ParseOptions;
        use lofty::flac::FlacFile;
        use lofty::mpeg::MpegFile;
        use std::fs::File;

        let dir = crate::db::TempDb::new()?;
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let edits = TagEdits {
            title: Some("New".into()),
            track_number: Some(Some(7)),
            ..TagEdits::default()
        };

        let flac = dir.dir().join("a.flac");
        std::fs::copy(fixtures.join("tone.flac"), &flac)?;
        let mut file = FlacFile::read_from(&mut File::open(&flac)?, ParseOptions::new())?;
        let tags = file.vorbis_comments_mut().context("no comments")?;
        tags.push("DEEZER_TRACK_ID".into(), "4408124441".into());
        tags.push("BARCODE".into(), "700087668291".into());
        file.save_to_path(&flac, WriteOptions::default())?;
        write(&flac, &edits)?;
        let file = FlacFile::read_from(&mut File::open(&flac)?, ParseOptions::new())?;
        let tags = file.vorbis_comments().context("no comments")?;
        assert_eq!(tags.get("DEEZER_TRACK_ID"), Some("4408124441"));
        assert_eq!(tags.get("BARCODE"), Some("700087668291"));
        assert_eq!(tags.get("TITLE"), Some("New"));

        let mp3 = dir.dir().join("b.mp3");
        std::fs::copy(fixtures.join("second.mp3"), &mp3)?;
        let mut file = MpegFile::read_from(&mut File::open(&mp3)?, ParseOptions::new())?;
        let tags = file.id3v2_mut().context("no id3v2")?;
        tags.insert_user_text("DEEZER_TRACK_ID".into(), "44".into());
        file.save_to_path(&mp3, WriteOptions::default())?;
        write(&mp3, &edits)?;
        let file = MpegFile::read_from(&mut File::open(&mp3)?, ParseOptions::new())?;
        let tags = file.id3v2().context("no id3v2")?;
        assert_eq!(tags.get_user_text("DEEZER_TRACK_ID"), Some("44"));

        let names: Vec<_> = std::fs::read_dir(dir.dir())?
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains("tmp"))
            .collect();
        assert!(names.is_empty(), "{names:?}");
        Ok(())
    }

    #[test]
    fn raw_texts_are_kept_exactly_and_still_split_for_the_library() -> anyhow::Result<()> {
        let dir = crate::db::TempDb::new()?;
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for name in ["tone.flac", "second.mp3"] {
            let path = dir.dir().join(name);
            std::fs::copy(fixtures.join(name), &path)?;
            let text = "Aki ;Bo;; Aki".to_string();
            write(
                &path,
                &TagEdits {
                    artists: Some(text.clone()),
                    genre: Some(text.clone()),
                    ..TagEdits::default()
                },
            )?;
            let meta = read(&path)?;
            assert_eq!((&meta.raw.artists, &meta.raw.genre), (&text, &text));
            assert_eq!(meta.artists, ["Aki", "Bo"]);
        }
        Ok(())
    }

    #[test]
    fn write_clears_fields_and_replaces_the_cover() -> anyhow::Result<()> {
        let dir = crate::db::TempDb::new()?;
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let cover = std::fs::read(fixtures.join("cover.png"))?;
        for name in ["tone.flac", "second.mp3"] {
            let path = dir.dir().join(name);
            std::fs::copy(fixtures.join(name), &path)?;
            write(
                &path,
                &TagEdits {
                    year: Some(None),
                    track_number: Some(None),
                    total_tracks: Some(None),
                    genre: Some(String::new()),
                    cover: Some(Some(cover.clone())),
                    ..TagEdits::default()
                },
            )?;
            let meta = read(&path)?;
            assert_eq!(
                (meta.year, meta.track_number, meta.total_tracks),
                (None, None, None)
            );
            assert_eq!(meta.genre, "");
            assert!(!meta.title.is_empty());
            assert_eq!(extract_cover(&path)?.as_ref(), Some(&cover));
            write(
                &path,
                &TagEdits {
                    cover: Some(None),
                    ..TagEdits::default()
                },
            )?;
            assert_eq!(extract_cover(&path)?, None);
        }
        Ok(())
    }
}
