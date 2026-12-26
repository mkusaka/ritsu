// The two production locks provide exclusive access to this state.
// W is an owned callback. The minimum-key library lookup is represented
// by any present fallback when no registered driver has priority.
use std::collections::BTreeMap;
use vstd::prelude::*;
use vstd::std_specs::btree::btree_map_wf;

verus! {
spec fn empty<W>(m:Map<u64,W>)->bool {
    forall|k:u64| #[trigger] m.contains_key(k) ==> false
}

spec fn candidate<W>(m:Map<u64,W>,first:Option<u64>)->bool {
    match first {
        Some(k)=>m.contains_key(k),
        None=>empty(m),
    }
}

fn swap_bit(bit:&mut bool,next:bool)->(previous:bool)
    ensures previous==*old(bit),*final(bit)==next,
{
    let previous=*bit;
    *bit=next;
    previous
}

struct Observers<W> {
    waiting:BTreeMap<u64,W>,
    notified:bool,
    driver:Option<u64>,
    selected:Option<u64>,
}

impl<W> Observers<W> {
    spec fn valid(&self)->bool {
        &&& btree_map_wf(&self.waiting)
        &&& match self.selected {
            Some(id)=>self.notified && !self.waiting@.contains_key(id),
            None=>self.notified ==> empty(self.waiting@),
        }
    }

    // From drive through the owner's return, a fresh notification is
    // assigned back to that same owner. A peer can register or leave.
    spec fn active(&self,id:u64)->bool {
        self.driver==Some(id) && if self.notified {
            self.selected==Some(id)
        } else {
            self.waiting@.contains_key(id)
        }
    }

    fn initial()->(out:Self)
        ensures out.valid(),out.notified,out.selected.is_none(),empty(out.waiting@),
    {
        Self{waiting:BTreeMap::new(),notified:true,driver:None,selected:None}
    }

    fn select(&mut self,first:Option<u64>)->(out:Option<W>)
        requires btree_map_wf(&old(self).waiting),old(self).notified,old(self).selected.is_none(),
            candidate(old(self).waiting@,first),
        ensures final(self).valid(),final(self).notified,final(self).driver==old(self).driver,
            out.is_some()==final(self).selected.is_some(),
            match final(self).selected {
                Some(k)=>old(self).waiting@.contains_pair(k,out.unwrap())
                    && final(self).waiting@==old(self).waiting@.remove(k),
                None=>empty(old(self).waiting@) && final(self).waiting@==old(self).waiting@,
            },
            forall|k:u64| old(self).driver==Some(k) && #[trigger] old(self).waiting@.contains_key(k)
                ==> final(self).selected==Some(k),
    {
        let registered=match self.driver {
            Some(id)=>self.waiting.contains_key(&id),
            None=>false,
        };
        let id=match self.driver {
            Some(id) if registered=>id,
            _=>match first {Some(k)=>k,None=>return None},
        };
        self.selected=Some(id);
        self.waiting.remove(&id)
    }

    fn drive(&mut self,id:u64,waker:W)->(out:(bool,Option<W>))
        requires old(self).valid(),
        ensures final(self).valid(),!final(self).notified,final(self).selected.is_none(),
            out.0==old(self).notified,out.0 ==> final(self).active(id),
            final(self).waiting@==old(self).waiting@.insert(id,waker),
            out.1==if old(self).waiting@.contains_key(id) {Some(old(self).waiting@[id])} else {None},
    {
        let old_waker=self.waiting.insert(id,waker);
        let notified=swap_bit(&mut self.notified,false);
        if notified {
            self.driver=Some(id);
            self.selected=None;
        }
        (notified,old_waker)
    }

    fn register(&mut self,id:u64,waker:W,driver:u64)->(out:Option<W>)
        requires old(self).valid(),old(self).active(driver),driver!=id,
        ensures final(self).valid(),final(self).active(driver),
            final(self).notified==old(self).notified,final(self).selected==old(self).selected,
            final(self).waiting@==old(self).waiting@.insert(id,waker),
            out==if old(self).waiting@.contains_key(id) {Some(old(self).waiting@[id])} else {None},
    {
        self.waiting.insert(id,waker)
    }

    fn signal(&mut self,first:Option<u64>)->(out:Option<W>)
        requires old(self).valid(),candidate(old(self).waiting@,first),
        ensures final(self).valid(),final(self).notified,
            old(self).notified ==> out.is_none() && final(self).selected==old(self).selected
                && final(self).waiting@==old(self).waiting@,
            !old(self).notified && !empty(old(self).waiting@) ==> out.is_some(),
            forall|k:u64| #[trigger] old(self).active(k) ==> final(self).active(k)
                && final(self).selected==Some(k),
    {
        if swap_bit(&mut self.notified,true) {
            return None;
        }
        self.select(first)
    }

    fn leave(&mut self,id:u64,first:Option<u64>)->(out:(Option<W>,Option<W>))
        requires old(self).valid(),candidate(old(self).waiting@.remove(id),first),
        ensures final(self).valid(),final(self).notified==old(self).notified,
            !final(self).waiting@.contains_key(id),final(self).selected!=Some(id),
            out.0==if old(self).waiting@.contains_key(id) {Some(old(self).waiting@[id])} else {None},
            out.1.is_some()==(old(self).selected==Some(id) && !empty(old(self).waiting@.remove(id))),
            forall|k:u64| k!=id && #[trigger] old(self).active(k) ==> final(self).active(k),
    {
        let removed=self.waiting.remove(&id);
        let owes=self.notified && self.selected==Some(id);
        let next=if owes {
            self.selected=None;
            self.select(first)
        } else {
            None
        };
        (removed,next)
    }
}
}
fn main() {}
