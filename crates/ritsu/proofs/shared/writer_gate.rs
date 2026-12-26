// Identity survives handoff: removing a wake record leaves the
// corresponding future registered until its next poll or cancellation.
verus! {
impl Gate {
    pub closed spec fn queue(self)->Map<u128,u128> {self.0.pending@}
    pub closed spec fn calls(self)->Map<u128,Turn> {self.0.futures@}
    pub closed spec fn fresh(self)->u128 {self.0.next}

    pub proof fn prefix(self,k:u128,j:u128)
        requires self.ok(),self.calls().contains_key(k),!self.queue().contains_key(k),
            self.queue().contains_key(j),
        ensures k<j,!self.available(),self.owner().is_none(),
    {
        let q=self.0.pending@.dom();
        let live=self.0.futures@.dom();
        assert(q.subset_of(live.remove(k)));
        vstd::set_lib::lemma_len_subset(q,live.remove(k));
        assert(self.0.owned@.is_empty());
    }

    pub fn enqueue_turn(&mut self,turn:Turn,wake:u128)->(ticket:u128)
        requires old(self).ok(),old(self).owner().is_some() || old(self).calls().dom().len()>0,old(self).fresh()<u128::MAX,
        ensures final(self).ok(),final(self).owner()==old(self).owner(),
            ticket==old(self).fresh(),final(self).calls()==old(self).calls().insert(ticket,turn),
            final(self).queue()==old(self).queue().insert(ticket,wake),
            final(self).fresh()==ticket+1,
            forall|i:u128| #[trigger] old(self).queue().contains_key(i) ==> i<ticket,
    {
        proof {
            let q=self.0.pending@.dom();
            let live=self.0.futures@.dom();
            vstd::set_lib::lemma_len_subset(q,live);

            if self.0.free>0 {assert(q.is_empty());}
            assert(self.0.free==0);
            assert(!self.0.owned@.contains_key(1));
            assert forall|i:u128| #[trigger] old(self).queue().contains_key(i) implies i<old(self).fresh() by {
                assert(live.contains(i));
            }
        }
        let (ticket,_)=self.0.poll(Ok(turn),1,wake);
        ticket.unwrap()
    }

    pub fn selected_turn(&mut self,turn:Turn,ticket:u128,wake:u128)->(retired:u128)
        requires old(self).ok(),old(self).calls().contains_pair(ticket,turn),
            !old(self).queue().contains_key(ticket),
        ensures final(self).ok(),old(self).owner().is_none(),final(self).owner()==Some(turn),
            final(self).calls()==old(self).calls().remove(ticket),
            final(self).queue()==old(self).queue(),retired==wake,
            forall|j:u128| #[trigger] old(self).calls().contains_key(j) ==> ticket<=j,
    {
        proof {
            let q=self.0.pending@.dom();
            let live=self.0.futures@.dom();
            admission_bound(self.0.pending@,live,Some(ticket),self.0.next,self.0.free,self.0.owned@.dom().len(),1);
            assert(at_front(live,Some(ticket)));
            assert(q.subset_of(live.remove(ticket)));
            vstd::set_lib::lemma_len_subset(q,live.remove(ticket));
            assert(self.0.owned@.is_empty());
        }
        let (pending,retired)=self.0.poll(Err(ticket),0,wake);
        assert(pending.is_none());
        retired.unwrap()
    }

    pub fn release_notice(&mut self)->(out:Option<(u128,u128)>)
        requires old(self).ok(),old(self).owner().is_some(),
        ensures final(self).ok(),final(self).owner().is_none(),final(self).calls()==old(self).calls(),
            match out {
                None=>old(self).queue().is_empty() && final(self).queue()==old(self).queue(),
                Some((id,wake))=>old(self).queue().contains_pair(id,wake)
                    && final(self).queue()==old(self).queue().remove(id)
                    && forall|i:u128| #[trigger] old(self).queue().contains_key(i) ==> id<=i,
            },
    {
        self.0.release(0).1
    }
}
}

verus! {
impl Gate {
    pub fn refresh_turn(&mut self,turn:Turn,id:u128,wake:u128)->(retired:u128)
        requires old(self).ok(),old(self).calls().contains_pair(id,turn),
            old(self).queue().contains_key(id),
        ensures final(self).ok(),final(self).owner()==old(self).owner(),
            final(self).calls()==old(self).calls(),final(self).queue()==old(self).queue().insert(id,wake),
            retired==old(self).queue()[id],
    {
        let (ticket,old_wake)=self.0.poll(Err(id),1,wake);
        assert(ticket==Some(id));
        assert(self.0.futures@ =~= old(self).0.futures@);
        old_wake.unwrap()
    }

    pub fn cancel_notice(&mut self,id:u128)->(out:(Option<u128>,Option<(u128,u128)>))
        requires old(self).ok(),old(self).calls().contains_key(id),
        ensures final(self).ok(),final(self).owner()==old(self).owner(),
            final(self).calls()==old(self).calls().remove(id),
            out.0.is_some()==old(self).queue().contains_key(id),
            if out.0.is_some() {
                out.1.is_none() && out.0==Some(old(self).queue()[id])
                    && final(self).queue()==old(self).queue().remove(id)
            } else {
                match out.1 {
                    None=>old(self).queue().is_empty() && final(self).queue()==old(self).queue(),
                    Some((key,wake))=>old(self).queue().contains_pair(key,wake)
                        && final(self).queue()==old(self).queue().remove(key)
                        && forall|i:u128| #[trigger] old(self).queue().contains_key(i) ==> key<=i,
                }
            },
    {
        let (_,retired,forward)=self.0.cancel(id);
        (retired,forward)
    }
}
}

// Capacity one makes selection unique. Use live future identity instead
// of waker identity, since unrelated futures may share the same waker.
verus! {
impl Gate {
    pub open spec fn recipient(self)->u128 {
        choose|i:u128| #[trigger] self.calls().contains_key(i) && !self.queue().contains_key(i)
    }

    pub proof fn pending_turn(self,key:u128)
        requires self.ok(),self.calls().contains_key(key),
        ensures key<self.fresh(),!self.available(),
            self.owner().is_none() ==> {
                &&& self.calls().contains_key(self.recipient())
                &&& !self.queue().contains_key(self.recipient())
                &&& forall|i:u128| #[trigger] self.calls().contains_key(i) ==> self.recipient()<=i
            },
            !self.queue().contains_key(key) ==> self.owner().is_none() && key==self.recipient(),
    {
        let live=self.0.futures@.dom();
        let queued=self.0.pending@.dom();
        let held=self.0.owned@.dom().len();
        if self.0.free>0 {assert(queued.is_empty());}
        if !self.queue().contains_key(key) {
            admission_bound(self.0.pending@,live,Some(key),self.0.next,self.0.free,held,1);
            assert(self.0.owned@.is_empty());
        }
        if self.owner().is_none() {
            assert(self.0.owned@.dom() =~= Set::empty());
            assert(live.len()>0);
            if self.0.free>0 {assert(queued.is_empty());}
            assert(exists|i:u128| #[trigger] self.calls().contains_key(i) && !self.queue().contains_key(i)) by {
                if !(exists|i:u128| #[trigger] self.calls().contains_key(i) && !self.queue().contains_key(i)) {
                    assert(live =~= queued);
                }
            }
            let id=self.recipient();
            assert(self.calls().contains_key(id));
            admission_bound(self.0.pending@,live,Some(id),self.0.next,self.0.free,held,1);
            assert forall|i:u128| #[trigger] self.calls().contains_key(i) implies id<=i by {}
        }
    }
}
}
