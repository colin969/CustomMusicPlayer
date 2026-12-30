//! Transport logic: connects the queue (what plays next) to an audio output.
//! Has no UI and can run on a fake [`Output`], so it is testable in silence.

use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use crate::engine::{Engine, PlaybackState};
use crate::query::TrackRow;
use crate::queue::{PlaybackQueue, RepeatMode, SplitMix64};

/// With gapless on, the next track is queued this long before the end.
const PRELOAD: Duration = Duration::from_secs(3);

/// What the player needs from an audio device. [`Engine`] is the real one.
pub trait Output {
    /// Drops whatever is playing or queued and starts this file.
    fn play_now(&self, path: &Path, gain_db: f64) -> anyhow::Result<()>;
    /// Queues this file to start when the current one ends.
    fn enqueue(&self, path: &Path, gain_db: f64) -> anyhow::Result<()>;
    /// Files playing or waiting to play.
    fn queued(&self) -> usize;
    fn pause(&self);
    fn resume(&self);
    fn stop(&self);
    fn seek(&self, position: Duration);
    fn elapsed(&self) -> Duration;
    fn set_volume(&self, volume: f32);
    /// Fails once the device is gone, after which a new output is needed.
    fn check(&self) -> anyhow::Result<()>;
}

impl Output for Engine {
    fn play_now(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        Engine::play_now(self, path, gain_db)
    }
    fn enqueue(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        self.play_path(path, gain_db)
    }
    fn queued(&self) -> usize {
        Engine::queued(self)
    }
    fn pause(&self) {
        Engine::pause(self)
    }
    fn resume(&self) {
        Engine::resume(self)
    }
    fn stop(&self) {
        Engine::stop(self)
    }
    fn seek(&self, position: Duration) {
        Engine::seek(self, position)
    }
    fn elapsed(&self) -> Duration {
        Engine::elapsed(self)
    }
    fn set_volume(&self, volume: f32) {
        self.set_master_volume(volume)
    }
    fn check(&self) -> anyhow::Result<()> {
        Engine::check(self)
    }
}

pub type OpenOutput = Box<dyn Fn() -> anyhow::Result<Box<dyn Output>>>;

pub struct Player {
    open: OpenOutput,
    /// Opened on first play, so the app starts without an audio device.
    output: Option<Box<dyn Output>>,
    /// The tracks playback draws from: the current filter's result.
    pool: Rc<Vec<TrackRow>>,
    queue: PlaybackQueue,
    current: Option<TrackRow>,
    /// Already handed to the output to follow `current` without a gap.
    preloaded: Option<TrackRow>,
    /// `current` is not in the queue (the filter changed under it), so the
    /// next track is the queue's first rather than its second.
    detached: bool,
    state: PlaybackState,
    /// Where `current` starts once there is an output, after a restart.
    start_at: Duration,
    shuffle: bool,
    gapless: bool,
    volume: f32,
    rng: SplitMix64,
    error: Option<String>,
}

