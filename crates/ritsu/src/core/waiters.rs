//! The rows of waiters of a source, one for reading and one for writing.
//!
//! Each row is a sequence of numbers in ascending order, each with a value. The two forms of
//! [`Table`] only save memory. A test compares it with plain sequences.
use crate::moving_core::readiness::Side;
use std::{
    collections::VecDeque,
    num::{NonZeroU32, NonZeroU64},
};
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::iter::IteratorSpec};

/// The name of a waiter among those of its side. Never given again.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number(NonZeroU64);

#[cfg_attr(verus_only, verus_verify)]
impl Number {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.0@ == if self.0@ < u64::MAX { self.0@ + 1 } else { self.0@ as int }))]
    fn next(self) -> Self {
        Self(NonZeroU64::new(self.0.get().saturating_add(1)).unwrap())
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == wide(short), out.0@ == short@))]
    fn widen(short: NonZeroU32) -> Self {
        #[cfg(verus_only)]
        proof! { broadcast use vstd::std_specs::nonzero::group_nonzero_axioms; assert(short@ != 0); }
        Self(NonZeroU64::new(u64::from(short.get())).unwrap())
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures out@ == if n@ < u32::MAX { n@ + 1 } else { n@ as int }))]
fn next_short(n: NonZeroU32) -> NonZeroU32 {
    NonZeroU32::new(n.get().saturating_add(1)).unwrap()
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(slot), *final(slot) == value))]
fn exchange_waiter<T>(slot: &mut T, mut value: T) -> T {
    std::mem::swap(slot, &mut value);
    value
}

#[cfg_attr(verus_only, verus_verify)]
pub struct Line<W> {
    last: Number,
    waiting: VecDeque<(Number, W)>,
    #[cfg(all(unix, not(ritsu_core_model)))]
    _held: Option<super::readiness::Held>,
}

// A seat occupies the unused write slot until a writer or second reader needs it.
#[cfg_attr(verus_only, verus_verify)]
pub struct Inline<W>(Slot<W>);

#[cfg_attr(verus_only, verus_verify)]
enum Slot<W> {
    Waiting(W),
    Empty(#[cfg(all(unix, not(ritsu_core_model)))] Option<super::readiness::Held>),
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Inline<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.value() == None, !out.seated()))]
    const fn empty() -> Self {
        #[cfg(all(unix, not(ritsu_core_model)))]
        {
            Self(Slot::Empty(None))
        }
        #[cfg(not(all(unix, not(ritsu_core_model))))]
        {
            Self(Slot::Empty())
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.seated()))]
    fn has_seat(&self) -> bool {
        #[cfg(all(unix, not(ritsu_core_model)))]
        {
            matches!(self.0, Slot::Empty(Some(_)))
        }
        #[cfg(not(all(unix, not(ritsu_core_model))))]
        {
            false
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.value() == None)))]
    fn is_none(&self) -> bool {
        matches!(self.0, Slot::Empty(..))
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == old(self).value(), final(self).value() == None,
        final(self).seated() == old(self).seated()))]
    fn take(&mut self) -> Option<W> {
        if self.is_none() {
            return None;
        }
        match exchange_waiter(self, Self::empty()).0 {
            Slot::Waiting(waiter) => Some(waiter),
            Slot::Empty(..) => unreachable!("waiter present"),
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => requires !old(self).seated(),
        ensures out == old(self).value(), final(self).value() == Some(waiter), !final(self).seated()))]
    fn put(&mut self, waiter: W) -> Option<W> {
        match exchange_waiter(self, Self(Slot::Waiting(waiter))).0 {
            Slot::Waiting(old) => Some(old),
            Slot::Empty(..) => None,
        }
    }
}

