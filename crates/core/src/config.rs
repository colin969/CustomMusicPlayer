//! Settings (`config.toml`, meant to be hand-editable) and the state restored
//! on the next start (`state.json`).

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::query::{FilterState, Sort};
use crate::queue::RepeatMode;

/// Playback-related configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Folders scanned for music.
    pub library_roots: Vec<PathBuf>,
    /// Name of a theme: `light`, `dark` or a file in the `themes` folder.
    pub theme: String,
    /// Start with the filter that was active when the app was closed.
    pub restore_filter: bool,
    pub playback: PlaybackConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            library_roots: Vec::new(),
            theme: "light".into(),
            restore_filter: false,
            playback: PlaybackConfig::default(),
        }
    }
}

impl Config {
    /// Reads the settings. A missing file gives the defaults.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match read(path)? {
            Some(text) => {
                toml::from_str(&text).with_context(|| format!("mistake in {}", path.display()))
            }
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        write(path, &toml::to_string_pretty(self)?)
    }
}

/// What the app remembers by itself between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedState {
    /// Volume slider position, 0 to 1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub filter: FilterState,
    /// Order of the albums in the track table.
    pub sort: Sort,
    /// Playlist that was open instead of the filtered library.
    pub playlist: Option<i64>,
    /// Track that was playing or paused.
    pub current: Option<i64>,
    /// The queue in play order.
    pub queue: Vec<i64>,
    /// The order it goes back to without shuffle; empty if that is the same.
    pub unshuffled: Vec<i64>,
}

impl Default for SavedState {
    fn default() -> Self {
        Self {
            volume: 1.0,
            shuffle: false,
            repeat: RepeatMode::Off,
            filter: FilterState::default(),
            sort: Sort::default(),
            playlist: None,
            current: None,
            queue: Vec::new(),
            unshuffled: Vec::new(),
        }
    }
}

impl SavedState {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match read(path)? {
            Some(text) => Ok(serde_json::from_str(&text)?),
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        write(path, &serde_json::to_string(self)?)
    }
}

fn read(path: &Path) -> anyhow::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

/// Replaces the file in one step, so a crash cannot leave half of it.
fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    let result = (|| {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let new = path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, path)
    })();
    result.with_context(|| format!("failed to save {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;
    use crate::query::SortKey;

    #[test]
    fn defaults_when_there_is_no_file_yet() {
        let dir = TempDb::new().unwrap();
        let config = Config::load(&dir.dir().join("none.toml")).unwrap();
        assert_eq!(config, Config::default());
        assert!(config.playback.gapless_enabled);
        assert!(!config.restore_filter);
        let state = SavedState::load(&dir.dir().join("none.json")).unwrap();
        assert_eq!(state, SavedState::default());
    }

    #[test]
    fn settings_and_state_round_trip() {
        let dir = TempDb::new().unwrap();
        let config = Config {
            library_roots: vec!["/music/日本".into(), "/b \"quoted\"".into()],
            theme: "dark".into(),
            restore_filter: true,
            playback: PlaybackConfig {
                gapless_enabled: false,
                crossfade_ms: 1500,
            },
        };
        let path = dir.dir().join("new folder/config.toml");
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);

        let state = SavedState {
            volume: 0.4,
            shuffle: true,
            repeat: RepeatMode::One,
            filter: FilterState {
                library_ids: vec![2],
                ..Default::default()
            },
            sort: Sort {
                by: SortKey::Year,
                descending: true,
            },
            playlist: Some(3),
            current: Some(5),
            queue: vec![9, 5, 7],
            unshuffled: vec![1, 2, 3],
        };
        let path = dir.dir().join("state.json");
        state.save(&path).unwrap();
        assert_eq!(SavedState::load(&path).unwrap(), state);
    }

    #[test]
    fn a_partial_file_keeps_other_defaults_and_a_broken_one_is_an_error() {
        let dir = TempDb::new().unwrap();
        let path = dir.dir().join("config.toml");
        fs::write(&path, "theme = \"dark\"\n[playback]\ncrossfade_ms = 5\n").unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(
            (config.theme.as_str(), config.playback.crossfade_ms),
            ("dark", 5)
        );
        assert!(config.playback.gapless_enabled);
        fs::write(&path, "theme = ").unwrap();
        assert!(Config::load(&path).is_err());
    }
}
