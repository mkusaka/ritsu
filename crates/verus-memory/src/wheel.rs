use super::{Arena, Key};
use std::{collections::BTreeMap, num::NonZeroUsize};

include!("wheel_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
wheel_steps!(rust_items);
include!("wheel_bits.rs");
wheel_bits!(rust_items);
type Patches<K> = (Option<(K, Option<K>)>, Option<(K, Option<K>)>);
include!("wheel_links.rs");
wheel_links!(rust_items);

#[derive(Default, Clone)]
struct Bucket {
    first: Option<Key>,
    last: Option<Key>,
}

struct Entry<T> {
    deadline: u64,
    prev: Option<Key>,
    next: Option<Key>,
    value: T,
}

/// Single-owner timer storage with exact integer ticks and FIFO ties.
/// Within a turn insertion takes amortized constant time and cancellation
/// takes constant time. Extended deadlines cost logarithmic time in the
/// number of distinct ticks beyond the current turn.
pub struct TimingWheel<T> {
    now: u64,
    cursor: usize,
    buckets: Box<[Bucket]>,
    entries: Arena<Entry<T>>,
    occupied: Box<[u64]>,
    overflow: BTreeMap<u64, Bucket>,
}

impl<T> TimingWheel<T> {
    /// Create an empty wheel at tick `now` that covers the next `width` ticks.
    pub fn new(now: u64, width: NonZeroUsize) -> Self {
        Self {
            now,
            cursor: 0,
            buckets: vec![Bucket::default(); width.get()].into_boxed_slice(),
            entries: Arena::new(),
            overflow: BTreeMap::new(),
            occupied: vec![0; width.get().div_ceil(64)].into_boxed_slice(),
        }
    }
    /// The current tick.
    pub fn now(&self) -> u64 {
        self.now
    }
    /// Number of pending entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Return the earliest pending tick without advancing the clock.
    /// Scans at most one turn of the occupancy bitmap.
    pub fn next_deadline(&self) -> Option<u64> {
        if self.entries.is_empty() {
            return None;
        }
        let width = self.buckets.len();
        let index = self
            .first_index(self.cursor, width)
            .or_else(|| self.first_index(0, self.cursor));
        match index {
            Some(i) => Some(self.now + distance(self.cursor, width, i) as u64),
            None => self.overflow.keys().next().copied(),
        }
    }

    fn first_index(&self, start: usize, end: usize) -> Option<usize> {
        for word in start / 64..end.div_ceil(64) {
            let base = word * 64;
            let lo = start.saturating_sub(base);
            let hi = (end - base).min(64);
            if let Some(bit) = first_bit(self.occupied[word], lo, hi) {
                return Some(base + bit);
            }
        }
        None
    }

    /// Accept exactly the next `width` ticks. Return rejected values intact.
    pub fn insert(&mut self, deadline: u64, value: T) -> Result<Key, T> {
        let Some(index) = schedule(self.now, deadline, self.cursor, self.buckets.len()) else {
            return Err(value);
        };
        Ok(self.link(deadline, Some(index), value))
    }

    /// Accept any deadline strictly after the current tick. Entries outside
    /// the current turn keep their cancellation keys when they move into it.
    pub fn insert_extended(&mut self, deadline: u64, value: T) -> Result<Key, T> {
        if deadline <= self.now {
            return Err(value);
        }
        let index = schedule(self.now, deadline, self.cursor, self.buckets.len());
        Ok(self.link(deadline, index, value))
    }

    fn link(&mut self, deadline: u64, index: Option<usize>, value: T) -> Key {
        let slot = match index {
            Some(i) => &mut self.buckets[i],
            None => self.overflow.entry(deadline).or_default(),
        };
        let key = self.entries.insert(Entry {
            deadline,
            prev: slot.last,
            next: None,
            value,
        });
        if let Some((last, target)) = append(&mut slot.first, &mut slot.last, key) {
            self.entries.get_mut(last).unwrap().next = target;
        } else if let Some(i) = index {
            let bits = &mut self.occupied[i / 64];
            *bits = mark(*bits, i % 64, true);
        }
        key
    }

    /// Stale or foreign keys have no effect.
    pub fn cancel(&mut self, key: Key) -> Option<T> {
        let entry = self.entries.remove(key)?;
        let index = schedule(self.now, entry.deadline, self.cursor, self.buckets.len());
        let slot = match index {
            Some(i) => &mut self.buckets[i],
            None => self.overflow.get_mut(&entry.deadline).unwrap(),
        };
        let (left, right) = detach(&mut slot.first, &mut slot.last, entry.prev, entry.next);
        if let Some((prev, target)) = left {
            self.entries.get_mut(prev).unwrap().next = target;
        }
        if let Some((next, target)) = right {
            self.entries.get_mut(next).unwrap().prev = target;
        }
        if slot.first.is_none() {
            if let Some(i) = index {
                let bits = &mut self.occupied[i / 64];
                *bits = mark(*bits, i % 64, false);
            } else {
                self.overflow.remove(&entry.deadline);
            }
        }
        Some(entry.value)
    }
    /// Drain deadlines up to and including target in deadline order.
    /// Ignore backward jumps. Scan at most one turn and process overflow
    /// buckets through the new horizon.
    pub fn advance(&mut self, target: u64) -> Vec<T> {
        let width = self.buckets.len();
        let count = visits(self.now, target, width);
        let mut due = Vec::new();
        let (end, wrap) = ranges(self.cursor, width, count);
        if !self.entries.is_empty() {
            self.drain_range(self.cursor, end, &mut due);
            self.drain_range(0, wrap, &mut due);
        }
        self.cursor = bucket(self.cursor, width, count);
        self.now = self.now.max(target);
        while let Some((&tick, _)) = self.overflow.first_key_value() {
            match migration(self.now, tick, self.cursor, width) {
                Migration::Later => break,
                Migration::Due => {
                    let (_, bucket) = self.overflow.pop_first().unwrap();
                    self.drain_bucket(bucket, &mut due);
                }
                Migration::Near(i) => {
                    debug_assert!(self.buckets[i].first.is_none());
                    self.buckets[i] = self.overflow.pop_first().unwrap().1;
                    self.occupied[i / 64] = mark(self.occupied[i / 64], i % 64, true);
                }
            }
        }
        due
    }

    fn drain_range(&mut self, start: usize, end: usize, due: &mut Vec<T>) {
        for word in start / 64..end.div_ceil(64) {
            let base = word * 64;
            let lo = start.saturating_sub(base);
            let hi = (end - base).min(64);
            let mut bits = take_range(&mut self.occupied[word], lo, hi);
            while bits != 0 {
                let (bit, rest) = take_low(bits);
                bits = rest;
                let index = base + bit;
                let expired = std::mem::take(&mut self.buckets[index]);
                self.drain_bucket(expired, due);
            }
        }
    }
    fn drain_bucket(&mut self, bucket: Bucket, due: &mut Vec<T>) {
        let mut next = bucket.first;
        while let Some(key) = next {
            let entry = self.entries.remove(key).unwrap();
            next = entry.next;
            due.push(entry.value);
        }
    }
}