impl Player {
    pub fn new(open: OpenOutput, seed: u64) -> Self {
        Self {
            open,
            output: None,
            pool: Rc::new(Vec::new()),
            queue: PlaybackQueue::new(Vec::new()),
            current: None,
            preloaded: None,
            detached: false,
            state: PlaybackState::Stopped,
            start_at: Duration::ZERO,
            shuffle: false,
            gapless: true,
            volume: 1.0,
            rng: SplitMix64::new(seed),
            error: None,
        }
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn current(&self) -> Option<&TrackRow> {
        self.current.as_ref()
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }
    pub fn repeat(&self) -> RepeatMode {
        self.queue.repeat()
    }
    /// Volume slider position, 0 to 1.
    pub fn volume(&self) -> f32 {
        self.volume
    }
    /// The volume as decibels below full, `-inf` when silent.
    pub fn volume_db(&self) -> f32 {
        20.0 * amplitude(self.volume).log10()
    }
    /// The most recent playback problem; cleared by reading it.
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn elapsed(&self) -> Duration {
        match (&self.output, self.state) {
            (Some(output), PlaybackState::Playing | PlaybackState::Paused) => output.elapsed(),
            (None, PlaybackState::Paused) => self.start_at,
            _ => Duration::ZERO,
        }
    }

    /// Length of the current track, zero if unknown.
    pub fn duration(&self) -> Duration {
        duration_of(self.current.as_ref())
    }

    /// Replaces the tracks playback draws from. The current track plays on.
    pub fn set_pool(&mut self, pool: Rc<Vec<TrackRow>>) {
        // Its tags may have been edited.
        if let Some(current) = &mut self.current
            && let Some(track) = pool.iter().find(|track| track.id == current.id)
        {
            *current = track.clone();
        }
        self.pool = pool;
        self.rebuild_queue();
    }

    /// Like [`Self::set_pool`], for the same view after the library changed: a
    /// shuffled order stays, and new tracks are mixed in after the cursor.
    pub fn update_pool(&mut self, pool: Rc<Vec<TrackRow>>) {
        if !self.shuffle {
            return self.set_pool(pool);
        }
        let old = self.queue.clone();
        self.set_pool(pool);
        let ids: HashSet<i64> = self.pool.iter().map(|track| track.id).collect();
        let known: HashSet<i64> = old.order().iter().copied().collect();
        let cursor = old.cursor().unwrap_or(0);
        let kept = |id: &&i64| ids.contains(id);
        let before = old.order().iter().take(cursor).filter(kept).count();
        let mut order: Vec<i64> = old.order().iter().filter(kept).copied().collect();
        let at_cursor = old.current().filter(|id| ids.contains(id));
        let first = before + usize::from(at_cursor.is_some());
        for track in self.pool.iter().filter(|track| !known.contains(&track.id)) {
            let ix = first + self.rng.below(order.len() - first + 1);
            order.insert(ix, track.id);
        }
        let next = order.get(before).copied();
        self.set_order(order);
        if let Some(id) = next {
            self.queue.select(id);
        }
        // With a preloaded track the cursor is already on that one.
        self.detached = match (&self.current, &self.preloaded) {
            (Some(current), None) => self.queue.current() != Some(current.id),
            _ => false,
        };
    }

    fn set_order(&mut self, order: Vec<i64>) {
        let repeat = self.queue.repeat();
        self.queue = PlaybackQueue::new(order);
        self.queue.set_repeat(repeat);
    }

    /// The play order, empty when stopped.
    pub fn queue(&self) -> &[i64] {
        match self.state {
            PlaybackState::Stopped => &[],
            _ => self.queue.order(),
        }
    }

    /// Goes back to where an earlier run was: `current` is paused at its start.
    /// The audio device is only opened when it plays.
    pub fn restore(&mut self, pool: Rc<Vec<TrackRow>>, order: Vec<i64>, current: TrackRow) {
        self.stop();
        self.pool = pool;
        self.set_order(order);
        self.detached = !self.queue.select(current.id);
        self.current = Some(current);
        self.state = PlaybackState::Paused;
    }

    /// The tracks playback draws from.
    pub fn pool(&self) -> &[TrackRow] {
        &self.pool
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle != shuffle {
            self.shuffle = shuffle;
            self.rebuild_queue();
        }
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.queue.set_repeat(mode);
    }

    pub fn set_gapless(&mut self, gapless: bool) {
        self.gapless = gapless;
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(output) = &self.output {
            output.set_volume(amplitude(self.volume));
        }
    }

    /// Starts the given pool track.
    pub fn play_track(&mut self, track_id: i64) {
        let Some(track) = self.pool.iter().find(|t| t.id == track_id).cloned() else {
            return;
        };
        self.current = Some(track.clone());
        self.rebuild_queue();
        if let Err(err) = self.start(track) {
            self.fail(err);
            self.stop();
        }
    }

    /// Play/pause button. When stopped, starts `preferred` or the first track.
    pub fn toggle(&mut self, preferred: Option<i64>) {
        match self.state {
            PlaybackState::Playing => self.pause(),
            PlaybackState::Paused => self.play(preferred),
            PlaybackState::Stopped => self.play(preferred),
        }
    }

    pub fn play(&mut self, preferred: Option<i64>) {
        match self.state {
            PlaybackState::Playing => {}
            PlaybackState::Paused => {
                if let Some(output) = &self.output {
                    output.resume();
                    self.state = PlaybackState::Playing;
                } else if let Some(track) = self.current.clone() {
                    let (id, position) = (track.id, self.start_at);
                    self.start_or_skip(track);
                    if !position.is_zero() && self.current.as_ref().is_some_and(|t| t.id == id) {
                        self.seek(position);
                    }
                }
            }
            PlaybackState::Stopped => {
                let id = preferred
                    .filter(|id| self.pool.iter().any(|t| t.id == *id))
                    .or_else(|| {
                        // With shuffle on this is a random track.
                        self.current = None;
                        self.rebuild_queue();
                        self.queue.current()
                    });
                if let Some(id) = id {
                    self.play_track(id);
                }
            }
        }
    }

    pub fn pause(&mut self) {
        if self.state == PlaybackState::Playing
            && let Some(output) = &self.output
        {
            output.pause();
            self.state = PlaybackState::Paused;
        }
    }

    pub fn stop(&mut self) {
        if let Some(output) = &self.output {
            output.stop();
        }
        self.preloaded = None;
        self.current = None;
        self.start_at = Duration::ZERO;
        self.state = PlaybackState::Stopped;
    }

    pub fn seek(&mut self, position: Duration) {
        if self.state == PlaybackState::Stopped {
            return;
        }
        if let Some(output) = &self.output {
            output.seek(position);
        } else {
            self.start_at = position;
        }
    }

    /// Next button: moves on even with repeat-one.
    pub fn next(&mut self) {
        if self.state == PlaybackState::Stopped {
            return;
        }
        if let Some(track) = self.preloaded.take() {
            self.start_or_skip(track);
            return;
        }
        let mode = self.queue.repeat();
        if mode == RepeatMode::One {
            self.queue.set_repeat(RepeatMode::All);
        }
        let track = self.advance();
        self.queue.set_repeat(mode);
        match track {
            Some(track) => self.start_or_skip(track),
            None => self.stop(),
        }
    }

    /// Previous button; restarts the track when there is none before it.
    pub fn previous(&mut self) {
        if self.state == PlaybackState::Stopped {
            return;
        }
        self.unload_next();
        let mode = self.queue.repeat();
        if mode == RepeatMode::One {
            self.queue.set_repeat(RepeatMode::All);
        }
        let previous = if self.detached {
            None
        } else {
            self.queue.prev()
        };
        self.queue.set_repeat(mode);
        if let Some(track) = previous
            .and_then(|id| self.track(id))
            .or(self.current.clone())
        {
            self.start_or_skip(track);
        }
    }

    /// Call regularly: moves to the next track when one ends and preloads for
    /// gapless playback.
    pub fn tick(&mut self) {
        if self.state != PlaybackState::Playing {
            return;
        }
        let Some(output) = &self.output else { return };
        if let Err(err) = output.check() {
            self.recover(err);
            return;
        }
        let queued = output.queued();
        if queued <= 1
            && let Some(track) = self.preloaded.take()
        {
            self.detached = !self.queue.select(track.id);
            self.current = Some(track);
            return;
        }
        if queued == 0 {
            match self.advance() {
                Some(track) => self.start_or_skip(track),
                None => self.stop(),
            }
            return;
        }
        let duration = self.duration();
        if self.gapless
            && self.preloaded.is_none()
            && !duration.is_zero()
            && output.elapsed() + PRELOAD >= duration
        {
            self.preload();
        }
    }

    /// Opens the audio device again and carries on where playback was.
    fn recover(&mut self, err: anyhow::Error) {
        let position = self.elapsed();
        self.fail(err);
        self.output = None;
        self.unload_next();
        let Some(track) = self.current.clone() else {
            return;
        };
        match self.start(track) {
            Ok(()) => self.seek(position),
            Err(err) => {
                self.fail(err);
                self.stop();
            }
        }
    }

    /// Forgets the preloaded track, which had moved the cursor one ahead.
    fn unload_next(&mut self) {
        if self.preloaded.take().is_some()
            && let Some(current) = &self.current
        {
            self.detached = !self.queue.select(current.id);
        }
    }

    fn preload(&mut self) {
        let before = self.queue.clone();
        let detached = self.detached;
        let Some(track) = self.advance() else { return };
        let Some(output) = &self.output else { return };
        match output.enqueue(Path::new(&track.path), track.gain_db) {
            Ok(()) => self.preloaded = Some(track),
            Err(_) => {
                // Leave it to the normal end-of-track path to report and skip.
                self.queue = before;
                self.detached = detached;
            }
        }
    }

    fn track(&self, id: i64) -> Option<TrackRow> {
        self.pool.iter().find(|t| t.id == id).cloned()
    }

    fn advance(&mut self) -> Option<TrackRow> {
        let id = if std::mem::take(&mut self.detached) {
            self.queue.current()
        } else {
            self.queue.next()
        };
        self.track(id?)
    }

    fn start(&mut self, track: TrackRow) -> anyhow::Result<()> {
        if self.output.is_none() {
            let output = (self.open)()?;
            output.set_volume(amplitude(self.volume));
            self.output = Some(output);
        }
        let output = self.output.as_ref().expect("output was just opened");
        self.preloaded = None;
        output.play_now(Path::new(&track.path), track.gain_db)?;
        self.current = Some(track);
        self.start_at = Duration::ZERO;
        self.state = PlaybackState::Playing;
        Ok(())
    }

    /// Starts `track`, moving on past files that cannot be played.
    fn start_or_skip(&mut self, mut track: TrackRow) {
        for _ in 0..self.queue.len().max(1) {
            match self.start(track) {
                Ok(()) => return,
                Err(err) => self.fail(err),
            }
            match self.queue.next().and_then(|id| self.track(id)) {
                Some(next) => track = next,
                None => break,
            }
        }
        self.stop();
    }

    fn fail(&mut self, err: anyhow::Error) {
        self.error = Some(format!("{err:#}"));
    }

    /// Rebuilds the play order from the pool, keeping the current track as the
    /// position in it. When shuffling, the current track comes first so every
    /// other track is still ahead.
    fn rebuild_queue(&mut self) {
        let mut ids: Vec<i64> = self.pool.iter().map(|t| t.id).collect();
        let current = self.current.as_ref().map(|t| t.id);
        if self.shuffle {
            for i in (1..ids.len()).rev() {
                ids.swap(i, self.rng.below(i + 1));
            }
            if let Some(ix) = ids.iter().position(|id| Some(*id) == current) {
                ids.swap(0, ix);
            }
        }
        self.set_order(ids);
        self.detached = current.is_some_and(|id| !self.queue.select(id));
    }
}

fn duration_of(track: Option<&TrackRow>) -> Duration {
    let ms = track.and_then(|t| t.duration_ms).unwrap_or(0).max(0);
    Duration::from_millis(ms as u64)
}

/// Slider position to amplitude. Squared, because loudness is not linear.
fn amplitude(volume: f32) -> f32 {
    volume * volume
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        /// Paths playing or queued, first one audible.
        files: RefCell<Vec<String>>,
        elapsed: Cell<Duration>,
        volume: Cell<f32>,
        lost: Cell<bool>,
    }

