//! Shared fixture paths, expectations and a generator for the committed test
//! fixtures under `tests/fixtures/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagType};

pub const TONE_TITLE: &str = "Tone One";
pub const TONE_ALBUM: &str = "Test Album";
pub const TONE_GENRE: &str = "Rock; Jazz";
pub const TONE_YEAR: i32 = 2020;
pub const TONE_COMMENT: &str = "Tone fixture comment";

pub const SECOND_TITLE: &str = "Second Song";
pub const SECOND_ALBUM: &str = "Second Album";
pub const SECOND_GENRE: &str = "Classical";
pub const SECOND_YEAR: i32 = 1999;
pub const SECOND_COMMENT: &str = "Second fixture comment";

pub const COVER_BYTES: &[u8] = include_bytes!("../fixtures/cover.png");

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn tone_flac() -> PathBuf {
    fixtures_dir().join("tone.flac")
}

pub fn second_mp3() -> PathBuf {
    fixtures_dir().join("second.mp3")
}

/// Regenerates the committed audio fixtures (requires `ffmpeg` on PATH).
pub fn regenerate_fixtures() -> anyhow::Result<()> {
    let dir = fixtures_dir();
    fs::create_dir_all(&dir)?;
    generate_tone_flac(&tone_flac())?;
    generate_second_mp3(&second_mp3())?;
    Ok(())
}

fn generate_tone_flac(path: &Path) -> anyhow::Result<()> {
    run(Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.5",
            "-ar",
            "8000",
            "-ac",
            "1",
            "-y",
        ])
        .arg(path))?;

    let mut tagged = lofty::read_from_path(path)?;
    let mut tag = Tag::new(TagType::VorbisComments);
    tag.set_title(TONE_TITLE.to_owned());
    tag.set_artist("C; D".to_owned());
    tag.set_album(TONE_ALBUM.to_owned());
    tag.set_track(3);
    tag.set_track_total(12);
    tag.set_disk(1);
    tag.set_disk_total(2);
    tag.set_genre(TONE_GENRE.to_owned());
    tag.set_comment(TONE_COMMENT.to_owned());
    tag.insert_text(ItemKey::AlbumArtist, "A; B".to_owned());
    tag.insert_text(ItemKey::Composer, "Comp One; Comp Two".to_owned());
    tag.insert_text(ItemKey::Performer, "Perf One".to_owned());
    tag.insert_text(ItemKey::RecordingDate, TONE_YEAR.to_string());
    tagged.insert_tag(tag);
    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

fn generate_second_mp3(path: &Path) -> anyhow::Result<()> {
    run(Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:duration=0.5",
            "-ar",
            "22050",
            "-ac",
            "1",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "32k",
            "-y",
        ])
        .arg(path))?;

    let mut tagged = lofty::read_from_path(path)?;
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title(SECOND_TITLE.to_owned());
    tag.set_artist("E".to_owned());
    tag.set_album(SECOND_ALBUM.to_owned());
    tag.set_track(7);
    tag.set_track_total(12);
    tag.set_disk(2);
    tag.set_disk_total(2);
    tag.set_genre(SECOND_GENRE.to_owned());
    tag.set_comment(SECOND_COMMENT.to_owned());
    tag.insert_text(ItemKey::AlbumArtist, "F".to_owned());
    tag.insert_text(ItemKey::Composer, "G".to_owned());
    tag.insert_text(ItemKey::RecordingDate, SECOND_YEAR.to_string());
    tag.push_picture(
        Picture::unchecked(COVER_BYTES.to_vec())
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::Png)
            .build(),
    );
    tagged.insert_tag(tag);
    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

fn run(command: &mut Command) -> anyhow::Result<()> {
    let status = command
        .status()
        .with_context(|| format!("failed to run {command:?}"))?;
    if !status.success() {
        anyhow::bail!("command failed with {status}: {command:?}");
    }
    Ok(())
}
