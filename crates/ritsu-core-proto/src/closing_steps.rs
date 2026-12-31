#[cfg(verus_only)]
use vstd::prelude::*;

/// How far the end of a runtime is. The order is the order of `Phase::raise`.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Tasks are accepted.
    Open,
    /// Refuse admission but let existing tasks run.
    Refusing,
    /// Stop polling and finish refusing admission before cancelling.
    Stopping,
    /// What is left is cancelled.
    Ending,
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures (out is Open) == (word == 0), (out is Refusing) == (word == 1),
        (out is Stopping) == (word == 2), (out is Ending) == (word >= 3),
))]
fn decode(word: u8) -> Stage {
    match word {
        0 => Stage::Open,
        1 => Stage::Refusing,
        2 => Stage::Stopping,
        _ => Stage::Ending,
    }
}

impl Stage {
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out == (self is Stopping || self is Ending),
    ))]
    pub(crate) fn stops_polling(self) -> bool {
        matches!(self, Self::Stopping | Self::Ending)
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out == (self is Stopping || self is Ending || (self is Refusing && may_tell)),
    ))]
    pub(crate) fn leave_park(self, may_tell: bool) -> bool {
        self.stops_polling() || (matches!(self, Self::Refusing) && may_tell)
    }
}

impl<T: Clone> Roll<T> {
    /// List it and return its place, or give it back.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(self).size() < u32::MAX, old(self).live.capacity_left(),
        ensures final(self).valid(), final(self).same_flags(old(self)),
            out.is_err() == (old(self).ending || (old(self).refusing && kind == Kind::Task)),
            match out {
                Err(back) => back == member && *final(self) == *old(self),
                Ok(i) => final(self).size() == old(self).size() + 1
                    && old(self).live.at(i).is_none() && final(self).live.at(i) == Some(member)
                    && forall|j:u32| j != i ==> final(self).live.at(j) == old(self).live.at(j),
            },
    ))]
    pub fn admit(&mut self, member: T, kind: Kind) -> Result<u32, T> {
        if self.refusing {
            if self.ending || kind == Kind::Task {
                return Err(member);
            }
            self.left += 1;
        }
        let slot = self.live.insert(member);
        #[cfg(verus_only)]
        proof! { edit(&old(self).live, &self.live, slot, self.live.size()); }
        Ok(slot)
    }

    /// Take it off the list. Drop it after the lock.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).same_flags(old(self)),
            final(self).size() + (if out.0.is_some() { 1int } else { 0int }) == old(self).size(),
            out.1.0 == (out.0.is_some() && final(self).complete()),
            out.0 == old(self).live.at(place), final(self).live.at(place).is_none(),
            forall|j:u32| j != place ==> final(self).live.at(j) == old(self).live.at(j),
    ))]
    pub fn leave(&mut self, place: u32) -> (Option<T>, Toll) {
        let member = self.live.remove(place);
        #[cfg(verus_only)]
        proof! {
            edit(&old(self).live, &self.live, place, self.live.size());
            if place >= self.live.size() { old(self).live.outside(place); }
        }
        if self.refusing && member.is_some() {
            self.left -= 1;
            return (member, self.toll());
        }
        (member, Toll(false))
    }

    /// Accept no task any more.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).closed_from(old(self)), final(self).ending == old(self).ending,
            out.0 == final(self).complete(),
    ))]
    pub fn refuse(&mut self) -> Toll {
        if !self.refusing {
            self.refusing = true;
            self.left = self.count();
        }
        self.toll()
    }

    /// Accept nothing at all any more. From here on the list only gets shorter.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).closed_from(old(self)), final(self).ending,
            out.0 == final(self).complete(),
    ))]
    pub fn end(&mut self) -> Toll {
        let toll = self.refuse();
        self.ending = true;
        toll
    }

    /// The worker refuses pinned tasks and has none.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).pinned_gone,
            final(self).refusing == old(self).refusing, final(self).ending == old(self).ending,
            final(self).live == old(self).live, out.0 == final(self).complete(),
    ))]
    pub fn tell_pinned_gone(&mut self) -> Toll {
        self.pinned_gone = true;
        self.toll()
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.live.valid(), self.live.size() <= u32::MAX, ensures out == self.size()))]
    fn count(&self) -> usize {
        let (mut count, mut place) = (0, 0);
        #[cfg_attr(verus_only, verus_spec(
            invariant self.live.valid(), count <= place <= self.live.size() <= u32::MAX,
                count == occupied(&self.live, place as nat),
            decreases self.live.size() - place,
        ))]
        while place < self.live.places() {
            if self.live.get(place).is_some() {
                count += 1;
            }
            place += 1;
        }
        count
    }

    /// Nothing is left, and no task of a user comes any more.
    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), ensures out == self.complete()))]
    pub fn is_done(&self) -> bool {
        self.refusing && self.pinned_gone && self.left == 0
    }

    /// How many are listed. Call [`Self::refuse`] first.
    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), self.refusing, ensures out == self.size()))]
    pub fn left(&self) -> usize {
        self.left
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), ensures out.0 == self.complete()))]
    fn toll(&self) -> Toll {
        Toll(self.is_done())
    }
}

