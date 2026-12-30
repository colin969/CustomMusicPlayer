//! Playback queue: an ordered snapshot of track ids with a cursor,
//! shuffle, and repeat modes. Pure logic — no I/O, no database.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackQueue {
    order: Vec<i64>,
    /// One past the last track once the queue has ended.
    cursor: usize,
    repeat: RepeatMode,
}

impl PlaybackQueue {
    /// Creates a queue over `track_ids` in the given order, cursor at 0.
    /// Returns a queue with an empty order if the slice is empty (all methods
    /// then return None / no-op gracefully).
    pub fn new(track_ids: Vec<i64>) -> Self {
        Self {
            order: track_ids,
            cursor: 0,
            repeat: RepeatMode::Off,
        }
    }

    /// Fisher–Yates shuffle of the play order using an injectable RNG.
    /// `rng` is called with the exclusive upper bound `n` and must return an
    /// index in `[0, n)`. The current cursor follows the current track (i.e.
    /// after shuffling, the cursor points at wherever the current track moved
    /// to; if there is no current track — e.g. a fresh queue — cursor stays 0).
    pub fn shuffle_with(&mut self, rng: &mut dyn FnMut(usize) -> usize) {
        if self.order.is_empty() {
            return;
        }
        let current_id = self.order[self.cursor];
        for i in (1..self.order.len()).rev() {
            let j = rng(i + 1);
            self.order.swap(i, j);
        }
        self.cursor = self
            .order
            .iter()
            .position(|&id| id == current_id)
            .unwrap_or(0);
    }

    /// The track ids in play order.
    pub fn order(&self) -> &[i64] {
        &self.order
    }

    /// Changes the tracks or their order. The cursor stays on its track, or
    /// moves to the next one left if that was removed. Returns whether it stayed.
    pub fn replace(&mut self, order: Vec<i64>) -> bool {
        let position: HashMap<i64, usize> = order.iter().copied().zip(0..).collect();
        let (before, after) = self.order.split_at(self.cursor.min(self.order.len()));
        let left = |id: &i64| position.get(id).copied();
        let stayed = after.first().is_some_and(|id| position.contains_key(id));
        self.cursor = after
            .iter()
            .find_map(left)
            .or_else(|| Some(before.iter().rev().find_map(left)? + 1))
            .unwrap_or(0);
        self.order = order;
        stayed
    }

    /// Moves the cursor to the first track.
    pub fn rewind(&mut self) {
        self.cursor = 0;
    }

