//! Decodes a track ahead of playback on its own thread.
//!
//! The audio callback must never wait: not for the disk, a lock or the
//! decoder. So a thread per track reads, decodes and resamples into a
//! lock-free ring, and [`ReadAhead`], the end the callback pulls from, only
//! copies samples out of it.

use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::thread::Thread;
use std::time::Duration;

use rodio::Source;
use rodio::source::UniformSourceIterator;
use rtrb::{Consumer, Producer, RingBuffer};

/// Audio kept ready. Long enough to ride out a sleeping hard disk spinning up.
const BUFFERED: Duration = Duration::from_secs(10);
const CHUNK_FRAMES: usize = 1024;
/// Chunks to have ready before sound starts, also after a seek or dropout. The
/// callback takes several at once, so starting on the first would stutter.
const RESERVE: usize = 12;
/// How often the decoder looks for free space once the ring is full.
const REFILL: Duration = Duration::from_millis(200);

struct Chunk {
    /// Number of the seek this audio belongs to; others are stale.
    seek: u16,
    /// Position of the first frame in the track.
    start: u64,
    /// Interleaved samples. Empty marks the end of the track.
    samples: Vec<f32>,
}

/// A frame position together with the number of the seek it belongs to.
fn pack(seek: u16, frame: u64) -> u64 {
    (seek as u64) << 48 | (frame & ((1 << 48) - 1))
}

fn unpack(value: u64) -> (u16, u64) {
    ((value >> 48) as u16, value & ((1 << 48) - 1))
}

struct Shared {
    /// Latest seek request, packed.
    target: AtomicU64,
    /// What is audible now, packed.
    position: AtomicU64,
    /// One more than the number of the seek whose audio is decoded to the end.
    complete: AtomicU32,
    /// Amplitude factor, as the bits of an `f32`.
    gain: AtomicU32,
}

/// Controls a track from outside the audio thread.
pub(crate) struct Handle {
    shared: Arc<Shared>,
    decoder: Thread,
    rate: NonZero<u32>,
}

impl Handle {
    /// Returns at once; the decoder catches up in the background.
    pub fn seek(&self, to: Duration) {
        let (seek, _) = unpack(self.shared.target.load(Ordering::Acquire));
        let frame = (to.as_secs_f64() * self.rate.get() as f64) as u64;
        self.shared
            .target
            .store(pack(seek.wrapping_add(1), frame), Ordering::Release);
        self.decoder.unpark();
    }

