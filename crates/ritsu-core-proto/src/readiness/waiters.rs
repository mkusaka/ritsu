//! The rows of waiters of a source, one for reading and one for writing.
//!
//! Each row is a sequence of numbers in ascending order, each with a value. The two forms of
//! [`Table`] only save memory. A test compares it with plain sequences.
use super::Side;
use std::{collections::VecDeque, num::NonZeroU32};

/// The place of a waiter in the order of its side. A smaller one is served first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number(NonZeroU32);

impl Number {
    const FIRST: Self = Self(NonZeroU32::MIN);

    fn next(self) -> Self {
        Self(self.0.checked_add(1).unwrap_or(NonZeroU32::MIN))
    }
    /// Numbers start again after 2^32 waits, so they are compared by their distance.
    fn is_before(self, other: Self) -> bool {
        (self.0.get().wrapping_sub(other.0.get()) as i32) < 0
    }
}

pub struct Line<W> {
    last: Number,
    waiting: VecDeque<(Number, W)>,
}

/// One waiter of each side needs no memory. Its number is the last one that was given.
pub(super) enum Table<W> {
    Few {
        waiting: [Option<W>; 2],
        last: [Number; 2],
    },
    Many(Box<[Line<W>; 2]>),
}

impl<W> Table<W> {
    pub(super) fn is_empty(&self, side: Side) -> bool {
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
    pub(super) fn put_alone(&mut self, side: Side, waiter: W) -> Option<W> {
        match self {
            Self::Few { waiting, .. } => waiting[side as usize].replace(waiter),
            Self::Many(lines) => {
                let line = &mut lines[side as usize];
                let old = line.waiting.pop_front().map(|(_, waiter)| waiter);
                line.waiting.clear();
                line.last = line.last.next();
                line.waiting.push_back((line.last, waiter));
                old
            }
        }
    }

    /// Give a waiter a number at the end, or its old place. Returns the number and the waiter
    /// that it replaces.
    pub(super) fn put(
        &mut self,
        side: Side,
        number: Option<Number>,
        waiter: W,
    ) -> (Number, Option<W>) {
        if let Self::Few { waiting, last } = self {
            let (slot, last) = (&mut waiting[side as usize], &mut last[side as usize]);
            let own = number.is_some_and(|number| number == *last);
            if own || number.is_none() && slot.is_none() {
                if !own {
                    *last = last.next();
                }
                return (*last, slot.replace(waiter));
            }
        }
        let line = &mut self.lines()[side as usize];
        let Some(number) = number else {
            line.last = line.last.next();
            line.waiting.push_back((line.last, waiter));
            return (line.last, None);
        };
        let at = line
            .waiting
            .partition_point(|(other, _)| other.is_before(number));
        match line.waiting.get_mut(at) {
            Some((other, old)) if *other == number => {
                return (number, Some(std::mem::replace(old, waiter)));
            }
            _ => line.waiting.insert(at, (number, waiter)),
        }
        (number, None)
    }

    pub(super) fn remove(&mut self, side: Side, number: Number) -> Option<W> {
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

    pub(super) fn take_first(&mut self, side: Side) -> Option<W> {
        match self {
            Self::Few { waiting, .. } => waiting[side as usize].take(),
            Self::Many(lines) => {
                let first = lines[side as usize].waiting.pop_front();
                first.map(|(_, waiter)| waiter)
            }
        }
    }

    pub(super) fn take_all(&mut self, side: Side) -> Woken<W> {
        match self {
            Self::Few { .. } => self.take_first(side).map_or(Woken::Nobody, Woken::One),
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
    /// The first one.
    One(W),
    /// All, at the end of a stream.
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

    /// The rows without the saving.
    #[derive(Default)]
    struct Plain {
        rows: [Vec<(u32, u32)>; 2],
        last: [u32; 2],
    }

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
            let mut plain = Plain {
                last: [1; 2],
                ..Plain::default()
            };
            // Numbers that were given and may be used again, in or out of the row.
            let mut given: [Vec<(u32, Number)>; 2] = Default::default();
            for value in 0..random(40) {
                let side = [Side::Read, Side::Write][random(2) as usize];
                let at = side as usize;
                let row = &mut plain.rows[at];
                let old = (!given[at].is_empty() && random(2) == 0)
                    .then(|| given[at][random(given[at].len() as u32) as usize]);
                match random(5) {
                    0 | 1 => {
                        let (number, replaced) =
                            table.put(side, old.map(|(_, number)| number), value);
                        let plain_number = old.map_or_else(
                            || {
                                plain.last[at] += 1;
                                plain.last[at]
                            },
                            |(plain, _)| plain,
                        );
                        let before = row.iter().position(|(other, _)| *other == plain_number);
                        assert_eq!(replaced, before.map(|at| row.remove(at).1));
                        row.push((plain_number, value));
                        row.sort_unstable();
                        if old.is_none() {
                            given[at].push((plain_number, number));
                        }
                    }
                    2 => {
                        let first = (!row.is_empty()).then(|| row.remove(0).1);
                        assert_eq!(table.take_first(side), first);
                    }
                    3 => {
                        let Some((plain_number, number)) = old else {
                            continue;
                        };
                        let place = row.iter().position(|(other, _)| *other == plain_number);
                        assert_eq!(table.remove(side, number), place.map(|at| row.remove(at).1));
                        given[at].retain(|(other, _)| *other != plain_number);
                    }
                    _ if random(4) == 0 => {
                        let mut all = Vec::new();
                        table.take_all(side).wake(|value| all.push(value));
                        assert_eq!(
                            all,
                            row.drain(..).map(|(_, value)| value).collect::<Vec<_>>()
                        );
                    }
                    _ => {}
                }
                for side in [Side::Read, Side::Write] {
                    assert_eq!(table.is_empty(side), plain.rows[side as usize].is_empty());
                }
            }
        }
    }

    #[test]
    fn numbers_start_again() {
        let last = Number(NonZeroU32::MAX);
        assert_eq!(last.next(), Number::FIRST);
        assert!(last.is_before(last.next()) && !last.next().is_before(last));
    }
}