/// One waiter of each side needs no memory. Its number is the last one that was given.
///
/// Short numbers keep a source small. The last short one is for those that wait alone, who have
/// no ticket, so it can come again. Before anybody else would get it, the table changes its form
/// for good, and numbers go on with 64 bits.
#[cfg_attr(verus_only, verus_verify)]
pub enum Table<W> {
    Few {
        waiting: [Inline<W>; 2],
        last: [NonZeroU32; 2],
    },
    Many(Box<[Line<W>; 2]>),
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Table<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.values(0).len() == 0, out.values(1).len() == 0,
        out.entries(0).len() == 0, out.entries(1).len() == 0))]
    pub(crate) fn empty(initial: NonZeroU32) -> Self {
        Self::Few {
            waiting: [Inline::empty(), Inline::empty()],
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

#[cfg_attr(verus_only, verus_verify)]
impl<W> Line<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.last == wide(short), out.waiting@ == inline(wide(short), waiter),
    ))]
    fn promote(short: NonZeroU32, waiter: Option<W>) -> Self {
        let last = Number::widen(short);
        let mut waiting = VecDeque::with_capacity(usize::from(waiter.is_some()));
        if let Some(waiter) = waiter {
            waiting.push_back((last, waiter));
        }
        Self {
            last,
            waiting,
            #[cfg(all(unix, not(ritsu_core_model)))]
            _held: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures match out {
        None => absent(self.waiting@, number),
        Some(i) => found(self.waiting@, number, i as int),
    }))]
    fn position(&self, number: Number) -> Option<usize> {
        let mut iter = self.waiting.iter();
        let mut i = 0usize;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= self.waiting@.len() <= usize::MAX,
                iter.remaining() == self.waiting@.as_ref().skip(i as int),
                forall|j: int| 0 <= j < i ==> (#[trigger] self.waiting@[j]).0.0@ != number.0@,
            decreases self.waiting@.len() - i,
        ))]
        loop {
            let (other, _) = iter.next()?;
            #[cfg(verus_only)]
            proof! {
                let q = self.waiting@;
                assert(*q.as_ref()[i as int] == q[i as int]);
                assert(iter.remaining() =~= q.as_ref().skip(i + 1));
            }
            if other.0.get() == number.0.get() {
                return Some(i);
            }
            i += 1;
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Table<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        forall|s: int| 0 <= s < 2 ==> (#[trigger] out[s]).waiting@ == old(self).entries(s) && out[s].last == old(self).high(s),
        match *final(self) { Self::Many(lines) => *lines == *final(out), _ => false },
    ))]
    fn lines(&mut self) -> &mut [Line<W>; 2] {
        if let Self::Few { waiting, last } = self {
            let read = Line::promote(last[0], waiting[0].take());
            let write = Line::promote(last[1], waiting[1].take());
            #[cfg(all(unix, not(ritsu_core_model)))]
            let write = match &mut waiting[1].0 {
                Slot::Empty(held) => Line {
                    _held: held.take(),
                    ..write
                },
                Slot::Waiting(_) => write,
            };
            *self = Self::Many(Box::new([read, write]));
        }
        match self {
            Self::Many(lines) => lines,
            Self::Few { .. } => unreachable!("changed above"),
        }
    }

    /// The only waiter of this side. One that is still there belongs to a future that was
    /// forgotten.
    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).alone(old(self), side as int, waiter, out),
        final(self).values(side as int).len() > 0,
        final(self).same(old(self), 1 - side as int),
    ))]
    pub(crate) fn put_alone(&mut self, side: Side, waiter: W) -> Option<W> {
        if let Self::Few { waiting, last } = self {
            if !waiting[side as usize].has_seat() {
                // An old ticket must not name this one.
                let last = &mut last[side as usize];
                #[cfg(verus_only)]
                proof! {
                    let q = old(self).entries(side as int);
                    if q.len() > 0 { assert(q.drop_last() =~= Seq::empty()); }
                }
                *last = next_short(*last);
                return waiting[side as usize].put(waiter);
            }
        }
        let line = &mut self.lines()[side as usize];
        // Dropping others here would run user code under the lock. They stay until the next edge.
        let old = line.waiting.pop_back();
        line.last = line.last.next();
        line.waiting.push_back((line.last, waiter));
        let (_, replaced) = old?;
        Some(replaced)
    }

    /// Replace the waiter of this number if it is still there. Otherwise add one at the end.
    /// Returns its number and the waiter that it replaces.
    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).stored(old(self), side as int, number, waiter, out),
        final(self).values(side as int).len() > 0,
        final(self).same(old(self), 1 - side as int),
    ))]
    pub(crate) fn put(
        &mut self,
        side: Side,
        number: Option<Number>,
        waiter: W,
    ) -> (Number, Option<W>) {
        if let Self::Few { waiting, last } = self {
            let (slot, last) = (&mut waiting[side as usize], &mut last[side as usize]);
            let next = next_short(*last);
            if slot.is_none() && !slot.has_seat() && next.get() < u32::MAX {
                *last = next;
                return (Number::widen(next), slot.put(waiter));
            }
            if let Some(own) = number {
                if !slot.is_none() && own.0.get() == u64::from(last.get()) {
                    #[cfg(verus_only)]
                    proof! {
                        let q = old(self).entries(side as int);
                        assert(found(q, own, 0));
                        assert(q.update(0, (q[0].0, waiter)) =~= seq![(q[0].0, waiter)]);
                    }
                    return (own, slot.put(waiter));
                }
            }
        }
        let lines = self.lines();
        #[cfg(verus_only)]
        proof! {
            let s = side as int;
            assert(lines[s].waiting@ == old(self).entries(s));
            assert(lines[1 - s].waiting@ == old(self).entries(1 - s));
        }
        let line = &mut lines[side as usize];
        if let Some(own) = number {
            if let Some(i) = line.position(own) {
                return (own, Some(exchange_waiter(&mut line.waiting[i].1, waiter)));
            }
        }
        line.last = line.last.next();
        line.waiting.push_back((line.last, waiter));
        (line.last, None)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).removed(old(self), side as int, number, out),
        final(self).values(side as int).len() <= old(self).values(side as int).len(),
        final(self).same(old(self), 1 - side as int),
    ))]
    pub(crate) fn remove(&mut self, side: Side, number: Number) -> Option<W> {
        match self {
            Self::Few { waiting, last } => {
                if u64::from(last[side as usize].get()) == number.0.get() {
                    #[cfg(verus_only)]
                    proof! {
                        let q = old(self).entries(side as int);
                        if q.len() != 0 {
                            assert(found(q, number, 0));
                            assert(q.remove(0) =~= Seq::empty());
                        }
                    }
                    let taken = waiting[side as usize].take();
                    #[cfg(verus_only)]
                    proof! { assert(self.removed(old(self), side as int, number, taken)); }
                    taken
                } else {
                    #[cfg(verus_only)]
                    proof! { assert(self.removed(old(self), side as int, number, None)); }
                    None
                }
            }
            Self::Many(lines) => {
                let line = &mut lines[side as usize];
                let at = line.position(number)?;
                let (_, waiter) = line.waiting.remove(at)?;
                #[cfg(verus_only)]
                proof! {
                    let q = old(self).entries(side as int);
                    assert(found(q, number, at as int));
                    assert(self.entries(side as int) == q.remove(at as int));
                    assert(self.removed(old(self), side as int, number, Some(waiter)));
                }
                Some(waiter)
            }
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Table<W> {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.values() =~= old(self).values(side as int),
        final(self).drained(old(self), side as int, out),
        final(self).entries(side as int).len() == 0,
        final(self).high(side as int) == old(self).high(side as int),
        final(self).same(old(self), 1 - side as int),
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
                let waiting = &mut lines[side as usize].waiting;
                // Keep a small single-waiter buffer, but release large queues with the batch.
                if waiting.len() <= 1 && waiting.capacity() <= 4 {
                    return match waiting.pop_front() {
                        Some((_, waiter)) => Woken::One(waiter),
                        None => Woken::Nobody,
                    };
                }
                let mut all = VecDeque::new();
                std::mem::swap(&mut all, waiting);
                Woken::All(all)
            }
        }
    }
}

