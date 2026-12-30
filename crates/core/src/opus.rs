//! Opus playback. Symphonia reads the Ogg container but cannot decode Opus,
//! so the packets go to libopus.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::num::NonZero;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use opusic_c::{Channels, Decoder, SampleRate};
use rodio::Source;
use rodio::source::SeekError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::default::formats::OggReader;

/// Opus is always decoded at this rate.
const RATE: u32 = 48_000;
/// The longest packet, 120 ms.
const MAX_PACKET_FRAMES: usize = 5760;
/// Decoded and thrown away before a seek target, so that the decoder settles.
/// The specification asks for at least 80 ms; pure tones need longer.
const PRE_ROLL: u64 = 24_000;

/// Whether this is an Ogg file with Opus in it, whatever its name says.
pub(crate) fn is_opus(file: &mut File) -> std::io::Result<bool> {
    let mut head = Vec::new();
    file.take(64).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    // The first page holds only this header, after the 27-byte page header and
    // a one-byte segment table.
    Ok(head.starts_with(b"OggS") && head.get(28..36) == Some(b"OpusHead"))
}

pub(crate) struct OpusSource {
    reader: OggReader,
    track: u32,
    decoder: Decoder,
    channels: usize,
    /// Timestamps of the first audible frame, of the first one that is only
    /// padding, and of the next one to play.
    start: u64,
    end: Option<u64>,
    next: u64,
    pcm: Vec<f32>,
    samples: VecDeque<f32>,
}

impl OpusSource {
    pub fn new(file: File) -> anyhow::Result<Self> {
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        // Symphonia's own trimming leaves the padding at the start in.
        let options = FormatOptions {
            enable_gapless: false,
            ..Default::default()
        };
        let reader = OggReader::try_new(stream, &options)?;
        let track = reader.default_track().context("no audio in the file")?;
        let params = &track.codec_params;
        let head = params.extra_data.as_deref().context("no Opus header")?;
        ensure!(head.len() >= 19, "the Opus header is too short");
        let channels = match head[9] {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            more => bail!("Opus with {more} channels is not supported"),
        };
        let pre_skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
        let gain = i16::from_le_bytes([head[16], head[17]]);
        let mut decoder = Decoder::new(channels, SampleRate::Hz48000)
            .map_err(|err| anyhow::anyhow!("libopus: {err:?}"))?;
        decoder
            .set_gain(gain.into())
            .map_err(|err| anyhow::anyhow!("libopus: {err:?}"))?;

        let mut padding = u64::from(params.padding.unwrap_or(0));
        // In a file of a single page, the padding is taken for a late start.
        if let Some(delay) = params.delay.map(u64::from)
            && delay != pre_skip
        {
            padding += delay;
        }
        let start = params.start_ts + pre_skip;
        let end = params.n_frames.map(|frames| {
            (params.start_ts + frames)
                .saturating_sub(padding)
                .max(start)
        });
        Ok(Self {
            track: track.id,
            reader,
            decoder,
            channels: channels as usize,
            start,
            end,
            next: start,
            pcm: vec![0.0; MAX_PACKET_FRAMES * channels as usize],
            samples: VecDeque::new(),
        })
    }

    /// Decodes until there is something to play. `None` at the end.
    fn refill(&mut self) -> Option<()> {
        while self.samples.is_empty() {
            if self.end.is_some_and(|end| self.next >= end) {
                return None;
            }
            let packet = self.reader.next_packet().ok()?;
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = self
                .decoder
                .decode_float_to_slice(packet.buf(), &mut self.pcm, false);
            let frames = decoded.unwrap_or_else(|_| {
                // Damaged: silence of the same length.
                let frames = (packet.dur() as usize).min(MAX_PACKET_FRAMES);
                self.pcm[..frames * self.channels].fill(0.0);
                frames
            }) as u64;
            let from = self.next.saturating_sub(packet.ts()).min(frames);
            let to = match self.end {
                Some(end) => end.saturating_sub(packet.ts()).min(frames),
                None => frames,
            };
            if from < to {
                let range = from as usize * self.channels..to as usize * self.channels;
                self.samples.extend(&self.pcm[range]);
                self.next = packet.ts() + to;
            }
        }
        Some(())
    }
}

impl Iterator for OpusSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.samples.is_empty() {
            self.refill()?;
        }
        self.samples.pop_front()
    }
}

