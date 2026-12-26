use super::{Arena, Key};
use std::num::NonZeroUsize;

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
    index: usize,
    prev: Option<Key>,
    next: Option<Key>,
    value: T,
}

/// Single-owner timer storage with exact integer ticks and FIFO ties.
/// Insertion takes amortized constant time and cancellation takes constant
/// time. The caller handles expired deadlines and overflow beyond one turn.
pub struct TimingWheel<T> {
    now: u64,
    cursor: usize,
    buckets: Box<[Bucket]>,
    entries: Arena<Entry<T>>,
    occupied: Box<[u64]>,
}

impl<T> TimingWheel<T> {
    /// Create an empty wheel at tick `now` that covers the next `width` ticks.
    pub fn new(now: u64, width: NonZeroUsize) -> Self {
        Self {
            now,
            cursor: 0,
            buckets: vec![Bucket::default(); width.get()].into_boxed_slice(),
            entries: Arena::new(),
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
    /// Accept exactly the next `width` ticks. Return rejected values intact.
    pub fn insert(&mut self, deadline: u64, value: T) -> Result<Key, T> {
        let Some(index) = schedule(self.now, deadline, self.cursor, self.buckets.len()) else {
            return Err(value);
        };
        let slot = &mut self.buckets[index];
        let key = self.entries.insert(Entry {
            index,
            prev: slot.last,
            next: None,
            value,
        });
        if let Some((last, target)) = append(&mut slot.first, &mut slot.last, key) {
            self.entries.get_mut(last).unwrap().next = target;
        } else {
            let bits = &mut self.occupied[index / 64];
            *bits = mark(*bits, index % 64, true);
        }
        Ok(key)
    }
    /// Stale or foreign keys have no effect.
    pub fn cancel(&mut self, key: Key) -> Option<T> {
        let entry = self.entries.remove(key)?;
        let slot = &mut self.buckets[entry.index];
        let (left, right) = detach(&mut slot.first, &mut slot.last, entry.prev, entry.next);
        if let Some((prev, target)) = left {
            self.entries.get_mut(prev).unwrap().next = target;
        }
        if let Some((next, target)) = right {
            self.entries.get_mut(next).unwrap().prev = target;
        }
        if slot.first.is_none() {
            let bits = &mut self.occupied[entry.index / 64];
            *bits = mark(*bits, entry.index % 64, false);
        }
        Some(entry.value)
    }
    /// Drain deadlines up to and including target in deadline order.
    /// Ignore backward jumps. Even very large jumps scan at most one turn.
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
                let mut next = std::mem::take(&mut self.buckets[index]).first;
                while let Some(key) = next {
                    let entry = self.entries.remove(key).unwrap();
                    next = entry.next;
                    due.push(entry.value);
                }
            }
        }
    }
}