    /// Takes effect within a chunk, however much is decoded already.
    pub fn set_gain(&self, gain: f32) {
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn position(&self) -> Duration {
        let target = unpack(self.shared.target.load(Ordering::Acquire));
        let position = unpack(self.shared.position.load(Ordering::Acquire));
        // Until audio from after the seek is heard, show where it will be.
        let (_, frame) = if position.0 == target.0 {
            position
        } else {
            target
        };
        Duration::from_secs_f64(frame as f64 / self.rate.get() as f64)
    }
}

/// The audio callback's end: a source that never blocks.
pub(crate) struct ReadAhead {
    chunks: Consumer<Chunk>,
    /// Used buffers go back to the decoder, so nothing is freed here.
    used: Producer<Vec<f32>>,
    shared: Arc<Shared>,
    starved: Arc<AtomicU32>,
    current: Vec<f32>,
    next: usize,
    /// Amplitude factor of the next sample, how much it changes per sample and
    /// where it is heading. Jumps would click.
    gain: f32,
    gain_step: f32,
    gain_target: f32,
    /// Samples of silence left to play because the ring was empty.
    silence: usize,
    /// Waiting for the reserve, so an empty ring is no new dropout.
    buffering: bool,
    seek: u16,
    ended: bool,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
}

/// Starts decoding `source`, converted to the given format, to be played with
/// `gain` as the amplitude factor. Dropouts caused by
/// the decoder falling behind are counted in `starved`.
pub(crate) fn spawn(
    source: impl Source + Send + 'static,
    gain: f32,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
    starved: Arc<AtomicU32>,
) -> std::io::Result<(ReadAhead, Handle)> {
    let frames = BUFFERED.as_secs() as usize * rate.get() as usize;
    let capacity = frames.div_ceil(CHUNK_FRAMES);
    let (chunks_in, chunks) = RingBuffer::new(capacity);
    let (used, used_out) = RingBuffer::new(capacity + 1);
    let shared = Arc::new(Shared {
        target: AtomicU64::new(0),
        position: AtomicU64::new(0),
        complete: AtomicU32::new(0),
        gain: AtomicU32::new(gain.to_bits()),
    });
    let decoder_shared = shared.clone();
    let thread = std::thread::Builder::new()
        .name("decoder".into())
        .spawn(move || {
            let source = UniformSourceIterator::new(Steady(source), channels, rate);
            decode(source, chunks_in, used_out, &decoder_shared);
        })?;
    let handle = Handle {
        shared: shared.clone(),
        decoder: thread.thread().clone(),
        rate,
    };
    let source = ReadAhead {
        chunks,
        used,
        shared,
        starved,
        current: Vec::new(),
        next: 0,
        gain,
        gain_step: 0.0,
        gain_target: gain,
        silence: 0,
        buffering: true,
        seek: 0,
        ended: false,
        channels,
        rate,
    };
    Ok((source, handle))
}

/// Runs until the audio side is dropped.
fn decode(
    mut source: impl Source,
    mut chunks: Producer<Chunk>,
    mut used: Consumer<Vec<f32>>,
    shared: &Shared,
) {
    let channels = source.channels().get() as usize;
    let rate = source.sample_rate().get() as f64;
    let (mut seek, mut frame, mut ended) = (0, 0, false);
    // Nothing from after the latest seek delivered yet: hurry.
    let mut urgent = true;
    while !chunks.is_abandoned() {
        let target = unpack(shared.target.load(Ordering::Acquire));
        if target.0 != seek {
            seek = target.0;
            match source.try_seek(Duration::from_secs_f64(target.1 as f64 / rate)) {
                Ok(()) => frame = target.1,
                Err(err) => eprintln!("audio: failed to seek: {err}"),
            }
            (ended, urgent) = (false, true);
        }
        if ended || chunks.is_full() {
            // `seek` wakes this early. After one, the ring stays full until
            // the callback has thrown the stale audio away.
            std::thread::park_timeout(if urgent && !ended {
                Duration::from_millis(5)
            } else {
                REFILL
            });
            continue;
        }
        let mut samples = used.pop().unwrap_or_default();
        samples.clear();
        samples.extend(source.by_ref().take(CHUNK_FRAMES * channels));
        samples.truncate(samples.len() / channels * channels);
        ended = samples.is_empty();
        let start = frame;
        frame += (samples.len() / channels) as u64;
        let _ = chunks.push(Chunk {
            seek,
            start,
            samples,
        });
        if ended {
            shared.complete.store(seek as u32 + 1, Ordering::Release);
        }
        urgent = false;
    }
}

impl ReadAhead {
    /// Gets the next chunk, or silence if there is none yet.
    fn refill(&mut self) {
        let (seek, _) = unpack(self.shared.target.load(Ordering::Acquire));
        if seek != self.seek {
            self.seek = seek;
            self.buffering = true;
        }
        // Throw away audio from before the seek.
        while self.chunks.peek().is_ok_and(|chunk| chunk.seek != seek) {
            if let Ok(stale) = self.chunks.pop() {
                let _ = self.used.push(stale.samples);
            }
        }
        // Read before looking at the ring, so the last chunks are not missed.
        let crashed = self.chunks.is_abandoned();
        let all_there = crashed || self.shared.complete.load(Ordering::Acquire) == seek as u32 + 1;
        if self.buffering && self.chunks.slots() < RESERVE && !all_there {
            return self.wait();
        }
        let Ok(chunk) = self.chunks.pop() else {
            if crashed {
                self.ended = true;
                return;
            }
            if !self.buffering {
                self.starved.fetch_add(1, Ordering::Relaxed);
                self.buffering = true;
            }
            return self.wait();
        };
        self.shared
            .position
            .store(pack(seek, chunk.start), Ordering::Release);
        self.ended = chunk.samples.is_empty();
        self.buffering = false;
        self.next = 0;
        let _ = self
            .used
            .push(std::mem::replace(&mut self.current, chunk.samples));
        self.gain = self.gain_target;
        self.gain_target = f32::from_bits(self.shared.gain.load(Ordering::Relaxed));
        self.gain_step = (self.gain_target - self.gain) / self.current.len().max(1) as f32;
    }

