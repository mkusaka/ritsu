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

#[inline]
#[cfg_attr(verus_only, verus_spec(
    ensures final(word).value == if old(word).value < to as u8 { to as u8 } else { old(word).value },
))]
fn raise_phase(word: &mut PhaseWord<'_>, to: Stage) {
    word.fetch_max(to as u8, SeqCst);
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

// Pinned members are counted from admission, not first at refusal.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(live).valid(), old(live).capacity_left(), old(live).size() <= u32::MAX,
        count == occupied(old(live),old(live).size()), count < usize::MAX,
    ensures final(live).valid(), final(live).at(out.0) == Some(member), old(live).at(out.0).is_none(),
        out.1 == count + 1, out.1 == occupied(final(live),final(live).size()),
        forall|i:u32| i != out.0 ==> final(live).at(i) == old(live).at(i),
))]
pub(crate) fn pin_member<T>(live: &mut Slab<T>, count: usize, member: T) -> (u32, usize) {
    let slot = live.insert(member);
    #[cfg(verus_only)]
    proof! { edit(old(live), live, slot, live.size()); }
    (slot, count + 1)
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(live).valid(), old(live).size() <= u32::MAX, old(live).at(slot).is_some(),
        count == occupied(old(live),old(live).size()),
    ensures final(live).valid(), final(live).at(slot).is_none(), out.0 == old(live).at(slot),
        out.1 + 1 == count, out.1 == occupied(final(live),final(live).size()),
        forall|i:u32| i != slot ==> final(live).at(i) == old(live).at(i),
))]
pub(crate) fn unpin_member<T>(live: &mut Slab<T>, count: usize, slot: u32) -> (Option<T>, usize) {
    let member = live.remove(slot);
    #[cfg(verus_only)]
    proof! {
        if slot >= live.size() { old(live).outside(slot); }
        edit(old(live), live, slot, live.size());
    }
    (member, count - 1)
}

#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(roll).valid(),
    ensures final(roll).valid(), out.is_some() == done,
        done ==> final(roll).pinned_gone && out.unwrap().0 == final(roll).complete(),
        !done ==> *final(roll) == *old(roll), final(roll).live == old(roll).live,
        final(roll).ending == old(roll).ending, final(roll).refusing == old(roll).refusing,
))]
pub(crate) fn retirement_toll<T: Clone>(roll: &mut Roll<T>, done: bool) -> Option<Toll> {
    if done { Some(roll.tell_pinned_gone()) } else { None }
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
            final(self).live.size() == old(self).live.size(),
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

    /// A full portion advances the cursor. A short one has reached the end.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.valid(), last is Some ==> last->0 < self.live.size(),
            forall|v:&T| #[trigger] duplicate.requires((v,)),
            forall|v:&T,t:T| #[trigger] duplicate.ensures((v,),t) ==> *v == t,
        ensures out@.len() <= most,
            forall|j:int,k:int| 0 <= j < k < out@.len() ==> #[trigger] out@[j].0 < #[trigger] out@[k].0,
            forall|j:int| 0 <= j < out@.len() ==> self.live.at(#[trigger] out@[j].0) == Some(out@[j].1)
                && (last is None || out@[j].0 > last->0) && out@[j].0 < self.live.size(),
            forall|i:u32| (last is None || i > last->0) && i < self.live.size()
                && (out@.len() < most || (out@.len() > 0 && i <= out@.last().0))
                && #[trigger] self.live.at(i).is_some() ==> out@.contains((i,self.live.at(i)->0)),
    ))]
    pub(crate) fn scan(&self, last: Option<u32>, most: usize, duplicate: impl Fn(&T) -> T) -> Vec<(u32, T)> {
        let mut found = Vec::new();
        let mut place = match last {
            Some(i) => i + 1,
            None => 0,
        };
        #[cfg_attr(verus_only, verus_spec(
            invariant self.valid(), place <= self.live.size(), found@.len() <= most,
                forall|v:&T| #[trigger] duplicate.requires((v,)),
                forall|v:&T,t:T| #[trigger] duplicate.ensures((v,),t) ==> *v == t,
                last is Some ==> last->0 < place,
                forall|j:int,k:int| 0 <= j < k < found@.len() ==> #[trigger] found@[j].0 < #[trigger] found@[k].0,
                forall|j:int| 0 <= j < found@.len() ==> self.live.at(#[trigger] found@[j].0) == Some(found@[j].1)
                    && (last is None || found@[j].0 > last->0) && found@[j].0 < place,
                forall|i:u32| (last is None || i > last->0) && i < place
                    && #[trigger] self.live.at(i).is_some() ==> found@.contains((i,self.live.at(i)->0)),
            decreases self.live.size() - place,
        ))]
        while found.len() < most && place < self.live.places() {
            #[cfg(verus_only)]
            proof_decl! { let ghost before = found@; }
            if let Some(member) = self.live.get(place) {
                let copy = duplicate(member);
                found.push((place, copy));
                #[cfg(verus_only)]
                proof! {
                    assert(copy == *member);
                    assert(found@[before.len() as int] == (place, *member));
                    assert forall|i:u32| (last is None || i > last->0) && i < place
                        && #[trigger] self.live.at(i).is_some() implies found@.contains((i,self.live.at(i)->0)) by {
                        let x = (i,self.live.at(i)->0);
                        assert(before.contains(x));
                        let j = choose|j:int| 0 <= j < before.len() && before[j] == x;
                        assert(found@[j] == x);
                    }
                }
            }
            place += 1;
        }
        found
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
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).next == old(self).next,
            final(self).wakers@ == old(self).wakers@.remove(number),
            out == (if old(self).wakers@.contains_key(number) { Some(old(self).wakers@[number]) } else { None }),
    ))]
    fn withdraw(&mut self, number: u64) -> Option<Waker> {
        self.wakers.remove(&number)
    }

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

/// The last worker completes driver close before registering its own exit.
#[cfg_attr(verus_only, verus_spec(last =>
    requires exited@.len() < workers,
    ensures last == (exited@.len() + 1 == workers),
))]
pub(crate) fn is_last(exited: &[usize], workers: usize) -> bool {
    exited.len() + 1 == workers
}

/// Ordinary external shutdown. A deadline only ends the wait, not the accounting.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_ok() == (stuck@.len() == 0 && (forall|i:int| 0 <= i < rolls.sizes()@.len() ==> rolls.sizes()@[i] == 0)),
        out is Err ==> (out->Err_0 == 0 <==> forall|i:int| 0 <= i < rolls.sizes()@.len() ==> rolls.sizes()@[i] == 0),
))]
pub(crate) fn account<D: Rolls>(rolls: &D, stuck: &[usize]) -> Result<(), usize> {
    let tasks = remaining(rolls);
    if stuck.is_empty() && tasks == 0 {
        Ok(())
    } else {
        Err(tasks)
    }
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
