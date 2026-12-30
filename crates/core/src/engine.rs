//! Audio playback engine backed by rodio.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;
use rodio::Source;

use crate::config::PlaybackConfig;
use crate::gain;

/// High-level transport state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

pub struct Engine {
    player: rodio::Player,
    _sink: rodio::stream::MixerDeviceSink,
    state: Mutex<PlaybackState>,
    master_volume: Mutex<f32>,
    config: Mutex<PlaybackConfig>,
}

impl Engine {
    /// Opens the default audio device. Returns an error (with a clear message)
    /// if no audio device is available.
    pub fn new() -> anyhow::Result<Engine> {
        let sink =
            open_sink().map_err(|e| anyhow::anyhow!("failed to open default audio device: {e}"))?;
        let player = rodio::Player::connect_new(sink.mixer());
        Ok(Engine {
            player,
            _sink: sink,
            state: Mutex::new(PlaybackState::Stopped),
            master_volume: Mutex::new(1.0),
            config: Mutex::new(PlaybackConfig::default()),
        })
    }

    /// Plays one audio file: decodes it, applies the track gain to the
    /// source, and appends it to the player. With gapless enabled the source
    /// is queued behind any currently-playing sound; otherwise the player is
    /// stopped first.
    pub fn play_path(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        let file = File::open(path)
            .with_context(|| format!("failed to open audio file {}", path.display()))?;
        let decoder = rodio::Decoder::new(BufReader::new(file))
            .with_context(|| format!("failed to decode audio file {}", path.display()))?;

        let linear = gain::db_to_linear(gain_db) as f32;
        let source = decoder.amplify(linear);

        let master = *self.master_volume.lock().unwrap();
        self.player.set_volume(master);

        if !self.config.lock().unwrap().gapless_enabled {
            self.player.stop();
        }
        self.player.append(source);
        self.player.play();
        *self.state.lock().unwrap() = PlaybackState::Playing;
        Ok(())
    }

    /// Sets the master volume (1.0 = unity). Track gain is applied per source,
    /// so the player volume is the master only.
    pub fn set_master_volume(&self, volume: f32) {
        *self.master_volume.lock().unwrap() = volume;
        self.player.set_volume(volume);
    }

    /// Replaces the playback configuration (gapless / crossfade).
    pub fn set_playback_config(&self, config: PlaybackConfig) {
        *self.config.lock().unwrap() = config;
    }

    /// Returns a copy of the current playback configuration.
    pub fn playback_config(&self) -> PlaybackConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn master_volume(&self) -> f32 {
        *self.master_volume.lock().unwrap()
    }

    pub fn pause(&self) {
        let mut state = self.state.lock().unwrap();
        if *state == PlaybackState::Playing {
            self.player.pause();
            *state = PlaybackState::Paused;
        }
    }

    pub fn resume(&self) {
        let mut state = self.state.lock().unwrap();
        if *state == PlaybackState::Paused {
            self.player.play();
            *state = PlaybackState::Playing;
        }
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        self.player.stop();
        self.player.clear();
        *state = PlaybackState::Stopped;
    }

    pub fn seek(&self, position: Duration) -> anyhow::Result<()> {
        if self.player.empty() {
            return Ok(());
        }
        self.player
            .try_seek(position)
            .map_err(|e| anyhow::anyhow!("failed to seek: {e}"))
    }

    /// Elapsed position within the current sound (0 when nothing is playing).
    pub fn elapsed(&self) -> Duration {
        if *self.state.lock().unwrap() == PlaybackState::Stopped || self.player.empty() {
            Duration::ZERO
        } else {
            self.player.get_pos()
        }
    }

    /// True once the queue has fully drained (track finished).
    pub fn is_finished(&self) -> bool {
        self.player.empty()
    }

    pub fn state(&self) -> PlaybackState {
        *self.state.lock().unwrap()
    }
}

/// Opens the default output device with a generous (~250 ms or larger) buffer
/// so decoding/scheduling hiccups don't produce audible underruns. Falls back
/// to rodio's built-in device selection if that configuration isn't supported.
fn open_sink() -> Result<rodio::stream::MixerDeviceSink, rodio::stream::DeviceSinkError> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    use rodio::stream::{DeviceSinkBuilder, DeviceSinkError};

    let large_buffer = (|| -> Result<rodio::stream::MixerDeviceSink, DeviceSinkError> {
        let device = rodio::cpal::default_host()
            .default_output_device()
            .ok_or(DeviceSinkError::NoDevice)?;
        let sample_rate = device
            .default_output_config()
            .map_err(DeviceSinkError::DefaultSinkConfigError)?
            .sample_rate();
        // Aim for ~250 ms of audio, rounded up to a power of two.
        let frames = (sample_rate / 4).next_power_of_two();
        DeviceSinkBuilder::from_device(device)?
            .with_buffer_size(rodio::cpal::BufferSize::Fixed(frames))
            .open_stream()
    })();

    large_buffer.or_else(|_| DeviceSinkBuilder::open_default_sink())
}

/// Generates an in-memory mono 16-bit PCM WAV file: a sine tone of `seconds`
/// duration at `sample_rate` Hz and `frequency` Hz, returned as the complete
/// RIFF/WAVE byte vector.
pub fn sine_wave_wav(sample_rate: u32, frequency: f32, seconds: f32) -> Vec<u8> {
    assert!(sample_rate > 0, "sample_rate must be non-zero");
    assert!(seconds > 0.0, "seconds must be positive");

    let sample_count = ((sample_rate as f32 * seconds).round() as u32).max(1);
    let data_len = sample_count * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);

    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());

    let amplitude = 0.8 * i16::MAX as f32;
    for i in 0..sample_count {
        let t = i as f32 / sample_rate as f32;
        let sample = (amplitude * (2.0 * std::f32::consts::PI * frequency * t).sin()) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::Source;
    use std::io::Cursor;

    #[test]
    fn decodes_in_memory_sine_wav() {
        let wav = sine_wave_wav(44100, 440.0, 1.0);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");

        let decoder = rodio::Decoder::new(Cursor::new(wav)).expect("decode in-memory wav");
        assert_eq!(decoder.channels().get(), 1);
        assert_eq!(decoder.sample_rate().get(), 44100);
        assert_eq!(decoder.count(), 44100);
    }

    #[test]
    fn wav_reports_one_second_duration() {
        let wav = sine_wave_wav(44100, 440.0, 1.0);
        let decoder = rodio::Decoder::new(Cursor::new(wav)).expect("decode in-memory wav");
        let duration = decoder.total_duration().expect("wav total duration");
        let one_sec = Duration::from_secs(1);
        let diff = duration.abs_diff(one_sec);
        assert!(diff < Duration::from_millis(10), "duration {duration:?}");
    }

    #[test]
    fn playback_config_defaults_and_updates() {
        let Ok(engine) = Engine::new() else {
            return; // no audio device on this host: treat as skipped
        };
        assert_eq!(engine.playback_config(), PlaybackConfig::default());
        let updated = PlaybackConfig {
            gapless_enabled: false,
            crossfade_ms: 250,
        };
        engine.set_playback_config(updated.clone());
        assert_eq!(engine.playback_config(), updated);
    }
}