impl Waiting {
    #[inline]
    #[cfg_attr(verus_only, verus_spec(previous =>
        requires old(self).valid(),
            old(number).is_none() ==> old(self).next < u64::MAX,
            old(number).is_some() ==> 0 < old(number).unwrap() <= old(self).next,
        ensures final(self).valid(), final(number).is_some(),
            final(self).next == old(self).next + (if old(number).is_none() { 1int } else { 0int }),
            final(number).unwrap() == (if old(number).is_some() { old(number).unwrap() } else { final(self).next }),
            final(self).wakers@ == old(self).wakers@.insert(final(number).unwrap(), waker),
            previous == (if old(self).wakers@.contains_key(final(number).unwrap()) {
                Some(old(self).wakers@[final(number).unwrap()])
            } else { None }),
            old(number).is_none() ==> previous.is_none(),
    ))]
    fn register(&mut self, number: &mut Option<u64>, waker: Waker) -> Option<Waker> {
        let id = match *number {
            Some(id) => id,
            None => {
                self.next += 1;
                *number = Some(self.next);
                self.next
            }
        };
        self.wakers.insert(id, waker)
    }

    #[inline]
    #[cfg_attr(verus_only, verus_spec(batch =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).next == old(self).next,
            batch@ == old(self).wakers@, btree_map_wf(&batch),
            forall|k: u64| !final(self).wakers@.contains_key(k),
    ))]
    fn detach(&mut self) -> BTreeMap<u64, Waker> {
        let mut batch = BTreeMap::new();
        std::mem::swap(&mut self.wakers, &mut batch);
        batch
    }
}

/// D resumes at the first roll not yet seen done, still under the bell lock.
#[inline]
#[cfg_attr(verus_only, verus_spec(ready =>
    requires *old(passed) <= rolls.reads()@.len(),
    ensures *old(passed) <= *final(passed) <= rolls.reads()@.len(),
        ready == (*final(passed) == rolls.reads()@.len()),
        !ready ==> !rolls.reads()@[*final(passed) as int],
        forall|i: int| *old(passed) <= i < *final(passed) ==> rolls.reads()@[i],
))]
fn advance<D: Rolls>(rolls: &D, passed: &mut usize) -> bool {
    #[cfg_attr(verus_only, verus_spec(
        invariant *old(passed) <= *passed <= rolls.reads()@.len(),
            forall|i: int| *old(passed) <= i < *passed ==> rolls.reads()@[i],
        decreases rolls.reads()@.len() - *passed,
    ))]
    while *passed < rolls.count() {
        if !observed(rolls, *passed) {
            return false;
        }
        *passed += 1;
    }
    true
}

/// E4: how many tasks are listed at all rolls together. After the refusal no task of a user is added,
/// so none is left once this is zero, although it looks at one roll after another.
#[cfg_attr(verus_only, verus_spec(left =>
    ensures left == 0 <==> forall|i: int| 0 <= i < rolls.sizes()@.len() ==> rolls.sizes()@[i] == 0,
))]
pub(crate) fn remaining<D: Rolls>(rolls: &D) -> usize {
    let (mut left, mut at) = (0usize, 0);
    #[cfg_attr(verus_only, verus_spec(
        invariant at <= rolls.sizes()@.len(),
            left == 0 <==> forall|i: int| 0 <= i < at ==> rolls.sizes()@[i] == 0,
        decreases rolls.sizes()@.len() - at,
    ))]
    while at < rolls.count() {
        left = left.saturating_add(listed(rolls, at));
        at += 1;
    }
    left
}
