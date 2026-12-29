#[cfg(verus_only)]
use vstd::prelude::*;

impl<T: Clone> Roll<T> {
    /// List it and return its place, or give it back.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(self).size() < u32::MAX, old(self).live.0@.len() < u32::MAX,
        ensures final(self).valid(), final(self).same_flags(old(self)),
            out.is_err() == (old(self).ending || (old(self).refusing && kind == Kind::Task)),
            match out {
                Err(back) => back == member && *final(self) == *old(self),
                Ok(_) => final(self).size() == old(self).size() + 1
                    && final(self).live.0@.contains(Some(member)),
            },
    ))]
    pub fn admit(&mut self, member: T, kind: Kind) -> Result<u32, T> {
        if self.refusing {
            if self.ending || kind == Kind::Task {
                return Err(member);
            }
            self.left += 1;
        }
        Ok(self.live.insert(member))
    }

    /// Take it off the list. Drop it after the lock.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).same_flags(old(self)),
            final(self).size() + (if out.0.is_some() { 1int } else { 0int }) == old(self).size(),
            out.1.0 == (out.0.is_some() && final(self).complete()),
    ))]
    pub fn leave(&mut self, place: u32) -> (Option<T>, Toll) {
        let member = self.live.remove(place);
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

    #[cfg_attr(verus_only, verus_spec(out => requires self.live.0@.len() <= u32::MAX, ensures out == self.size()))]
    fn count(&self) -> usize {
        let (mut count, mut place) = (0, 0);
        #[cfg_attr(verus_only, verus_spec(
            invariant count <= place <= self.live.0@.len() <= u32::MAX,
                count == occupied(self.live.0@.take(place as int)),
            decreases self.live.0@.len() - place,
        ))]
        while place < self.live.places() {
            #[cfg(verus_only)]
            proof! {
                let prefix = self.live.0@.take(place as int + 1);
                assert(prefix.drop_last() =~= self.live.0@.take(place as int));
                assert(prefix.last() == self.live.0@[place as int]);
            }
            if self.live.get(place).is_some() {
                count += 1;
            }
            place += 1;
        }
        #[cfg(verus_only)]
        proof! { assert(self.live.0@.take(place as int) =~= self.live.0@); }
        count
    }

    /// Nothing is left, and no task of a user comes any more.
    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), ensures out == self.complete()))]
    pub fn is_done(&self) -> bool {
        self.refusing && self.pinned_gone && self.left == 0
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.valid(), ensures out.0 == self.complete()))]
    fn toll(&self) -> Toll {
        Toll(self.is_done())
    }
}