    impl Fake {
        fn finish_track(&self) {
            self.files.borrow_mut().remove(0);
            self.elapsed.set(Duration::ZERO);
        }
        fn files(&self) -> Vec<String> {
            self.files.borrow().clone()
        }
    }

    impl Output for Rc<Fake> {
        fn play_now(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
            let backup = self.files.take();
            self.enqueue(path, gain_db).inspect_err(|_| {
                self.files.replace(backup);
            })?;
            self.elapsed.set(Duration::ZERO);
            Ok(())
        }
        fn enqueue(&self, path: &Path, _: f64) -> anyhow::Result<()> {
            let path = path.to_str().unwrap().to_string();
            anyhow::ensure!(!path.starts_with("bad"), "cannot play {path}");
            self.files.borrow_mut().push(path);
            Ok(())
        }
        fn queued(&self) -> usize {
            self.files.borrow().len()
        }
        fn pause(&self) {}
        fn resume(&self) {}
        fn stop(&self) {
            self.files.take();
        }
        fn seek(&self, position: Duration) {
            self.elapsed.set(position);
        }
        fn elapsed(&self) -> Duration {
            self.elapsed.get()
        }
        fn set_volume(&self, volume: f32) {
            self.volume.set(volume);
        }
        fn check(&self) -> anyhow::Result<()> {
            anyhow::ensure!(!self.lost.take(), "disconnected");
            Ok(())
        }
    }

