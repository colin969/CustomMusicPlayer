//! Audio playback engine backed by rodio.

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use rodio::Source;

use crate::config::PlaybackConfig;
use crate::gain;
use crate::opus::{self, OpusSource};
use crate::readahead::{self, Handle, ReadAhead};

/// Frames per device buffer, about 85 ms at 48 kHz.
const DEVICE_FRAMES: u32 = 4096;

/// High-level transport state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

/// Written by the audio thread, which must not block or print, and read by
/// [`Engine::check`].
#[derive(Default)]
struct Health {
    /// The device ran out of audio: the callback came too late.
    underruns: AtomicU32,
    /// Silence was played because the decoder fell behind.
    starved: Arc<AtomicU32>,
    /// The device is gone and the stream will not come back.
    lost: AtomicBool,
}

pub struct Engine {
    /// Replaced on every hard cut: dropping a player silences it at once,
    /// while rodio's own `clear` blocks until the audio thread catches up.
    player: Mutex<rodio::Player>,
    /// Controls for the queued tracks, first one audible. May lag behind the
    /// player; see `current`.
    tracks: Mutex<VecDeque<Handle>>,
    sink: rodio::stream::MixerDeviceSink,
    health: Arc<Health>,
    /// Dropouts already logged by `check`.
    logged: AtomicU32,
    state: Mutex<PlaybackState>,
    master_volume: Mutex<f32>,
    config: Mutex<PlaybackConfig>,
}

impl Engine {
    /// Opens the default audio device. Returns an error (with a clear message)
    /// if no audio device is available.
    pub fn new() -> anyhow::Result<Engine> {
        let health = Arc::new(Health::default());
        let mut sink = open_sink(&health)
            .map_err(|e| anyhow::anyhow!("failed to open default audio device: {e}"))?;
        sink.log_on_drop(false);
        let player = rodio::Player::connect_new(sink.mixer());
        Ok(Engine {
            player: Mutex::new(player),
            tracks: Mutex::default(),
            sink,
            health,
            logged: AtomicU32::new(0),
            state: Mutex::new(PlaybackState::Stopped),
            master_volume: Mutex::new(1.0),
            config: Mutex::new(PlaybackConfig::default()),
        })
    }

    /// Plays one audio file: decodes it and appends it to the player, with the
    /// track gain applied. With gapless enabled the source
    /// is queued behind any currently-playing sound; otherwise the player is
    /// stopped first.
    pub fn play_path(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        let track = self.open_track(path, gain_db)?;
        if !self.config.lock().unwrap().gapless_enabled {
            self.silence();
        }
        self.append(track);
        Ok(())
    }

    /// Drops everything playing or queued and starts this file immediately.
    /// If the file cannot be opened, current playback is left alone.
    pub fn play_now(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        let track = self.open_track(path, gain_db)?;
        self.silence();
        self.append(track);
        Ok(())
    }

    /// Number of files playing or waiting to play.
    pub fn queued(&self) -> usize {
        self.player.lock().unwrap().len()
    }

    /// Opens a file and starts decoding it ahead.
    fn open_track(&self, path: &Path, gain_db: f64) -> anyhow::Result<(ReadAhead, Handle)> {
        let config = self.sink.config();
        readahead::spawn(
            open_source(path)?,
            gain::db_to_linear(gain_db) as f32,
            config.channel_count(),
            config.sample_rate(),
            self.health.starved.clone(),
        )
        .context("failed to start the decoder")
    }

    /// Reports trouble on the audio thread: logs new dropouts, and returns an
    /// error once the device is lost and a new engine is needed.
    pub fn check(&self) -> anyhow::Result<()> {
        let underruns = self.health.underruns.load(Ordering::Relaxed);
        let starved = self.health.starved.load(Ordering::Relaxed);
        if self.logged.swap(underruns + starved, Ordering::Relaxed) != underruns + starved {
            eprintln!("audio: dropouts so far: {underruns} late callback, {starved} slow decoding");
        }
        anyhow::ensure!(
            !self.health.lost.load(Ordering::Relaxed),
            "the audio device was disconnected"
        );
        Ok(())
    }

    /// Dropouts since the device was opened, of either kind.
    pub fn dropouts(&self) -> u32 {
        self.health.underruns.load(Ordering::Relaxed) + self.health.starved.load(Ordering::Relaxed)
    }

    /// Runs `f` on the audible track, if any.
    fn current<R>(&self, f: impl FnOnce(&Handle) -> R) -> Option<R> {
        let mut tracks = self.tracks.lock().unwrap();
        while tracks.len() > self.queued() {
            tracks.pop_front();
        }
        tracks.front().map(f)
    }

    fn append(&self, (source, handle): (ReadAhead, Handle)) {
        self.tracks.lock().unwrap().push_back(handle);
        {
            let player = self.player.lock().unwrap();
            player.append(source);
            player.play();
        }
        *self.state.lock().unwrap() = PlaybackState::Playing;
    }

    fn silence(&self) {
        let player = rodio::Player::connect_new(self.sink.mixer());
        player.set_volume(*self.master_volume.lock().unwrap());
        *self.player.lock().unwrap() = player;
        self.tracks.lock().unwrap().clear();
    }

    /// Changes the track gains of what is playing and queued, in that order.
    pub fn set_gains(&self, gains_db: &[f64]) {
        // Lined up from the end: a finished track may not have been noticed by
        // the caller yet.
        self.current(|_| ());
        let tracks = self.tracks.lock().unwrap();
        for (track, gain_db) in tracks.iter().rev().zip(gains_db.iter().rev()) {
            track.set_gain(gain::db_to_linear(*gain_db) as f32);
        }
    }

