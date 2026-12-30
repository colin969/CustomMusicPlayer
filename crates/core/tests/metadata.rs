mod common;

use std::path::Path;

use core::metadata::{extract_cover, read};

#[test]
#[ignore = "regenerates committed fixtures; requires ffmpeg on PATH"]
fn regenerate_fixtures() -> anyhow::Result<()> {
    common::regenerate_fixtures()
}

#[test]
fn reads_flac_fixture_tags_and_properties() -> anyhow::Result<()> {
    let path = common::tone_flac();
    let meta = read(&path)?;

    assert_eq!(meta.path, path);
    assert_eq!(meta.title, common::TONE_TITLE);
    assert_eq!(meta.artists, vec!["C", "D"]);
    assert_eq!(meta.album, common::TONE_ALBUM);
    assert_eq!(meta.album_artists, vec!["A", "B"]);
    assert_eq!(meta.composers, vec!["Comp One", "Comp Two"]);
    assert_eq!(meta.performers, vec!["Perf One"]);
    assert_eq!(meta.genre, common::TONE_GENRE);
    assert_eq!(meta.year, Some(common::TONE_YEAR));
    assert_eq!(meta.track_number, Some(3));
    assert_eq!(meta.total_tracks, Some(12));
    assert_eq!(meta.disc_number, Some(1));
    assert_eq!(meta.total_discs, Some(2));
    assert_eq!(meta.comment, common::TONE_COMMENT);

    assert_eq!(meta.codec, "FLAC");
    assert_eq!(meta.sample_rate, 8000);
    assert_eq!(meta.channels, 1);
    assert!(
        (400..=700).contains(&meta.duration_ms),
        "duration {}",
        meta.duration_ms
    );
    assert!(meta.bitrate > 0, "bitrate {}", meta.bitrate);
    Ok(())
}

#[test]
fn reads_mp3_fixture_tags_and_properties() -> anyhow::Result<()> {
    let path = common::second_mp3();
    let meta = read(&path)?;

    assert_eq!(meta.path, path);
    assert_eq!(meta.title, common::SECOND_TITLE);
    assert_eq!(meta.artists, vec!["E"]);
    assert_eq!(meta.album, common::SECOND_ALBUM);
    assert_eq!(meta.album_artists, vec!["F"]);
    assert_eq!(meta.composers, vec!["G"]);
    assert!(meta.performers.is_empty());
    assert_eq!(meta.genre, common::SECOND_GENRE);
    assert_eq!(meta.year, Some(common::SECOND_YEAR));
    assert_eq!(meta.track_number, Some(7));
    assert_eq!(meta.total_tracks, Some(12));
    assert_eq!(meta.disc_number, Some(2));
    assert_eq!(meta.total_discs, Some(2));
    assert_eq!(meta.comment, common::SECOND_COMMENT);

    assert_eq!(meta.codec, "MP3");
    assert_eq!(meta.sample_rate, 22050);
    assert_eq!(meta.channels, 1);
    assert!(
        (400..=700).contains(&meta.duration_ms),
        "duration {}",
        meta.duration_ms
    );
    assert!(meta.bitrate > 0, "bitrate {}", meta.bitrate);
    Ok(())
}

#[test]
fn extracts_embedded_cover_from_mp3_and_none_from_flac() -> anyhow::Result<()> {
    assert_eq!(
        extract_cover(&common::second_mp3())?,
        Some(common::COVER_BYTES.to_vec())
    );
    assert_eq!(extract_cover(&common::tone_flac())?, None);
    Ok(())
}

#[test]
fn read_missing_file_is_an_error() {
    assert!(read(Path::new("does-not-exist.flac")).is_err());
}
