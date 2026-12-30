//! Histories of the locked runtime line. Both kinds cost one seat.
use super::{cancelled, cut, line, prefix, separate, served_prefix, stopped, Cut};
use std::collections::{BTreeMap, BTreeSet};
use vstd::{prelude::*, std_specs::btree::{btree_map_wf, btree_set_wf}};

verus! {
spec fn ahead<W>(s:Cut<W>, id:u64) -> Set<u64> {
    s.0.dom().filter(|i:u64| i < id)
}
spec fn seats<W>(s:Cut<W>) -> bool {
    forall|i:u64| #[trigger] s.0.contains_key(i) ==> s.0[i].0 == 1
}

// Induct over the actual loop trace, including every seat in a batch.
proof fn batch<W>(a:Cut<W>, b:Cut<W>, wake:Seq<W>, t:Seq<(Cut<W>,u64)>, id:u64)
    requires prefix(a,b,wake,t), seats(a),
    ensures seats(b), a.1.contains(id) ==> b.1.contains(id),
        a.0.contains_key(id) ==> b.0.contains_key(id) || b.1.contains(id),
        b.0.contains_key(id) ==> a.0.contains_key(id) &&
            ahead(b,id).len() + wake.len() == ahead(a,id).len(),
        b.2 + wake.len() == a.2,
    decreases t.len(),
{
    if t.len() > 0 {
        let (p,k) = t.last();
        batch(a,p,wake.drop_last(),t.drop_last(),id);
        assert(p.0[k].0 == 1);
        if b.0.contains_key(id) {
            assert(k < id);
            assert(ahead(p,id).contains(k));
            assert(ahead(b,id) =~= ahead(p,id).remove(k));
        }
    }
}

// Exactly the postconditions of release and leave after credit or refund.
proof fn handoff<W>(a:Cut<W>, b:Cut<W>, wake:Seq<W>, id:u64)
    requires served_prefix(a,b,wake), stopped(b.0,b.2), seats(a),
    ensures a.1.contains(id) ==> b.1.contains(id),
        a.0.contains_key(id) ==> b.1.contains(id) || (b.0.contains_key(id) &&
            ahead(b,id).len() + a.2 == ahead(a,id).len()),
{
    let t = choose|t:Seq<(Cut<W>,u64)>| prefix(a,b,wake,t);
    batch(a,b,wake,t,id);
    if b.0.contains_key(id) {
        assert(b.2 == 0);
    }
}

enum Event<W> {
    Join(u64,W), Replace(u64,W), Immediate(bool), Claim(u64),
    Release(usize,Seq<W>), Leave(u64,Seq<W>),
}
// Until close or the watched owner's claim/withdrawal. Failure of a wake is
// a leave, not a rearm; a later registration always uses Join with a fresh id.
spec fn step<W>(a:Cut<W>, b:Cut<W>, e:Event<W>, id:u64) -> bool {
    &&& seats(a) && separate(a.0,a.1) && separate(b.0,b.1)
    &&& match e {
        Event::Join(k,w) => b == (a.0.insert(k,(1usize,w)),a.1,a.2) &&
            forall|i:u64| #[trigger] a.0.contains_key(i) ==> i < k,
        Event::Replace(k,w) => a.0.contains_key(k) && b == (a.0.insert(k,(1usize,w)),a.1,a.2),
        Event::Immediate(ok) => b.0 == a.0 && b.1 == a.1 &&
            ok == (a.0.dom().is_empty() && a.2 >= 1) && b.2 + (if ok { 1int } else { 0int }) == a.2,
        Event::Claim(k) => k != id && b == (a.0,a.1.remove(k),a.2),
        Event::Release(n,wake) => a.2 + n <= usize::MAX && stopped(b.0,b.2) &&
            served_prefix((a.0,a.1,(a.2 + n) as usize),b,wake),
        Event::Leave(k,wake) => k != id && (a.1.contains(k) ==> a.2 < usize::MAX) &&
            stopped(b.0,b.2) && served_prefix(cancelled(a,k,1),b,wake),
    }
}
// Connect the history premise to the same executable functions as Room.
// The caller supplies the lock, the next unused number and valid credits.
enum Action<W> { Join(W), Replace(u64,W), Immediate, Claim(u64), Release(usize), Leave(u64) }
fn locked<W>(q:&mut BTreeMap<u64,(usize,W)>, s:&mut BTreeSet<u64>, free:&mut usize,
    next:&mut u64, action:Action<W>, Ghost(id):Ghost<u64>) -> (out:(bool,Vec<W>))
    requires btree_map_wf(old(q)), btree_set_wf(old(s)), separate(old(q)@,old(s)@),
        seats(cut(old(q),old(s),*old(free))),
        match action {
            Action::Join(_) => *old(next) < u64::MAX && !old(s)@.contains(*old(next)) &&
                forall|i:u64| #[trigger] old(q)@.contains_key(i) ==> i < *old(next),
            Action::Replace(k,_) => old(q)@.contains_key(k),
            Action::Claim(k) => k != id,
            Action::Release(n) => *old(free) + n <= usize::MAX,
            Action::Leave(k) => k != id && (old(s)@.contains(k) ==> *old(free) < usize::MAX),
            _ => true,
        },
    ensures step(cut(old(q),old(s),*old(free)),cut(final(q),final(s),*final(free)),
        match action {
            Action::Join(w) => Event::Join(*old(next),w),
            Action::Replace(k,w) => Event::Replace(k,w),
            Action::Immediate => Event::Immediate(out.0),
            Action::Claim(k) => Event::Claim(k),
            Action::Release(n) => Event::Release(n,out.1@),
            Action::Leave(k) => Event::Leave(k,out.1@),
        },id),
{
    match action {
        Action::Join(w) => { line::join(q,next,1,w); },
        Action::Replace(k,w) => { let _ = line::rebind_waiter(q,k,w); },
        Action::Immediate => return (line::take(q,false,free,1),Vec::new()),
        Action::Claim(k) => { line::claim(s,k); },
        Action::Release(n) => return (false,line::release(q,s,free,n)),
        Action::Leave(k) => return (false,line::leave(q,s,free,k,1).0),
    }
    (false,Vec::new())
}

spec fn returns<W>(a:Cut<W>, e:Event<W>) -> nat {
    match e {
        Event::Release(n,_) => n as nat,
        Event::Leave(k,_) if a.1.contains(k) => 1,
        _ => 0,
    }
}
proof fn progress<W>(a:Cut<W>, b:Cut<W>, e:Event<W>, id:u64)
    requires step(a,b,e,id),
    ensures a.1.contains(id) ==> b.1.contains(id),
        a.0.contains_key(id) ==> b.1.contains(id) || (b.0.contains_key(id) &&
            ahead(b,id).len() + returns(a,e) <= ahead(a,id).len()),
        a.0.contains_key(id) ==> !(e is Immediate && e->Immediate_0),
{
    match e {
        Event::Join(k,_) | Event::Replace(k,_) => {
            if a.0.contains_key(id) { assert(ahead(b,id) =~= ahead(a,id)); }
        },
        Event::Release(n,wake) => handoff((a.0,a.1,(a.2+n) as usize),b,wake,id),
        Event::Leave(k,wake) => {
            let p = cancelled(a,k,1);
            handoff(p,b,wake,id);
            assert(ahead(p,id).subset_of(ahead(a,id)));
            vstd::set_lib::lemma_len_subset(ahead(p,id),ahead(a,id));
        },
        _ => {},
    }
}

type History<W> = Seq<(Cut<W>,Event<W>)>;
spec fn history<W>(start:Cut<W>, h:History<W>, end:Cut<W>, id:u64) -> bool decreases h.len() {
    if h.len() == 0 { start == end } else {
        let (a,e) = h.last();
        history(start,h.drop_last(),a,id) && step(a,end,e,id)
    }
}
spec fn total<W>(h:History<W>) -> nat decreases h.len() {
    if h.len() == 0 { 0 } else { total(h.drop_last()) + returns(h.last().0,h.last().1) }
}
// No bound on the number of intervening submissions, including after service.
proof fn fifo<W>(start:Cut<W>, h:History<W>, end:Cut<W>, id:u64)
    requires history(start,h,end,id),
    ensures start.1.contains(id) ==> end.1.contains(id),
        start.0.contains_key(id) ==> end.1.contains(id) || (end.0.contains_key(id) &&
            total(h) + ahead(end,id).len() <= ahead(start,id).len()),
    decreases h.len(),
{
    if h.len() > 0 {
        let (a,e) = h.last();
        fifo(start,h.drop_last(),a,id);
        progress(a,end,e,id);
    }
}
}
