//! The rows of waiters of a source, one for reading and one for writing.
//!
//! Each row is a sequence of numbers in ascending order, each with a value. The two forms of
//! [`Table`] only save memory. A test compares it with plain sequences.
use crate::readiness::Side;
use std::{collections::VecDeque, num::NonZeroU32};

/// The name of a waiter among those of its side. Not given again before 2^32 others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number(NonZeroU32);

impl Number {
    const FIRST: Self = Self(NonZeroU32::MIN);

    fn next(self) -> Self {
        Self(self.0.checked_add(1).unwrap_or(NonZeroU32::MIN))
    }
}

pub struct Line<W> {
    last: Number,
    waiting: VecDeque<(Number, W)>,
}

/// One waiter of each side needs no memory. Its number is the last one that was given.
pub(crate) enum Table<W> {
    Few {
        waiting: [Option<W>; 2],
        last: [Number; 2],
    },
    Many(Box<[Line<W>; 2]>),
}

impl<W> Table<W> {
    pub(crate) fn is_empty(&self, side: Side) -> bool {
        match self {
            Self::Few { waiting, .. } => waiting[side as usize].is_none(),
            Self::Many(lines) => lines[side as usize].waiting.is_empty(),
        }
    }

    fn lines(&mut self) -> &mut [Line<W>; 2] {
        if let Self::Few { waiting, last } = self {
            let mut line = |side: usize| {
                let waiter = waiting[side].take().map(|waiter| (last[side], waiter));
                Line {
                    last: last[side],
                    waiting: waiter.into_iter().collect(),
                }
            };
            *self = Self::Many(Box::new([line(0), line(1)]));
        }
        match self {
            Self::Many(lines) => lines,
            Self::Few { .. } => unreachable!("changed above"),
        }
    }

    /// The only waiter of this side. One that is still there belongs to a future that was
    /// forgotten.
    pub(crate) fn put_alone(&mut self, side: Side, waiter: W) -> Option<W> {
        match self {
            Self::Few { waiting, .. } => waiting[side as usize].replace(waiter),
            Self::Many(lines) => {
                let line = &mut lines[side as usize];
                // Dropping others here would run code of a user under the lock. They stay until
                // the next edge.
                let old = line.waiting.pop_back().map(|(_, waiter)| waiter);
                line.last = line.last.next();
                line.waiting.push_back((line.last, waiter));
                old
            }
        }
    }

    /// Replace the waiter of this number if it is still there. Otherwise add one at the end.
    /// Returns its number and the waiter that it replaces.
    pub(crate) fn put(
        &mut self,
        side: Side,
        number: Option<Number>,
        waiter: W,
    ) -> (Number, Option<W>) {
        if let Self::Few { waiting, last } = self {
            let (slot, last) = (&mut waiting[side as usize], &mut last[side as usize]);
            if slot.is_none() {
                *last = last.next();
            }
            if slot.is_none() || number == Some(*last) {
                return (*last, slot.replace(waiter));
            }
        }
        let line = &mut self.lines()[side as usize];
        let own = line
            .waiting
            .iter_mut()
            .find(|(other, _)| Some(*other) == number);
        if let Some((number, old)) = own {
            return (*number, Some(std::mem::replace(old, waiter)));
        }
        line.last = line.last.next();
        line.waiting.push_back((line.last, waiter));
        (line.last, None)
    }

    pub(crate) fn remove(&mut self, side: Side, number: Number) -> Option<W> {
        match self {
            Self::Few { waiting, last } if last[side as usize] == number => {
                waiting[side as usize].take()
            }
            Self::Few { .. } => None,
            Self::Many(lines) => {
                let waiting = &mut lines[side as usize].waiting;
                let at = waiting.iter().position(|(other, _)| *other == number)?;
                waiting.remove(at).map(|(_, waiter)| waiter)
            }
        }
    }

    pub(crate) fn take_all(&mut self, side: Side) -> Woken<W> {
        match self {
            Self::Few { waiting, .. } => {
                let only = waiting[side as usize].take();
                only.map_or(Woken::Nobody, Woken::One)
            }
            Self::Many(lines) => Woken::All(std::mem::take(&mut lines[side as usize].waiting)),
        }
    }
}

impl<W> Default for Table<W> {
    fn default() -> Self {
        Self::Few {
            waiting: [None, None],
            last: [Number::FIRST; 2],
        }
    }
}

/// Waiters that an edge took out of the table. Nobody else will wake them.
#[must_use = "nobody else wakes them"]
pub enum Woken<W> {
    /// Nobody waited.
    Nobody,
    /// The only one.
    One(W),
    /// Several, in the order in which they began to wait.
    All(Row<W>),
}

/// Waiters in the order of their numbers.
pub type Row<W> = VecDeque<(Number, W)>;

impl<W> Woken<W> {
    /// Without the lock.
    pub fn wake(self, mut wake: impl FnMut(W)) {
        match self {
            Self::Nobody => {}
            Self::One(waiter) => wake(waiter),
            Self::All(waiters) => waiters.into_iter().for_each(|(_, waiter)| wake(waiter)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_two_plain_rows() {
        let mut seed = 1u32;
        let mut random = move |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        };
        for _ in 0..if cfg!(miri) { 30 } else { 3000 } {
            let mut table = Table::default();
            let mut rows: [Vec<(Number, u32)>; 2] = Default::default();
            // All numbers that were given, in or out of the row.
            let mut given: [Vec<Number>; 2] = Default::default();
            for value in 0..random(40) {
                let side = [Side::Read, Side::Write][random(2) as usize];
                let (row, given) = (&mut rows[side as usize], &mut given[side as usize]);
                let old = (!given.is_empty() && random(2) == 0)
                    .then(|| given[random(given.len() as u32) as usize]);
                let place = row.iter().position(|(other, _)| Some(*other) == old);
                match (random(4), old) {
                    (0 | 1, _) => {
                        let (number, replaced) = table.put(side, old, value);
                        if let Some(at) = place {
                            assert_eq!(number, row[at].0);
                            let before = std::mem::replace(&mut row[at].1, value);
                            assert_eq!(replaced, Some(before));
                        } else {
                            assert!(replaced.is_none() && !given.contains(&number));
                            row.push((number, value));
                            given.push(number);
                        }
                    }
                    (2, Some(number)) => {
                        assert_eq!(table.remove(side, number), place.map(|at| row.remove(at).1));
                    }
                    (3, _) if random(4) == 0 => {
                        let mut all = Vec::new();
                        table.take_all(side).wake(|value| all.push(value));
                        let row = std::mem::take(row);
                        assert_eq!(
                            all,
                            row.into_iter().map(|(_, value)| value).collect::<Vec<_>>()
                        );
                    }
                    _ => {}
                }
                for side in [Side::Read, Side::Write] {
                    assert_eq!(table.is_empty(side), rows[side as usize].is_empty());
                }
            }
        }
    }

    #[test]
    fn numbers_start_again() {
        let last = Number(NonZeroU32::MAX);
        assert_eq!(last.next(), Number::FIRST);
    }
}