    /// Sets the master volume (1.0 = unity). Track gain is applied per source,
    /// so the player volume is the master only.
    pub fn set_master_volume(&self, volume: f32) {
        *self.master_volume.lock().unwrap() = volume;
        self.player.lock().unwrap().set_volume(volume);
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
            self.player.lock().unwrap().pause();
            *state = PlaybackState::Paused;
        }
    }

    pub fn resume(&self) {
        let mut state = self.state.lock().unwrap();
        if *state == PlaybackState::Paused {
            self.player.lock().unwrap().play();
            *state = PlaybackState::Playing;
        }
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        self.silence();
        *state = PlaybackState::Stopped;
    }

    /// Moves within the audible track. Does not wait for the disk.
    pub fn seek(&self, position: Duration) {
        self.current(|track| track.seek(position));
    }

    /// Position within the audible track (0 when nothing is playing).
    pub fn elapsed(&self) -> Duration {
        self.current(Handle::position).unwrap_or_default()
    }

    /// True once the queue has fully drained (track finished).
    pub fn is_finished(&self) -> bool {
        self.player.lock().unwrap().empty()
    }

    pub fn state(&self) -> PlaybackState {
        *self.state.lock().unwrap()
    }
}

/// Opens a file for playback. Going through
/// `File` tells the decoder the stream length, which seeking needs.
fn open_source(path: &Path) -> anyhow::Result<Box<dyn Source + Send>> {
    let mut file = File::open(path)
        .with_context(|| format!("failed to open audio file {}", path.display()))?;
    let failed = || format!("failed to decode audio file {}", path.display());
    Ok(if opus::is_opus(&mut file).with_context(failed)? {
        Box::new(OpusSource::new(file).with_context(failed)?)
    } else {
        Box::new(rodio::Decoder::try_from(file).with_context(failed)?)
    })
}

/// Opens the default output device, falling back to whatever configuration it
/// supports. cpal keeps two buffers of the requested size queued. Decoding
/// happens elsewhere, so they only have to cover scheduling delays, and small
/// ones keep pause, seek and volume responsive.
fn open_sink(
    health: &Arc<Health>,
) -> Result<rodio::stream::MixerDeviceSink, rodio::stream::DeviceSinkError> {
    use rodio::cpal::{BufferSize, Error, ErrorKind};
    use rodio::stream::DeviceSinkBuilder;

    let health = health.clone();
    let on_error = move |err: Error| match err.kind() {
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            health.lost.store(true, Ordering::Relaxed)
        }
        // cpal restarts the stream after these by itself.
        ErrorKind::Xrun => {
            health.underruns.fetch_add(1, Ordering::Relaxed);
        }
        _ => {}
    };
    let builder = DeviceSinkBuilder::from_default_device()?.with_error_callback(on_error);
    builder
        .with_buffer_size(BufferSize::Fixed(DEVICE_FRAMES))
        .open_sink_or_fallback()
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
    fn opus_and_other_files_open() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut source = open_source(&fixtures.join("tone.opus")).unwrap();
        assert_eq!(source.total_duration(), Some(Duration::from_secs(3)));
        assert!(source.any(|sample| sample.abs() > 0.01));
        assert!(open_source(&fixtures.join("tone.flac")).is_ok());
        assert!(open_source(&fixtures.join("cover.png")).is_err());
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

    /// Silent (volume 0), but needs a real device:
    /// `cargo test -p core real_device -- --ignored`
    #[test]
    #[ignore = "needs an audio device"]
    fn real_device_plays_seeks_skips_and_queues() {
        let dir = crate::db::TempDb::new().unwrap();
        let file = dir.dir().join("tone.wav");
        std::fs::write(&file, sine_wave_wav(44_100, 440.0, 20.0)).unwrap();
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));

        let engine = Engine::new().unwrap();
        engine.set_master_volume(0.0);
        engine.play_now(&file, 0.0).unwrap();
        wait(900);
        assert!(engine.elapsed() > Duration::from_millis(100));
        engine.seek(Duration::from_secs(10));
        wait(600);
        assert!(engine.elapsed() >= Duration::from_secs(10));
        engine.seek(Duration::from_secs(2));
        wait(600);
        let back = engine.elapsed();
        assert!(back >= Duration::from_secs(2) && back < Duration::from_secs(5));

        engine.play_path(&file, 0.0).unwrap();
        assert_eq!(engine.queued(), 2);
        let cut = std::time::Instant::now();
        engine.play_now(&file, 0.0).unwrap();
        assert!(
            cut.elapsed() < Duration::from_millis(100),
            "skipping must not block"
        );
        assert_eq!(engine.queued(), 1);
        wait(600);
        assert!(engine.elapsed() < Duration::from_secs(2));
        engine.check().unwrap();
        assert_eq!(engine.dropouts(), 0);
        engine.stop();
        assert_eq!((engine.queued(), engine.elapsed()), (0, Duration::ZERO));

        let opus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.opus");
        engine.play_now(&opus, 0.0).unwrap();
        engine.seek(Duration::from_secs(1));
        wait(700);
        let at = engine.elapsed();
        assert!(
            at > Duration::from_secs(1) && at < Duration::from_secs(3),
            "{at:?}"
        );
    }
}