    fn wait(&mut self) {
        self.silence = 64 * self.channels.get() as usize;
    }
}

impl Iterator for ReadAhead {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        loop {
            if self.silence > 0 {
                self.silence -= 1;
                return Some(0.0);
            }
            if let Some(sample) = self.current.get(self.next) {
                self.next += 1;
                let sample = *sample * self.gain;
                self.gain += self.gain_step;
                return Some(sample);
            }
            if self.ended {
                return None;
            }
            self.refill();
        }
    }
}

impl Source for ReadAhead {
    fn current_span_len(&self) -> Option<usize> {
        // Every track has the device's format, so it never changes.
        if self.ended && self.next >= self.current.len() {
            Some(0)
        } else {
            None
        }
    }
    fn channels(&self) -> NonZero<u16> {
        self.channels
    }
    fn sample_rate(&self) -> NonZero<u32> {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Reports one endless span. Rodio restarts its resampler for every span, and
/// decoders start one per packet.
struct Steady<S>(S);

impl<S: Source> Iterator for Steady<S> {
    type Item = f32;
    #[inline]
    fn next(&mut self) -> Option<f32> {
        self.0.next()
    }
}

impl<S: Source> Source for Steady<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZero<u16> {
        self.0.channels()
    }
    fn sample_rate(&self) -> NonZero<u32> {
        self.0.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.0.total_duration()
    }
    fn try_seek(&mut self, to: Duration) -> Result<(), rodio::source::SeekError> {
        self.0.try_seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const RATE: NonZero<u32> = NonZero::new(48_000).unwrap();
    const MONO: NonZero<u16> = NonZero::new(1).unwrap();

    /// Counts frames, starting at 1, so each sample tells its position.
    struct Counter {
        frame: u64,
        end: u64,
        /// Blocks for a while when it gets here, like a slow disk.
        stall: Option<(u64, Duration)>,
    }

    impl Iterator for Counter {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            if let Some((_, time)) = self.stall.take_if(|(at, _)| *at == self.frame) {
                std::thread::sleep(time);
            }
            self.frame += 1;
            (self.frame <= self.end).then_some(self.frame as f32)
        }
    }

    impl Source for Counter {
        fn current_span_len(&self) -> Option<usize> {
            Some(4096)
        }
        fn channels(&self) -> NonZero<u16> {
            MONO
        }
        fn sample_rate(&self) -> NonZero<u32> {
            RATE
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
        fn try_seek(&mut self, to: Duration) -> Result<(), rodio::source::SeekError> {
            self.frame = (to.as_secs_f64() * RATE.get() as f64).round() as u64;
            Ok(())
        }
    }

    fn start(seconds: u64, stall: Option<(u64, Duration)>) -> (ReadAhead, Handle, Arc<AtomicU32>) {
        let starved = Arc::new(AtomicU32::new(0));
        let counter = Counter {
            frame: 0,
            end: seconds * RATE.get() as u64,
            stall,
        };
        let (source, handle) = spawn(counter, 1.0, MONO, RATE, starved.clone()).unwrap();
        (source, handle, starved)
    }

    /// Next real sample, waiting while the decoder has nothing.
    fn heard(source: &mut ReadAhead) -> f32 {
        loop {
            match source.next() {
                Some(0.0) => std::thread::sleep(Duration::from_micros(50)),
                Some(sample) => return sample,
                None => panic!("ended"),
            }
        }
    }

    #[test]
    fn plays_every_sample_once_then_ends() {
        let (mut source, _handle, _) = start(12, None);
        for expected in 1..=12 * 48_000 {
            assert_eq!(heard(&mut source), expected as f32);
        }
        assert!(source.by_ref().all(|sample| sample == 0.0));
        assert_eq!(source.current_span_len(), Some(0));
    }

    #[test]
    fn a_new_gain_is_heard_at_once_and_without_a_jump() {
        let (mut source, handle, _) = start(4, None);
        assert_eq!(heard(&mut source), 1.0);
        std::thread::sleep(Duration::from_millis(300)); // All of it is decoded.
        handle.set_gain(0.5);
        let mut before = 1.0;
        for frame in 2..=3 * CHUNK_FRAMES {
            let gain = heard(&mut source) / frame as f32;
            assert!((before - gain).abs() < 0.001, "{before} to {gain}");
            before = gain;
        }
        assert!((before - 0.5).abs() < 0.0001);
    }

    #[test]
    fn a_stalled_disk_gives_silence_without_blocking_or_losing_audio() {
        let stall = Duration::from_millis(400);
        let (mut source, handle, starved) = start(3, Some((48_000, stall)));
        let (mut expected, mut worst) = (1.0, Duration::ZERO);
        while expected < 60_000.0 {
            let asked = Instant::now();
            let sample = source.next().unwrap();
            worst = worst.max(asked.elapsed());
            if sample == 0.0 {
                std::thread::sleep(Duration::from_micros(50));
            } else {
                assert_eq!(sample, expected);
                expected += 1.0;
            }
        }
        assert!(worst < stall / 4, "blocked for {worst:?}");
        assert!(starved.load(Ordering::Relaxed) >= 1);
        // Silence does not count as progress.
        assert!(handle.position() <= Duration::from_secs_f64(60_000.0 / 48_000.0));
    }

    #[test]
    fn sound_starts_only_with_a_reserve() {
        // The disk is slow right after the first chunk.
        let stall = Duration::from_millis(100);
        let (mut source, _handle, starved) = start(3, Some((1500, stall)));
        assert_eq!(heard(&mut source), 1.0);
        // As much as the callback asks for at once, without a pause.
        for expected in 2..=2 * 4096 {
            assert_eq!(source.next(), Some(expected as f32));
        }
        assert_eq!(starved.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_full_buffer_hides_the_stall() {
        // Stalls 9 s in, while the start is still playing.
        let (mut source, _handle, starved) = start(12, Some((9 * 48_000, REFILL)));
        assert_eq!(heard(&mut source), 1.0);
        std::thread::sleep(Duration::from_secs(1));
        for expected in 2..=8 * 48_000 {
            assert_eq!(source.next(), Some(expected as f32));
        }
        assert_eq!(starved.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn seeking_drops_buffered_audio_and_works_after_the_end_is_decoded() {
        // Shorter than the buffer, so all of it is decoded straight away.
        let (mut source, handle, starved) = start(4, None);
        assert_eq!(heard(&mut source), 1.0);
        std::thread::sleep(Duration::from_millis(300));
        for (seconds, frame) in [(3, 144_001.0), (1, 48_001.0)] {
            handle.seek(Duration::from_secs(seconds));
            assert_eq!(handle.position(), Duration::from_secs(seconds));
            // The chunk already being played is finished first.
            let after = loop {
                let sample = heard(&mut source);
                if sample >= 48_001.0 && (sample - frame).abs() < 1.0 {
                    break sample;
                }
            };
            assert_eq!(after, frame);
            assert_eq!(handle.position(), Duration::from_secs(seconds));
        }
        assert_eq!(starved.load(Ordering::Relaxed), 0, "a seek is no dropout");
    }
}