    fn tracks(paths: &[&str]) -> Rc<Vec<TrackRow>> {
        Rc::new(
            paths
                .iter()
                .map(|path| TrackRow {
                    id: id(path),
                    path: path.to_string(),
                    title: path.to_string(),
                    duration_ms: Some(60_000),
                    ..TrackRow::default()
                })
                .collect(),
        )
    }

    fn id(path: &str) -> i64 {
        path.bytes().last().unwrap() as i64 * 100
    }

    fn player(paths: &[&str]) -> (Player, Rc<Fake>) {
        let fake = Rc::new(Fake::default());
        let output = fake.clone();
        let mut player = Player::new(Box::new(move || Ok(Box::new(output.clone()))), 7);
        player.set_pool(tracks(paths));
        (player, fake)
    }

    fn now(player: &Player) -> Option<&str> {
        player.current().map(|t| t.path.as_str())
    }

    #[test]
    fn a_lost_device_is_reopened_at_the_same_position() {
        let (mut player, out) = player(&["a", "b"]);
        player.play_track(id("a"));
        out.elapsed.set(Duration::from_secs(58));
        player.tick(); // Preloads b.
        assert_eq!(out.files(), ["a", "b"]);
        out.lost.set(true);
        player.tick();
        assert_eq!((now(&player), out.files()), (Some("a"), vec!["a".into()]));
        assert_eq!(player.elapsed(), Duration::from_secs(58));
        assert!(player.take_error().unwrap().contains("disconnected"));
        player.next();
        assert_eq!(now(&player), Some("b"));
    }

