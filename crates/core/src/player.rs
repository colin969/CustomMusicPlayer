//! Transport logic: connects the queue (what plays next) to an audio output.
//! Has no UI and can run on a fake [`Output`], so it is testable in silence.

use std::collections::{HashMap, HashSet};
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
    /// Changes the gains of what is playing and queued, in that order.
    fn set_gains(&self, gains_db: &[f64]);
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
    fn set_gains(&self, gains_db: &[f64]) {
        Engine::set_gains(self, gains_db)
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
    /// The queued tracks in the order they go back to without shuffle.
    pool: Rc<Vec<TrackRow>>,
    /// The same tracks in play order.
    queue: PlaybackQueue,
    /// Counts changes to the queued tracks and their order.
    revision: u64,
    current: Option<TrackRow>,
    /// Already handed to the output to follow `current` without a gap.
    preloaded: Option<TrackRow>,
    /// `current` was taken out of the queue, so the next track is the one at
    /// the cursor rather than the one after it.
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
            revision: 0,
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

    /// Replaces the queue and starts it at the track `first`, or else at the
    /// first one, which is a random one with shuffle on.
    pub fn play_all(&mut self, tracks: Rc<Vec<TrackRow>>, first: Option<i64>) {
        if tracks.is_empty() {
            return;
        }
        let first = first.and_then(|id| tracks.iter().find(|t| t.id == id).cloned());
        self.pool = tracks;
        self.preloaded = None;
        self.current = first;
        self.rebuild_order();
        match self.current.clone() {
            Some(track) => self.start_or_stop(track),
            None => self.start_queue(),
        }
    }

    /// Jumps to a queued track.
    pub fn skip_to(&mut self, track_id: i64) {
        if let Some(track) = self.track(track_id) {
            self.detached = !self.queue.select(track_id);
            self.start_or_stop(track);
        }
    }

    /// Puts tracks at the end of the queue. A track is only in it once: one
    /// that was already waiting moves to the end.
    pub fn add(&mut self, tracks: Vec<TrackRow>) {
        let queued: HashSet<i64> = self.queue.order().iter().copied().collect();
        let playing = [&self.current, &self.preloaded];
        let playing = playing.map(|track| track.as_ref().map(|track| track.id));
        let mut seen = HashSet::new();
        let tracks: Vec<TrackRow> = tracks
            .into_iter()
            .filter(|track| !(playing.contains(&Some(track.id)) && queued.contains(&track.id)))
            .filter(|track| seen.insert(track.id))
            .collect();
        let ids: Vec<i64> = tracks.iter().map(|track| track.id).collect();
        self.remove(&ids);
        Rc::make_mut(&mut self.pool).extend(tracks);
        let mut order = self.queue.order().to_vec();
        order.extend(ids);
        self.change_order(order);
    }

    /// Makes these tracks the queue. What is playing goes on, and they follow;
    /// if it is one of them, those after it do.
    pub fn replace(&mut self, tracks: Vec<TrackRow>) {
        self.pool = Rc::new(tracks);
        self.rebuild_order();
        // A preloaded track can't be taken back. Continue behind the current
        // one after it.
        if let Some(next) = &self.preloaded
            && !self.queue.select(next.id)
            && !self.detached
            && self.queue.next().is_none()
        {
            self.queue.end();
        }
    }

    /// Takes tracks out of the queue. The current one plays on until its end.
    pub fn remove(&mut self, track_ids: &[i64]) {
        let gone: HashSet<i64> = track_ids.iter().copied().collect();
        if !self.queue.order().iter().any(|id| gone.contains(id)) {
            return;
        }
        Rc::make_mut(&mut self.pool).retain(|track| !gone.contains(&track.id));
        let mut order = self.queue.order().to_vec();
        order.retain(|id| !gone.contains(id));
        self.change_order(order);
    }

    /// Changes the play order. `order` has the ids of all queued tracks.
    pub fn reorder(&mut self, order: Vec<i64>) {
        if !self.shuffle {
            let position: HashMap<i64, usize> = order.iter().copied().zip(0..).collect();
            Rc::make_mut(&mut self.pool).sort_by_key(|track| position.get(&track.id).copied());
        }
        self.change_order(order);
    }

    /// Takes over changed tags after the library changed. `tracks` are the
    /// queued tracks and the current one, in any order; those that are not
    /// there any more leave the queue.
    pub fn update(&mut self, tracks: Vec<TrackRow>) {
        let tracks: HashMap<i64, TrackRow> = tracks.into_iter().map(|t| (t.id, t)).collect();
        for track in [&mut self.current, &mut self.preloaded] {
            if let Some(track) = track
                && let Some(new) = tracks.get(&track.id)
            {
                *track = new.clone();
            }
        }
        let pool = self.pool.iter().filter_map(|t| tracks.get(&t.id).cloned());
        self.pool = Rc::new(pool.collect());
        let mut order = self.queue.order().to_vec();
        order.retain(|id| tracks.contains_key(id));
        self.change_order(order);
        self.preview_gains(|track| track.gain_db);
    }

    /// Plays the loaded tracks with these gains until the next `update`.
    pub fn preview_gains(&self, gain_db: impl Fn(&TrackRow) -> f64) {
        if let Some(output) = &self.output {
            let loaded = self.current.iter().chain(&self.preloaded);
            output.set_gains(&loaded.map(gain_db).collect::<Vec<_>>());
        }
    }

    fn change_order(&mut self, order: Vec<i64>) {
        self.revision += 1;
        let stayed = self.queue.replace(order);
        // With a preloaded track, the cursor is on that one.
        if !stayed && self.current.is_some() && self.preloaded.is_none() {
            self.detached = true;
        }
    }

    fn set_order(&mut self, order: Vec<i64>) {
        self.revision += 1;
        let repeat = self.queue.repeat();
        self.queue = PlaybackQueue::new(order);
        self.queue.set_repeat(repeat);
    }

    /// Ids of the queued tracks in play order.
    pub fn queue(&self) -> &[i64] {
        self.queue.order()
    }

    /// The order the queue goes back to without shuffle.
    pub fn unshuffled(&self) -> impl Iterator<Item = i64> {
        self.pool.iter().map(|track| track.id)
    }

    /// The queued tracks in play order.
    pub fn queued_tracks(&self) -> Rc<Vec<TrackRow>> {
        if self.queue.order().iter().copied().eq(self.unshuffled()) {
            return self.pool.clone();
        }
        let tracks: HashMap<i64, &TrackRow> = self.pool.iter().map(|t| (t.id, t)).collect();
        let order = self.queue.order().iter();
        Rc::new(
            order
                .filter_map(|id| Some((*tracks.get(id)?).clone()))
                .collect(),
        )
    }

    /// Changes whenever the queue does.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Goes back to where an earlier run was: `current`, if any, is paused at
    /// its start. The audio device is only opened when it plays. `tracks` are
    /// in the order without shuffle.
    pub fn restore(&mut self, tracks: Vec<TrackRow>, order: Vec<i64>, current: Option<TrackRow>) {
        self.stop();
        self.pool = Rc::new(tracks);
        self.set_order(order);
        if let Some(current) = current {
            self.detached = !self.queue.select(current.id);
            self.current = Some(current);
            self.state = PlaybackState::Paused;
        }
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle != shuffle {
            self.shuffle = shuffle;
            self.rebuild_order();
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

    /// Play/pause button.
    pub fn toggle(&mut self) {
        match self.state {
            PlaybackState::Playing => self.pause(),
            PlaybackState::Paused | PlaybackState::Stopped => self.play(),
        }
    }

    /// Resumes, or when stopped starts the queue where it was stopped.
    pub fn play(&mut self) {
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
            PlaybackState::Stopped => self.start_queue(),
        }
    }

    /// Starts at the cursor, or from the top if the queue had ended.
    fn start_queue(&mut self) {
        if self.queue.current().is_none() {
            self.queue.rewind();
        }
        if let Some(track) = self.queue.current().and_then(|id| self.track(id)) {
            self.start_or_skip(track);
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
        self.unload_next();
        self.detached = false;
        self.current = None;
        self.start_at = Duration::ZERO;
        self.state = PlaybackState::Stopped;
    }

    /// Stops because nothing is left to play.
    fn finish(&mut self) {
        self.stop();
        self.queue.end();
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
            None => self.finish(),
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
                None => self.finish(),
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
        let id = if self.detached {
            if self.queue.current().is_none() && self.queue.repeat() == RepeatMode::All {
                self.queue.rewind();
            }
            let id = self.queue.current();
            self.detached = id.is_none();
            id
        } else {
            self.queue.next()
        };
        self.track(id?)
    }

    fn start_or_stop(&mut self, track: TrackRow) {
        if let Err(err) = self.start(track) {
            self.fail(err);
            self.stop();
        }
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

    /// Shuffles the queue or puts it back in order, keeping the current track
    /// as the position in it. When shuffling, that comes first so every other
    /// track is still ahead.
    fn rebuild_order(&mut self) {
        let mut ids: Vec<i64> = self.unshuffled().collect();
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
        gains: RefCell<Vec<f64>>,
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
        fn set_gains(&self, gains_db: &[f64]) {
            self.gains.replace(gains_db.to_vec());
        }
        fn check(&self) -> anyhow::Result<()> {
            anyhow::ensure!(!self.lost.take(), "disconnected");
            Ok(())
        }
    }

    fn tracks(paths: &[&str]) -> Vec<TrackRow> {
        let track = |path: &&str| TrackRow {
            id: id(path),
            path: path.to_string(),
            title: path.to_string(),
            duration_ms: Some(60_000),
            ..TrackRow::default()
        };
        paths.iter().map(track).collect()
    }

    fn id(path: &str) -> i64 {
        path.bytes().last().unwrap() as i64 * 100
    }

    fn player(paths: &[&str]) -> (Player, Rc<Fake>) {
        let fake = Rc::new(Fake::default());
        let output = fake.clone();
        let mut player = Player::new(Box::new(move || Ok(Box::new(output.clone()))), 7);
        let list = tracks(paths);
        let order = list.iter().map(|track| track.id).collect();
        player.restore(list, order, None);
        (player, fake)
    }

    fn now(player: &Player) -> Option<&str> {
        player.current().map(|t| t.path.as_str())
    }

    #[test]
    fn changed_gains_reach_the_playing_and_the_preloaded_track() {
        let (mut player, out) = player(&["a", "b", "c"]);
        player.skip_to(id("a"));
        out.elapsed.set(Duration::from_secs(58));
        player.tick(); // Preloads b.
        let mut changed = tracks(&["a", "b", "c"]);
        changed[0].gain_db = -3.0;
        changed[1].gain_db = 2.0;
        player.update(changed);
        assert_eq!(*out.gains.borrow(), [-3.0, 2.0]);
    }

    #[test]
    fn a_lost_device_is_reopened_at_the_same_position() {
        let (mut player, out) = player(&["a", "b"]);
        player.skip_to(id("a"));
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
        p.restore(pool.clone(), order.clone(), Some(pool[0].clone()));
        assert_eq!((now(&p), p.state()), (Some("a"), PlaybackState::Paused));
        assert_eq!(p.elapsed(), Duration::ZERO);
        assert!(out.files().is_empty(), "nothing is loaded yet");
        assert_eq!(p.queue(), order);

        // Seeking before the first play counts.
        p.seek(Duration::from_secs(20));
        assert_eq!(p.elapsed(), Duration::from_secs(20));
        p.toggle();
        assert_eq!((now(&p), p.state()), (Some("a"), PlaybackState::Playing));
        assert_eq!(p.elapsed(), Duration::from_secs(20));
        p.next();
        assert_eq!((now(&p), p.elapsed()), (Some("d"), Duration::ZERO));
        p.next();
        assert_eq!(now(&p), Some("b"));
        p.next();
        assert_eq!(p.state(), PlaybackState::Stopped);
        // The queue is still there and starts over.
        assert_eq!(p.queue(), order);
        p.play();
        assert_eq!(now(&p), Some("c"));
    }

    #[test]
    fn library_changes_update_the_queue_and_keep_its_order() {
        let (mut p, _) = player(&["a", "b", "c", "d"]);
        p.set_shuffle(true);
        let pool = tracks(&["a", "b", "c", "d"]);
        let order: Vec<i64> = ["c", "a", "d", "b"].map(id).to_vec();
        p.restore(pool.clone(), order.clone(), Some(pool[0].clone()));
        let mut edited = pool;
        edited[0].title = "New".into();
        p.update(edited);
        assert_eq!(p.queue(), order);
        assert_eq!(p.current().unwrap().title, "New");
        assert_eq!(p.queued_tracks()[1].title, "New");
        // The current one is gone: it plays on and the rest follows.
        p.update(tracks(&["b", "c", "d"]));
        assert_eq!(p.queue(), ["c", "d", "b"].map(id));
        assert_eq!(now(&p), Some("a"));
        p.next();
        assert_eq!(now(&p), Some("d"));
        p.set_shuffle(false);
        assert_eq!(p.queue(), ["b", "c", "d"].map(id));
        p.next();
        assert_eq!(p.state(), PlaybackState::Stopped);
    }

    #[test]
    fn added_tracks_go_last_and_only_once() {
        let (mut p, _) = player(&["a", "b", "c"]);
        p.skip_to(id("a"));
        // The current track stays; one that was waiting moves back.
        p.add(tracks(&["a", "b", "x", "x"]));
        assert_eq!(p.queue(), ["a", "c", "b", "x"].map(id));
        for next in ["c", "b", "x"] {
            p.next();
            assert_eq!(now(&p), Some(next));
        }
        p.next();
        assert_eq!(p.state(), PlaybackState::Stopped);
        // After the end, only what was added since plays.
        p.add(tracks(&["y"]));
        p.play();
        assert_eq!(now(&p), Some("y"));

        let (mut p, _) = player(&[]);
        p.play();
        assert_eq!(p.state(), PlaybackState::Stopped);
        p.add(tracks(&["a", "b"]));
        p.play();
        assert_eq!(now(&p), Some("a"));
    }

    #[test]
    fn adding_near_the_end_of_the_last_track_continues_with_it() {
        let (mut p, out) = player(&["a"]);
        p.play();
        p.seek(Duration::from_secs(58));
        p.tick(); // Nothing to preload.
        p.add(tracks(&["b"]));
        p.tick();
        assert_eq!(out.files(), ["a", "b"]);

        // Also if that one was taken out of the queue.
        let (mut p, out) = player(&["a"]);
        p.play();
        p.remove(&[id("a")]);
        p.seek(Duration::from_secs(58));
        p.tick();
        p.add(tracks(&["b", "c"]));
        p.tick();
        assert_eq!(out.files(), ["a", "b"]);
    }

    #[test]
    fn a_replaced_queue_follows_the_current_track() {
        let (mut p, _) = player(&["a", "b"]);
        p.play();
        p.replace(tracks(&["x", "y"]));
        assert_eq!(now(&p), Some("a"));
        p.next();
        assert_eq!(now(&p), Some("x"));
        p.next();
        assert_eq!(now(&p), Some("y"));

        // The current track is part of the new queue.
        p.replace(tracks(&["x", "y", "z"]));
        p.next();
        assert_eq!(now(&p), Some("z"));

        // When stopped, it only waits.
        p.stop();
        p.replace(tracks(&["b", "c"]));
        assert_eq!((now(&p), p.state()), (None, PlaybackState::Stopped));
        p.play();
        assert_eq!(now(&p), Some("b"));
    }

    #[test]
    fn replacing_the_queue_after_preloading_does_not_repeat_a_track() {
        let (mut p, out) = player(&["a", "b"]);
        p.play();
        out.elapsed.set(p.duration() - Duration::from_secs(1));
        p.tick();
        assert_eq!(out.files().len(), 2);
        p.replace(tracks(&["a", "x"]));
        out.finish_track();
        p.tick();
        assert_eq!(now(&p), Some("b"));
        p.next();
        assert_eq!(now(&p), Some("x"));
    }

    #[test]
    fn removing_and_reordering_keep_the_place() {
        let (mut p, out) = player(&["a", "b", "c", "d", "e"]);
        p.skip_to(id("b"));
        p.reorder(["e", "b", "a", "d", "c"].map(id).to_vec());
        p.remove(&[id("b"), id("a")]);
        assert_eq!((now(&p), out.files()), (Some("b"), vec!["b".into()]));
        p.next();
        assert_eq!(now(&p), Some("d"));
        p.previous();
        assert_eq!(now(&p), Some("e"));
        // Emptied: the current track is the last one.
        p.remove(&["e", "d", "c"].map(id));
        assert!(p.queue().is_empty() && p.queued_tracks().is_empty());
        assert_eq!(now(&p), Some("e"));
        p.next();
        assert_eq!(p.state(), PlaybackState::Stopped);
    }

    #[test]
    fn a_shuffled_queue_goes_back_to_its_own_order() {
        let (mut p, _) = player(&["a"]);
        p.set_shuffle(true);
        p.play_all(Rc::new(tracks(&["d", "a", "c", "b", "e"])), Some(id("c")));
        assert_eq!((now(&p), p.queue()[0]), (Some("c"), id("c")));
        p.add(tracks(&["x"]));
        assert_eq!(p.queue()[5], id("x"));
        assert_eq!(p.queued_tracks()[5].path, "x");
        p.set_shuffle(false);
        assert_eq!(p.queue(), ["d", "a", "c", "b", "e", "x"].map(id));
        p.next();
        assert_eq!(now(&p), Some("b"));
    }

    #[test]
    fn stopping_keeps_the_place_in_the_queue() {
        let (mut p, _) = player(&["a", "b", "c"]);
        p.skip_to(id("b"));
        p.seek(Duration::from_secs(58));
        p.tick(); // Preloads c.
        p.stop();
        assert_eq!(now(&p), None);
        p.play();
        assert_eq!(now(&p), Some("b"));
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
        p.skip_to(id("a"));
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
        p.skip_to(id("a"));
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
        p.skip_to(id("a"));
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
        p.skip_to(id("a"));
        out.finish_track();
        p.tick();
        assert_eq!(now(&p), Some("a"));
        p.next();
        assert_eq!((now(&p), p.repeat()), (Some("b"), RepeatMode::One));
    }

    #[test]
    fn unplayable_files_are_skipped_and_reported() {
        let (mut p, _) = player(&["a", "bad1", "bad2", "c"]);
        p.skip_to(id("a"));
        p.next();
        assert_eq!(now(&p), Some("c"));
        assert!(p.take_error().unwrap().contains("cannot play"));

        let (mut p, _) = player(&["bad1", "bad2"]);
        p.set_repeat(RepeatMode::All);
        p.play();
        assert_eq!(p.state(), PlaybackState::Stopped);
    }

    #[test]
    fn shuffle_plays_every_track_once() {
        let names = ["a", "b", "c", "d", "e", "f"];
        let (mut p, _) = player(&names);
        p.set_shuffle(true);
        p.play_all(Rc::new(tracks(&names)), Some(id("d")));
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
        p.play();
        assert_eq!(out.volume.get(), 0.25);
    }

    #[test]
    fn a_missing_audio_device_is_reported_not_fatal() {
        let mut p = Player::new(Box::new(|| anyhow::bail!("no device")), 1);
        p.play_all(Rc::new(tracks(&["a"])), None);
        assert_eq!(p.state(), PlaybackState::Stopped);
        assert_eq!(p.take_error().unwrap(), "no device");
    }
}