    /// Moves the cursor behind the last track.
    pub fn end(&mut self) {
        self.cursor = self.order.len();
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The track id currently under the cursor, if any.
    pub fn current(&self) -> Option<i64> {
        self.order.get(self.cursor).copied()
    }

    /// Index of the current track.
    pub fn cursor(&self) -> Option<usize> {
        if self.order.is_empty() {
            None
        } else {
            Some(self.cursor)
        }
    }

    /// Advance to the next track and return its id.
    /// - RepeatMode::One: the cursor does NOT move; return the same track.
    /// - At the last track: RepeatMode::All wraps to index 0; RepeatMode::Off
    ///   returns None (cursor stays at the last track).
    pub fn next(&mut self) -> Option<i64> {
        if self.order.is_empty() {
            return None;
        }
        match self.repeat {
            RepeatMode::One => self.current(),
            RepeatMode::All => {
                self.cursor = (self.cursor + 1) % self.order.len();
                Some(self.order[self.cursor])
            }
            RepeatMode::Off => {
                if self.cursor + 1 < self.order.len() {
                    self.cursor += 1;
                    Some(self.order[self.cursor])
                } else {
                    None
                }
            }
        }
    }

    /// Move to the previous track and return its id.
    /// - At the first track: RepeatMode::All wraps to the last track;
    ///   RepeatMode::Off returns None (cursor stays at the first track).
    /// - RepeatMode::One: the cursor does NOT move; return the same track.
    pub fn prev(&mut self) -> Option<i64> {
        if self.order.is_empty() {
            return None;
        }
        match self.repeat {
            RepeatMode::One => self.current(),
            RepeatMode::All => {
                if self.cursor == 0 {
                    self.cursor = self.order.len() - 1;
                } else {
                    self.cursor -= 1;
                }
                Some(self.order[self.cursor])
            }
            RepeatMode::Off => {
                if self.cursor == 0 {
                    None
                } else {
                    self.cursor -= 1;
                    Some(self.order[self.cursor])
                }
            }
        }
    }

    /// Jump the cursor directly to `track_id`, if it is in the queue; returns
    /// true on success. (Used to seed playback from a specific track.)
    pub fn select(&mut self, track_id: i64) -> bool {
        match self.order.iter().position(|&id| id == track_id) {
            Some(index) => {
                self.cursor = index;
                true
            }
            None => false,
        }
    }
}

/// Small deterministic PRNG (SplitMix64) so shuffle is reproducible in tests.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    /// Uniform value in `[0, n)`, panicking if n == 0.
    pub fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "SplitMix64::below requires n > 0");
        let n = n as u64;
        // Reject the biased tail of the u64 range.
        let threshold = n.wrapping_neg() % n;
        loop {
            let r = self.next_u64();
            if r >= threshold {
                return (r % n) as usize;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shuffled_ids(seed: u64, ids: Vec<i64>) -> Vec<i64> {
        let mut prng = SplitMix64::new(seed);
        let mut queue = PlaybackQueue::new(ids);
        queue.shuffle_with(&mut |n| prng.below(n));
        let mut out = Vec::new();
        out.push(queue.current().unwrap());
        while let Some(id) = queue.next() {
            out.push(id);
        }
        out
    }

    #[test]
    fn new_preserves_order_and_starts_at_first() {
        let q = PlaybackQueue::new(vec![10, 20, 30]);
        assert_eq!(q.len(), 3);
        assert!(!q.is_empty());
        assert_eq!(q.current(), Some(10));
        assert_eq!(q.cursor(), Some(0));

        let mut q = q;
        assert_eq!(q.next(), Some(20));
        assert_eq!(q.next(), Some(30));
    }

    #[test]
    fn empty_queue_is_graceful() {
        let mut q = PlaybackQueue::new(vec![]);
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert_eq!(q.current(), None);
        assert_eq!(q.cursor(), None);
        assert_eq!(q.next(), None);
        assert_eq!(q.prev(), None);
        assert!(!q.select(1));
        let mut prng = SplitMix64::new(1);
        q.shuffle_with(&mut |n| prng.below(n));
        assert_eq!(q.current(), None);
    }

    #[test]
    fn seeded_shuffle_is_deterministic_and_seed_sensitive() {
        let ids: Vec<i64> = (0..16).collect();
        assert_eq!(shuffled_ids(42, ids.clone()), shuffled_ids(42, ids.clone()));
        assert_ne!(shuffled_ids(42, ids.clone()), shuffled_ids(43, ids));
        // A shuffle should actually change the order for a long list.
        let original: Vec<i64> = (0..16).collect();
        assert_ne!(shuffled_ids(42, original.clone()), original);
    }

    #[test]
    fn shuffle_is_a_permutation_and_cursor_follows_current_track() {
        let ids: Vec<i64> = (0..12).collect();
        let mut prng = SplitMix64::new(7);
        let mut q = PlaybackQueue::new(ids.clone());
        assert_eq!(q.current(), Some(0));
        q.shuffle_with(&mut |n| prng.below(n));
        // Cursor still points at the track that was current before shuffling.
        assert_eq!(q.current(), Some(0));

        // Walk the whole queue (rewind, then play forward) and check the
        // visited set equals the original id set.
        while q.prev().is_some() {}
        let mut all = vec![q.current().unwrap()];
        while let Some(id) = q.next() {
            all.push(id);
        }
        all.sort_unstable();
        let mut expected = ids;
        expected.sort_unstable();
        assert_eq!(all, expected);
    }

    #[test]
    fn next_walks_in_order_and_wraps_with_repeat_all() {
        let mut q = PlaybackQueue::new(vec![1, 2, 3]);
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.repeat(), RepeatMode::All);
        assert_eq!(q.next(), Some(2));
        assert_eq!(q.next(), Some(3));
        assert_eq!(q.next(), Some(1));
        assert_eq!(q.cursor(), Some(0));
    }

    #[test]
    fn next_at_end_with_repeat_off_returns_none_and_stays_put() {
        let mut q = PlaybackQueue::new(vec![1, 2, 3]);
        q.set_repeat(RepeatMode::Off);
        assert_eq!(q.next(), Some(2));
        assert_eq!(q.next(), Some(3));
        assert_eq!(q.next(), None);
        assert_eq!(q.cursor(), Some(2));
        assert_eq!(q.current(), Some(3));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn repeat_one_keeps_same_track() {
        let mut q = PlaybackQueue::new(vec![1, 2, 3]);
        q.set_repeat(RepeatMode::One);
        assert_eq!(q.next(), Some(1));
        assert_eq!(q.cursor(), Some(0));
        for _ in 0..5 {
            assert_eq!(q.next(), Some(1));
            assert_eq!(q.cursor(), Some(0));
            assert_eq!(q.prev(), Some(1));
            assert_eq!(q.cursor(), Some(0));
        }
    }

    #[test]
    fn prev_boundary_behavior() {
        let mut off = PlaybackQueue::new(vec![1, 2, 3]);
        off.set_repeat(RepeatMode::Off);
        assert_eq!(off.prev(), None);
        assert_eq!(off.cursor(), Some(0));
        assert_eq!(off.next(), Some(2));
        assert_eq!(off.prev(), Some(1));
        assert_eq!(off.cursor(), Some(0));

        let mut all = PlaybackQueue::new(vec![1, 2, 3]);
        all.set_repeat(RepeatMode::All);
        assert_eq!(all.prev(), Some(3));
        assert_eq!(all.cursor(), Some(2));
        assert_eq!(all.prev(), Some(2));
        assert_eq!(all.prev(), Some(1));
    }

    #[test]
    fn select_jumps_to_existing_and_ignores_unknown() {
        let mut q = PlaybackQueue::new(vec![1, 2, 3]);
        assert!(q.select(2));
        assert_eq!(q.cursor(), Some(1));
        assert_eq!(q.current(), Some(2));

        assert!(!q.select(99));
        assert_eq!(q.cursor(), Some(1));
        assert_eq!(q.current(), Some(2));
    }

    #[test]
    fn splitmix64_below_is_in_range() {
        let mut prng = SplitMix64::new(123);
        for n in 1..=10 {
            for _ in 0..100 {
                assert!(prng.below(n) < n);
            }
        }
    }
}
