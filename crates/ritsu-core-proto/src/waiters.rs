//! The rows of waiters of a source, one for reading and one for writing.
//!
//! Each row is a sequence of numbers in ascending order, each with a value. The two forms of
//! [`Table`] only save memory. A test compares it with plain sequences.
use crate::readiness::Side;
use std::{
    collections::VecDeque,
    num::{NonZeroU32, NonZeroU64},
};
#[cfg(verus_only)]
use vstd::prelude::*;

/// The name of a waiter among those of its side. Never given again.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number(NonZeroU64);

impl Number {
    fn next(self) -> Self {
        // Nobody can count to the end.
        Self(self.0.saturating_add(1))
    }
}
impl From<NonZeroU32> for Number {
    fn from(short: NonZeroU32) -> Self {
        Self(short.into())
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub struct Line<W> {
    last: Number,
    waiting: VecDeque<(Number, W)>,
}

/// One waiter of each side needs no memory. Its number is the last one that was given.
///
/// Short numbers keep a source small. The last short one is for those that wait alone, who have
/// no ticket, so it can come again. Before anybody else would get it, the table changes its form
/// for good, and numbers go on with 64 bits.
#[cfg_attr(verus_only, verus_verify)]
pub enum Table<W> {
    Few {
        waiting: [Option<W>; 2],
        last: [NonZeroU32; 2],
    },
    Many(Box<[Line<W>; 2]>),
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Table<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.values(0).len() == 0, out.values(1).len() == 0))]
    pub(crate) fn empty(initial: NonZeroU32) -> Self {
        Self::Few {
            waiting: [None, None],
            last: [initial; 2],
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.values(side as int).len() == 0)))]
    #[allow(clippy::len_zero)] // vstd specifies VecDeque::len, not is_empty.
    pub(crate) fn is_empty(&self, side: Side) -> bool {
        match self {
            Self::Few { waiting, .. } => waiting[side as usize].is_none(),
            Self::Many(lines) => lines[side as usize].waiting.len() == 0,
        }
    }
}

impl<W> Table<W> {
    fn lines(&mut self) -> &mut [Line<W>; 2] {
        if let Self::Few { waiting, last } = self {
            let mut line = |side: usize| {
                let last = Number::from(last[side]);
                let waiter = waiting[side].take().map(|waiter| (last, waiter));
                Line {
                    last,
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
            Self::Few { waiting, last } => {
                // An old ticket must not name this one.
                let last = &mut last[side as usize];
                *last = last.saturating_add(1);
                waiting[side as usize].replace(waiter)
            }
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
            let next = last.saturating_add(1);
            if slot.is_none() && next < NonZeroU32::MAX {
                *last = next;
                return (next.into(), slot.replace(waiter));
            }
            if slot.is_some() && number == Some((*last).into()) {
                return ((*last).into(), slot.replace(waiter));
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
            Self::Few { waiting, last } if Number::from(last[side as usize]) == number => {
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
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Table<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.values() == old(self).values(side as int),
        final(self).drained(old(self), side as int, out),
        final(self).values(side as int).len() == 0,
        final(self).values(1 - side as int) == old(self).values(1 - side as int),
    ))]
    pub(crate) fn take_all(&mut self, side: Side) -> Woken<W> {
        match self {
            Self::Few { waiting, .. } => {
                let only = waiting[side as usize].take();
                match only {
                    None => Woken::Nobody,
                    Some(waiter) => Woken::One(waiter),
                }
            }
            Self::Many(lines) => {
                let mut all = VecDeque::new();
                std::mem::swap(&mut all, &mut lines[side as usize].waiting);
                Woken::All(all)
            }
        }
    }
}

impl<W> Default for Table<W> {
    fn default() -> Self {
        Self::empty(NonZeroU32::MIN)
    }
}

/// Waiters that an edge took out of the table. Nobody else will wake them.
#[must_use = "nobody else wakes them"]
#[cfg_attr(verus_only, verus_verify)]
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

#[cfg(verus_only)]
verus! {
impl<W> Table<W> {
    pub closed spec fn drained(&self, before: &Self, side: int, batch: Woken<W>) -> bool {
        match (before, self) {
            (Self::Few { last: a, .. }, Self::Few { last: b, .. }) => a == b,
            (Self::Many(a), Self::Many(b)) => {
                &&& b[side].last == a[side].last
                &&& b[1 - side] == a[1 - side]
                &&& batch == Woken::All(a[side].waiting)
            },
            _ => false,
        }
    }
    pub closed spec fn values(&self, side: int) -> Seq<W> {
        match self {
            Self::Few { waiting, .. } => match waiting[side] {
                Some(w) => seq![w], None => Seq::empty(),
            },
            Self::Many(lines) => lines[side].waiting@.map_values(|entry: (Number, W)| entry.1),
        }
    }
}
impl<W> Woken<W> {
    pub closed spec fn values(&self) -> Seq<W> {
        match self {
            Self::Nobody => Seq::empty(), Self::One(w) => seq![*w],
            Self::All(row) => row@.map_values(|entry: (Number, W)| entry.1),
        }
    }
}
}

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
        for round in 0..if cfg!(miri) { 30 } else { 3000 } {
            // Half of them reach the end of the short numbers.
            let mut table = if round % 2 == 0 {
                Table::default()
            } else {
                after(u32::MAX - random(20))
            };
            // Nobody has the number of one that waits alone.
            let mut rows: [Vec<(Option<Number>, u32)>; 2] = Default::default();
            // All numbers that were given, in or out of the row.
            let mut given: [Vec<Number>; 2] = Default::default();
            for value in 0..random(40) {
                let side = [Side::Read, Side::Write][random(2) as usize];
                let (row, given) = (&mut rows[side as usize], &mut given[side as usize]);
                let old = (!given.is_empty() && random(2) == 0)
                    .then(|| given[random(given.len() as u32) as usize]);
                let place = old.and_then(|old| {
                    let mut numbers = row.iter().map(|(number, _)| *number);
                    numbers.position(|number| number == Some(old))
                });
                match (random(5), old) {
                    (0 | 1, _) => {
                        let (number, replaced) = table.put(side, old, value);
                        if let Some(at) = place {
                            assert_eq!(Some(number), row[at].0);
                            let before = std::mem::replace(&mut row[at].1, value);
                            assert_eq!(replaced, Some(before));
                        } else {
                            assert!(replaced.is_none() && !given.contains(&number));
                            row.push((Some(number), value));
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
                    (4, _) => {
                        let replaced = row.pop().map(|(_, value)| value);
                        assert_eq!(table.put_alone(side, value), replaced);
                        row.push((None, value));
                    }
                    _ => {}
                }
                for side in [Side::Read, Side::Write] {
                    assert_eq!(table.is_empty(side), rows[side as usize].is_empty());
                }
            }
        }
    }

    /// A table without waiters that has given this number last.
    fn after<W>(last: u32) -> Table<W> {
        Table::Few {
            waiting: [None, None],
            last: [NonZeroU32::new(last).unwrap(); 2],
        }
    }

    /// Whoever keeps a ticket for 2^32 other waits must not reach the waiter of somebody else.
    #[test]
    fn an_old_number_never_names_a_later_waiter() {
        let (old, _) = Table::default().put(Side::Read, None, 0);
        let mut table = after(u32::MAX - 1);
        for value in 1..9 {
            let (number, _) = table.put(Side::Read, None, value);
            assert_ne!(number, old, "after {value} more");
            assert_eq!(table.remove(Side::Read, old), None);
            table
                .take_all(Side::Read)
                .wake(|own| assert_eq!(own, value));
        }
    }
}