impl Source for OpusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZero<u16> {
        NonZero::new(self.channels as u16).expect("one or two channels")
    }

    fn sample_rate(&self) -> NonZero<u32> {
        NonZero::new(RATE).expect("not zero")
    }

    fn total_duration(&self) -> Option<Duration> {
        let frames = self.end? - self.start;
        Some(Duration::from_secs_f64(frames as f64 / f64::from(RATE)))
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        let frames = (position.as_secs_f64() * f64::from(RATE)).round() as u64;
        let mut target = self.start.saturating_add(frames);
        if let Some(end) = self.end {
            target = target.min(end);
        }
        let first = self
            .reader
            .default_track()
            .map_or(0, |track| track.codec_params.start_ts);
        let to = SeekTo::TimeStamp {
            ts: target.saturating_sub(PRE_ROLL).max(first),
            track_id: self.track,
        };
        self.reader
            .seek(SeekMode::Accurate, to)
            .map_err(|err| SeekError::Other(Arc::new(err)))?;
        // Cannot fail for a valid decoder.
        let _ = self.decoder.reset();
        self.samples.clear();
        self.next = target;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Three seconds of stereo made by ffmpeg: 440 Hz left, 660 Hz right.
    fn tone() -> OpusSource {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.opus");
        let mut file = File::open(path).unwrap();
        assert!(is_opus(&mut file).unwrap());
        OpusSource::new(file).unwrap()
    }

    #[test]
    fn decodes_exactly_the_original_length() {
        let source = tone();
        assert_eq!(source.channels().get(), 2);
        assert_eq!(source.total_duration(), Some(Duration::from_secs(3)));
        let samples: Vec<f32> = source.collect();
        assert_eq!(samples.len(), 3 * 48_000 * 2);
        let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        assert!((0.1..1.0).contains(&peak), "peak {peak}");
        // Rising zero crossings per second give the pitch of each channel.
        for (channel, hertz) in [(0, 440), (1, 660)] {
            let wave: Vec<f32> = samples.iter().skip(channel).step_by(2).copied().collect();
            let middle = &wave[48_000..96_000];
            let crossings = middle.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
            assert!(crossings.count().abs_diff(hertz) <= 1);
        }
    }

    #[test]
    fn seeking_lands_on_the_exact_sample() {
        let all: Vec<f32> = tone().collect();
        let mut source = tone();
        for ms in [1500, 200, 0, 2900] {
            source.try_seek(Duration::from_millis(ms)).unwrap();
            let from = ms as usize * 48 * 2;
            let rest: Vec<f32> = source.by_ref().take(4000).collect();
            for (a, b) in rest.iter().zip(&all[from..]) {
                assert!((a - b).abs() < 0.01, "{a} and {b} at {ms} ms");
            }
        }
        source.try_seek(Duration::from_secs(60)).unwrap();
        assert_eq!(source.next(), None);
        source.try_seek(Duration::ZERO).unwrap();
        assert_eq!(source.count(), all.len());
    }

    #[test]
    fn other_files_are_not_opus() {
        let flac = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.flac");
        assert!(!is_opus(&mut File::open(flac).unwrap()).unwrap());
    }

    /// `OPUS_FILE=... cargo test -p core compare_with_ffmpeg -- --ignored`
    #[test]
    #[ignore = "needs a file and ffmpeg"]
    fn compare_with_ffmpeg() {
        let path = std::env::var("OPUS_FILE").unwrap();
        let output = std::process::Command::new("ffmpeg")
            // Its own decoder, which does not limit loud peaks like libopus
            // does for 16-bit output.
            .args(["-v", "error", "-c:a", "opus", "-i", &path])
            .args(["-map", "0:a", "-f", "f32le", "-"])
            .output()
            .unwrap();
        let expected: Vec<f32> = output
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let started = std::time::Instant::now();
        let source = OpusSource::new(File::open(&path).unwrap()).unwrap();
        println!("duration {:?}", source.total_duration());
        let ours: Vec<f32> = source.collect();
        println!("{} samples in {:?}", ours.len(), started.elapsed());
        assert_eq!(ours.len(), expected.len());
        let squares: f64 = ours
            .iter()
            .zip(&expected)
            .map(|(a, b)| f64::from(a - b).powi(2))
            .sum();
        let rms = (squares / ours.len() as f64).sqrt();
        println!("average difference {rms}");
        assert!(rms < 0.001);
    }
}