#[cfg(all(unix, not(ritsu_core_model)))]
impl<W> Table<W> {
    pub(crate) fn holding(held: super::readiness::Held) -> Self {
        Self::Few {
            waiting: [Inline::empty(), Inline(Slot::Empty(Some(held)))],
            last: [NonZeroU32::MIN; 2],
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
// Allocation capacity is not part of the waiter history. The proof covers both branches.
pub assume_specification<T, A: std::alloc::Allocator>
    [VecDeque::<T, A>::capacity] (_queue: &VecDeque<T, A>) -> usize;
spec fn wide(n: NonZeroU32) -> Number {
    Number(vstd::std_specs::nonzero::nonzero_from_primitive(n@ as u64))
}
spec fn inline<W>(last: Number, slot: Option<W>) -> Seq<(Number, W)> {
    match slot { Some(w) => seq![(last, w)], None => Seq::empty() }
}
impl Number {
    pub closed spec fn ticket_id(self) -> u64 { self.0@ }
}
pub open spec fn absent<W>(q: Seq<(Number, W)>, n: Number) -> bool {
    forall|j: int| 0 <= j < q.len() ==> (#[trigger] q[j]).0.ticket_id() != n.ticket_id()
}
pub open spec fn found<W>(q: Seq<(Number, W)>, n: Number, i: int) -> bool {
    &&& 0 <= i < q.len()
    &&& q[i].0.ticket_id() == n.ticket_id()
    &&& forall|j: int| 0 <= j < i ==> (#[trigger] q[j]).0.ticket_id() != n.ticket_id()
}
impl<W> Inline<W> {
    closed spec fn value(&self) -> Option<W> {
        match self.0 { Slot::Waiting(w) => Some(w), Slot::Empty(..) => None }
    }
    pub closed spec fn seated(&self) -> bool {
        #[cfg(all(unix, not(ritsu_core_model)))]
        { match &self.0 { Slot::Empty(held) => held is Some, Slot::Waiting(_) => false } }
        #[cfg(not(all(unix, not(ritsu_core_model))))]
        { false }
    }
}
impl<W> Table<W> {
    pub closed spec fn high(&self, s: int) -> Number {
        match self { Self::Few { last, .. } => wide(last[s]), Self::Many(lines) => lines[s].last }
    }
    pub closed spec fn entries(&self, s: int) -> Seq<(Number, W)> {
        match self {
            Self::Few { waiting, last } => inline(wide(last[s]), waiting[s].value()),
            Self::Many(lines) => lines[s].waiting@,
        }
    }
    pub open spec fn same(&self, before: &Self, s: int) -> bool {
        &&& *before is Many ==> *self is Many
        &&& self.high(s) == before.high(s)
        &&& self.entries(s) == before.entries(s)
        &&& self.values(s) == before.values(s)
    }
    pub open spec fn alone(&self, before: &Self, s: int, w: W, old: Option<W>) -> bool {
        let q = before.entries(s);
        let top = before.high(s).ticket_id();
        let max = match before {
            Self::Few { waiting, .. } if !waiting[s].seated() => u32::MAX as u64,
            _ => u64::MAX,
        };
        &&& before is Few ==> q.len() <= 1 && top <= u32::MAX
        &&& self.high(s).ticket_id() == (if top < max { top + 1 } else { top as int })
        &&& old == (if q.len() == 0 { None } else { Some(q.last().1) })
        &&& self.entries(s) =~= (if q.len() == 0 { q } else { q.drop_last() }).push((self.high(s), w))
    }
    pub open spec fn stored(&self, before: &Self, s: int, ticket: Option<Number>, w: W, out: (Number, Option<W>)) -> bool {
        let q = before.entries(s);
        let top = before.high(s).ticket_id();
        match out.1 {
            None => {
                &&& ticket is Some ==> absent(q, ticket->0)
                &&& out.0 == self.high(s)
                &&& out.0.ticket_id() == (if top < u64::MAX { top + 1 } else { top as int })
                &&& self is Few ==> out.0.ticket_id() < u32::MAX
                &&& self.entries(s) == q.push((out.0, w))
            },
            Some(v) => {
                &&& ticket == Some(out.0)
                &&& self.high(s) == before.high(s)
                &&& exists|i: int| #[trigger] found(q, out.0, i) && q[i].1 == v
                    && self.entries(s) == q.update(i, (q[i].0, w))
            },
        }
    }
    pub open spec fn removed(&self, before: &Self, s: int, n: Number, out: Option<W>) -> bool {
        let q = before.entries(s);
        &&& self.high(s) == before.high(s)
        &&& match out {
            None => absent(q, n) && self.entries(s) == q,
            Some(v) => exists|i: int| #[trigger] found(q, n, i) && q[i].1 == v && self.entries(s) == q.remove(i),
        }
    }
    pub closed spec fn drained(&self, before: &Self, side: int, batch: Woken<W>) -> bool {
        match (before, self) {
            (Self::Few { last: a, .. }, Self::Few { last: b, .. }) => a == b,
            (Self::Many(a), Self::Many(b)) => {
                &&& b[side].last == a[side].last
                &&& b[1 - side] == a[1 - side]
                &&& (batch == Woken::All(a[side].waiting)
                    || a[side].waiting@.len() == 0 && batch == Woken::Nobody
                    || a[side].waiting@.len() == 1 && batch == Woken::One(a[side].waiting@[0].1))
            },
            _ => false,
        }
    }
    pub closed spec fn values(&self, side: int) -> Seq<W> {
        self.entries(side).map_values(|entry: (Number, W)| entry.1)
    }
}
impl<W> Woken<W> {
    pub open spec fn values(&self) -> Seq<W> {
        match self {
            Self::Nobody => Seq::empty(), Self::One(w) => seq![*w],
            Self::All(row) => row@.map_values(|entry: (Number, W)| entry.1),
        }
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<W> Woken<W> {
    /// Move the row into the driver's scratch or shutdown vector without calling user code.
    #[cfg_attr(verus_only, verus_spec(ensures final(batch)@ == old(batch)@ + self.values()))]
    pub(crate) fn append(self, batch: &mut Vec<W>) {
        match self {
            Self::Nobody => {}
            Self::One(value) => batch.push(value),
            Self::All(mut row) =>
            {
                #[cfg_attr(verus_only, verus_spec(
                    invariant batch@ + row@.map_values(|e: (Number, W)| e.1) == old(batch)@ + self.values(),
                    ensures batch@ == old(batch)@ + self.values(),
                    decreases row@.len(),
                ))]
                while let Some((_, value)) = row.pop_front() {
                    batch.push(value);
                    #[cfg(verus_only)]
                    proof! {
                        assert(batch@ + row@.map_values(|e: (Number, W)| e.1) =~= old(batch)@ + self.values());
                    }
                }
            }
        }
    }

    /// Outside the waiter lock and the source lock.
    #[cfg_attr(verus_only, verus_spec(
        with Tracked(sent): Tracked<&mut Ghost<Seq<W>>>
        requires forall|w: W| wake.requires((w,)),
        ensures final(sent)@ =~= old(sent)@ + self.values(),
            forall|i: int| 0 <= i < self.values().len() ==> wake.ensures((#[trigger] self.values()[i],), ()),
    ))]
    #[allow(clippy::len_zero)] // vstd specifies VecDeque::len, not is_empty.
    pub fn wake(self, mut wake: impl FnMut(W)) {
        match self {
            Self::Nobody => {}
            Self::One(waiter) => {
                wake(waiter);
                #[cfg(verus_only)]
                proof! {
                    assert(wake.ensures((waiter,), ()));
                    *sent = Ghost(sent@.push(waiter));
                }
            }
            Self::All(mut waiters) => {
                #[cfg(verus_only)]
                proof_decl! { let ghost sink = wake; }
                #[cfg_attr(verus_only, verus_spec(
                    invariant
                        wake == sink,
                        forall|w: W| wake.requires((w,)),
                        old(sent)@.len() <= sent@.len(),
                        sent@ + waiters@.map_values(|e: (Number, W)| e.1) == old(sent)@ + self.values(),
                        forall|j: int| old(sent)@.len() <= j < sent@.len() ==> wake.ensures((#[trigger] sent@[j],), ()),
                    decreases waiters@.len(),
                ))]
                while waiters.len() > 0 {
                    let (_, waiter) = waiters.pop_front().unwrap();
                    wake(waiter);
                    #[cfg(verus_only)]
                    proof! {
                        let prefix = sent@.push(waiter);
                        assert(prefix + waiters@.map_values(|e: (Number, W)| e.1) =~= old(sent)@ + self.values());
                        *sent = Ghost(prefix);
                    }
                }
                #[cfg(verus_only)]
                proof! {
                    assert(waiters@.len() == 0);
                    assert(waiters@.map_values(|e: (Number, W)| e.1) =~= Seq::<W>::empty());
                    assert(sent@ =~= old(sent)@ + self.values());
                    assert forall|i: int| 0 <= i < self.values().len() implies
                        wake.ensures((#[trigger] self.values()[i],), ()) by {
                        assert(sent@[old(sent)@.len() + i] == self.values()[i]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_keeps_the_inline_waiter_and_an_empty_other_row() {
        let mut table = Table::default();
        let (number, _) = table.put(Side::Read, None, 7u32);
        let lines = table.lines();
        assert_eq!(lines[0].waiting.front(), Some(&(number, 7)));
        assert!(lines[1].waiting.is_empty());
        assert_eq!(lines[0].waiting.capacity(), 1);
        assert_eq!(lines[1].waiting.capacity(), 0);
    }

    #[test]
    fn a_single_promoted_waiter_keeps_only_small_storage() {
        let mut read = Line::promote(NonZeroU32::MIN, None);
        read.waiting = VecDeque::with_capacity(4);
        let mut table = Table::Many(Box::new([read, Line::promote(NonZeroU32::MIN, None)]));
        for value in [1, 2] {
            assert!(table.put_alone(Side::Read, value).is_none());
            assert!(matches!(table.take_all(Side::Read), Woken::One(found) if found == value));
            assert!(matches!(table.take_all(Side::Read), Woken::Nobody));
            let Table::Many(lines) = &table else {
                panic!("promoted")
            };
            assert_eq!(lines[0].waiting.capacity(), 4);
        }
        let Table::Many(lines) = &mut table else {
            panic!("promoted")
        };
        lines[0].waiting.reserve_exact(8);
        table.put_alone(Side::Read, 3);
        assert!(matches!(table.take_all(Side::Read), Woken::All(row) if row.len() == 1));
        let Table::Many(lines) = &table else {
            panic!("promoted")
        };
        assert_eq!(lines[0].waiting.capacity(), 0);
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

    #[cfg(all(unix, not(ritsu_core_model)))]
    #[test]
    fn a_seat_survives_promotion_and_waiter_cancellation() {
        use super::super::readiness::{Held, Release};
        use std::sync::mpsc::{channel, TryRecvError};

        for promote in [None, Some(Side::Read), Some(Side::Write)] {
            let (release, returned) = channel();
            let mut table = Table::holding(Held(Release::new(move || release.send(()).unwrap())));
            let (first, _) = table.put(Side::Read, None, 1);
            assert!(matches!(table, Table::Few { .. }));
            if let Some(side) = promote {
                let (second, _) = table.put(side, None, 2);
                assert!(matches!(table, Table::Many(_)));
                assert_eq!(table.remove(side, second), Some(2));
            }
            assert_eq!(table.remove(Side::Read, first), Some(1));
            assert_eq!(returned.try_recv(), Err(TryRecvError::Empty));
            drop(table);
            assert_eq!(returned.try_recv(), Ok(()));
            assert_eq!(returned.try_recv(), Err(TryRecvError::Disconnected));
        }
    }

    /// A table without waiters that has given this number last.
    fn after<W>(last: u32) -> Table<W> {
        Table::empty(NonZeroU32::new(last).unwrap())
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
