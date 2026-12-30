//! Gain precedence helpers.

/// Converts a decibel gain value to a linear amplitude multiplier.
///
/// PLAN §6.2: `linear_gain = 10^(effective_db / 20)`.
pub fn db_to_linear(db: f64) -> f64 {
    10_f64.powf(db / 20.0)
}

/// Converts a linear amplitude multiplier back to decibels.
pub fn linear_to_db(linear: f64) -> f64 {
    20.0 * linear.log10()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::db::dao::{albums, libraries, tracks};
    use crate::query::{self, FilterState};

    fn album_upsert(key: &str, lib: i64) -> albums::AlbumUpsert {
        albums::AlbumUpsert {
            key: key.to_string(),
            title: format!("Album {key}"),
            year: Some(2020),
            genre: None,
            album_gain_db: None,
            cover_path: None,
            cover_hash: None,
            album_artists: vec!["Artist".to_string()],
            libraries: vec![lib],
        }
    }

    fn track_upsert(album_id: i64, path: &str, title: &str) -> tracks::TrackUpsert {
        tracks::TrackUpsert {
            path: path.to_string(),
            dir: "/music".to_string(),
            filename: path.rsplit('/').next().unwrap_or(path).to_string(),
            album_id: Some(album_id),
            title: title.to_string(),
            track_number: Some(1),
            total_tracks: Some(1),
            disc_number: Some(1),
            total_discs: Some(1),
            year: Some(2020),
            genre: None,
            composer: None,
            performer: None,
            comment: None,
            bitrate: None,
            sample_rate: None,
            channels: None,
            duration_ms: None,
            codec: None,
            song_gain_db: None,
            mtime_ms: Some(1_000),
            size_bytes: Some(1_000),
            missing: false,
            added_at: 100,
            updated_at: 100,
            track_artists: Vec::new(),
        }
    }

    fn effective_gain_for(album_gain: Option<f64>, track_gain: Option<f64>) -> anyhow::Result<f64> {
        let tmp = TempDb::new()?;
        {
            let conn = tmp.db().lock();
            let lib = libraries::find_or_create(&conn, "Music")?;
            let album_id = albums::find_or_create(&conn, &album_upsert("gain-album", lib))?;
            albums::set_gain(&conn, album_id, album_gain)?;
            let track_id =
                tracks::insert(&conn, &track_upsert(album_id, "/music/one.flac", "One"))?;
            tracks::set_gain(&conn, track_id, track_gain)?;
        }
        let rows = query::tracks(tmp.db(), &FilterState::default())?;
        assert_eq!(rows.len(), 1);
        Ok(rows[0].gain_db)
    }

    #[test]
    fn song_gain_beats_album_gain() -> anyhow::Result<()> {
        assert_eq!(effective_gain_for(Some(-6.0), Some(-2.5))?, -2.5);
        Ok(())
    }

    #[test]
    fn album_gain_used_when_song_gain_absent() -> anyhow::Result<()> {
        assert_eq!(effective_gain_for(Some(-6.0), None)?, -6.0);
        Ok(())
    }

    #[test]
    fn zero_gain_when_neither_set() -> anyhow::Result<()> {
        assert_eq!(effective_gain_for(None, None)?, 0.0);
        Ok(())
    }

    #[test]
    fn db_to_linear_known_values() {
        assert_eq!(db_to_linear(0.0), 1.0);
        // 6 dB is the conventional "roughly double/half" approximation, not exact.
        let approx_eps = 1e-2;
        assert!((db_to_linear(-6.0) - 0.5).abs() < approx_eps);
        assert!((db_to_linear(6.0) - 2.0).abs() < approx_eps);
    }

    #[test]
    fn db_linear_db_round_trips() {
        let eps = 1e-9;
        for db in [-12.0, -3.0, 0.0, 3.0, 12.0] {
            let back = linear_to_db(db_to_linear(db));
            assert!((back - db).abs() < eps, "failed for {db}: got {back}");
        }
    }
}