    #[test]
    fn a_restored_track_waits_at_its_start_and_the_order_goes_on() {
        let (mut p, out) = player(&["a", "b", "c", "d"]);
        p.set_shuffle(true);
        let pool = tracks(&["a", "b", "c", "d"]);
        let order: Vec<i64> = ["c", "a", "d", "b"].map(id).to_vec();
        p.restore(pool.clone(), order.clone(), pool[0].clone());
        assert_eq!((now(&p), p.state()), (Some("a"), PlaybackState::Paused));
        assert_eq!(p.elapsed(), Duration::ZERO);
        assert!(out.files().is_empty(), "nothing is loaded yet");
        assert_eq!(p.queue(), order);

        // Seeking before the first play counts.
        p.seek(Duration::from_secs(20));
        assert_eq!(p.elapsed(), Duration::from_secs(20));
        p.toggle(None);
        assert_eq!((now(&p), p.state()), (Some("a"), PlaybackState::Playing));
        assert_eq!(p.elapsed(), Duration::from_secs(20));
        p.next();
        assert_eq!((now(&p), p.elapsed()), (Some("d"), Duration::ZERO));
        p.next();
        assert_eq!(now(&p), Some("b"));
        p.next();
        assert_eq!(p.state(), PlaybackState::Stopped);
        assert!(p.queue().is_empty());
    }

    #[test]
    fn a_shuffled_order_survives_library_changes() {
        let (mut p, _) = player(&["a", "b", "c", "d"]);
        p.set_shuffle(true);
        let pool = tracks(&["a", "b", "c", "d"]);
        let order: Vec<i64> = ["c", "a", "d", "b"].map(id).to_vec();
        p.restore(pool.clone(), order.clone(), pool[0].clone());
        p.update_pool(pool);
        assert_eq!(p.queue(), order);
        // New ones come later, removed ones go.
        p.update_pool(tracks(&["a", "b", "c", "e", "f"]));
        let queue = p.queue().to_vec();
        assert_eq!(queue[..2], [id("c"), id("a")]);
        let rest: HashSet<i64> = queue[2..].iter().copied().collect();
        assert_eq!(rest, ["b", "e", "f"].map(id).into());
        // The current one is gone: it plays on and the rest follows.
        let after = queue[2];
        p.update_pool(tracks(&["b", "c", "e", "f"]));
        assert_eq!(now(&p), Some("a"));
        p.next();
        assert_eq!(p.current().unwrap().id, after);
    }

    #[test]
    fn volume_in_decibels() {
        let (mut player, _) = player(&["a"]);
        assert_eq!(player.volume_db(), 0.0);
        player.set_volume(0.5);
        assert!((player.volume_db() + 12.04).abs() < 0.01);
        player.set_volume(0.0);
        assert_eq!(player.volume_db(), f32::NEG_INFINITY);
    }

