//! Playback configuration.

/// Playback-related configuration (a subset of the full app config, which is
/// persisted as TOML by a later task).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackConfig {
    /// When true, the next track is pre-decoded and queued so playback is
    /// gapless; when false, the current sound is stopped before the next starts.
    pub gapless_enabled: bool,
    /// Crossfade duration in milliseconds. Stored for later DSP work; the
    /// current engine applies gapless but not yet sample-accurate crossfade.
    pub crossfade_ms: u64,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            gapless_enabled: true,
            crossfade_ms: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_gapless_on_no_crossfade() {
        let config = PlaybackConfig::default();
        assert!(config.gapless_enabled);
        assert_eq!(config.crossfade_ms, 0);
    }

    #[test]
    fn json_round_trip_preserves_config() {
        let config = PlaybackConfig {
            gapless_enabled: false,
            crossfade_ms: 1500,
        };
        let json = serde_json::to_string(&config).expect("serialize config");
        let parsed: PlaybackConfig = serde_json::from_str(&json).expect("deserialize config");
        assert_eq!(parsed, config);
    }
}