    #[test]
    fn skipping_replaces_the_current_track_instead_of_queueing() {
        let (mut p, out) = player(&["a", "b", "c"]);
        p.play_track(id("a"));
        p.next();
        assert_eq!(out.files(), ["b"]);
        p.previous();
        assert_eq!(out.files(), ["a"]);
        p.previous();
        assert_eq!(now(&p), Some("a"), "first track restarts");
    }

    #[test]
    fn preloads_near_the_end_and_switches_without_a_gap() {
        let (mut p, out) = player(&["a", "b", "c"]);
        p.play_track(id("a"));
        p.tick();
        assert_eq!(out.files(), ["a"]);
        p.seek(Duration::from_secs(58));
        p.tick();
        p.tick();
        assert_eq!(out.files(), ["a", "b"]);
        assert_eq!(now(&p), Some("a"));
        out.finish_track();
        p.tick();
        assert_eq!((now(&p), out.files().len()), (Some("b"), 1));

        // Skipping or going back while the next track is preloaded.
        p.seek(Duration::from_secs(58));
        p.tick();
        p.next();
        assert_eq!(out.files(), ["c"]);
        p.previous();
        p.seek(Duration::from_secs(58));
        p.tick();
        assert_eq!(out.files(), ["b", "c"]);
        p.previous();
        assert_eq!(out.files(), ["a"]);
    }

    #[test]
    fn without_gapless_the_next_track_starts_after_the_end() {
        let (mut p, out) = player(&["a", "b"]);
        p.set_gapless(false);
        p.play_track(id("a"));
        p.seek(Duration::from_secs(59));
        p.tick();
        assert_eq!(out.files(), ["a"]);
        out.finish_track();
        p.tick();
        assert_eq!(out.files(), ["b"]);
        out.finish_track();
        p.tick();
        assert_eq!((p.state(), now(&p)), (PlaybackState::Stopped, None));
    }

    #[test]
    fn repeat_one_repeats_on_its_own_but_next_moves_on() {
        let (mut p, out) = player(&["a", "b"]);
        p.set_repeat(RepeatMode::One);
        p.play_track(id("a"));
        out.finish_track();
        p.tick();
        assert_eq!(now(&p), Some("a"));
        p.next();
        assert_eq!((now(&p), p.repeat()), (Some("b"), RepeatMode::One));
    }

    #[test]
    fn unplayable_files_are_skipped_and_reported() {
        let (mut p, _) = player(&["a", "bad1", "bad2", "c"]);
        p.play_track(id("a"));
        p.next();
        assert_eq!(now(&p), Some("c"));
        assert!(p.take_error().unwrap().contains("cannot play"));

        let (mut p, _) = player(&["bad1", "bad2"]);
        p.set_repeat(RepeatMode::All);
        p.play(None);
        assert_eq!(p.state(), PlaybackState::Stopped);
    }

    #[test]
    fn changing_the_filter_keeps_playing_then_draws_from_the_new_pool() {
        let (mut p, out) = player(&["a", "b", "c"]);
        p.play_track(id("b"));
        p.set_pool(tracks(&["x", "y"]));
        assert_eq!(out.files(), ["b"]);
        p.next();
        assert_eq!(now(&p), Some("x"));
        p.next();
        assert_eq!(now(&p), Some("y"));
    }

    #[test]
    fn shuffle_plays_every_track_once() {
        let names = ["a", "b", "c", "d", "e", "f"];
        let (mut p, _) = player(&names);
        p.set_shuffle(true);
        p.play_track(id("d"));
        let mut heard = Vec::new();
        while let Some(path) = now(&p) {
            heard.push(path.to_string());
            p.next();
        }
        assert_eq!(heard[0], "d");
        assert_ne!(heard, ["d", "e", "f"]);
        heard.sort();
        assert_eq!(heard, names);
    }

    #[test]
    fn volume_set_before_the_first_play_is_applied() {
        let (mut p, out) = player(&["a"]);
        p.set_volume(0.5);
        p.play(None);
        assert_eq!(out.volume.get(), 0.25);
    }

    #[test]
    fn a_missing_audio_device_is_reported_not_fatal() {
        let mut p = Player::new(Box::new(|| anyhow::bail!("no device")), 1);
        p.set_pool(tracks(&["a"]));
        p.play(None);
        assert_eq!(p.state(), PlaybackState::Stopped);
        assert_eq!(p.take_error().unwrap(), "no device");
    }
}
