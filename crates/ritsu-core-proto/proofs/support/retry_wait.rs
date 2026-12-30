use std::collections::{BTreeMap, BTreeSet};
use vstd::std_specs::btree::{btree_map_wf, btree_set_wf};
use vstd::prelude::*;
#[path = "../../src/room/retry_steps.rs"]
mod steps;

verus! {
// The bindings left over are an unchanged suffix, including across a batch
// of returns to a stopped part. Every selected binding appears exactly once.
spec fn batch<W>(start:Map<u64,W>, end:Map<u64,W>, calls:Seq<(u64,W)>) -> bool {
    &&& forall|i:int| 0 <= i < calls.len() ==> start.contains_key(#[trigger] calls[i].0)
        && start[calls[i].0] == calls[i].1 && !end.contains_key(calls[i].0)
    &&& forall|i:int,j:int| 0 <= i < j < calls.len() ==> #[trigger] calls[i].0 < #[trigger] calls[j].0
    &&& forall|k:u64| #[trigger] end.contains_key(k) ==> start.contains_key(k) && end[k] == start[k]
    &&& forall|k:u64,i:int| #[trigger] end.contains_key(k) && 0 <= i < calls.len() ==> #[trigger] calls[i].0 < k
    &&& forall|k:u64| #[trigger] start.contains_key(k) && !end.contains_key(k) ==>
        exists|i:int| 0 <= i < calls.len() && #[trigger] calls[i].0 == k
}

proof fn append<W>(start:Map<u64,W>, prev:Map<u64,W>, prior:Seq<(u64,W)>, p:(u64,W))
    requires batch(start,prev,prior), prev.contains_key(p.0), prev[p.0] == p.1,
        forall|i:u64| #[trigger] prev.contains_key(i) ==> p.0 <= i,
    ensures batch(start,prev.remove(p.0),prior.push(p)),
{
    let calls = prior.push(p);
    assert forall|k:u64| #[trigger] start.contains_key(k) && !prev.remove(p.0).contains_key(k) implies
        exists|i:int| 0 <= i < calls.len() && #[trigger] calls[i].0 == k by {
        if k == p.0 { assert(calls[prior.len() as int].0 == k); }
        else {
            let i = choose|i:int| 0 <= i < prior.len() && #[trigger] prior[i].0 == k;
            assert(calls[i] == prior[i]);
        }
    }
}

// Premise supplied by BTreeMap::range while the same guard is held.
spec fn above<W>(q:Map<u64,W>, failed:u64, key:Option<u64>) -> bool {
    &&& key.is_some() ==> q.contains_key(key.unwrap()) && failed < key.unwrap()
    &&& forall|i:u64| #[trigger] q.contains_key(i) && failed < i ==> key.is_some() && key.unwrap() <= i
}
spec fn handoff<W>(q:Map<u64,W>, end:Map<u64,W>, failed:u64, limit:u64, out:Option<(u64,W)>) -> bool {
    match out {
        None => end == q && forall|i:u64| #[trigger] q.contains_key(i) ==> !(failed < i <= limit),
        Some((k,w)) => {
            &&& failed < k <= limit && q.contains_key(k) && q[k] == w && end == q.remove(k)
            &&& forall|i:u64| #[trigger] q.contains_key(i) && failed < i <= limit ==> k <= i
        },
    }
}

// Any number of failed callbacks. Each can change the entire line between
// locks, including rearming its own ticket or replacing the next binding.
type Attempt<W> = (Map<u64,W>, Map<u64,W>, (u64,W));
spec fn chain<W>(first:u64, limit:u64, h:Seq<Attempt<W>>) -> bool
    decreases h.len(),
{
    if h.len() == 0 { true } else {
        let prev = h.drop_last();
        let failed = if prev.len() == 0 { first } else { prev.last().2.0 };
        let (q,end,p) = h.last();
        chain(first,limit,prev) && handoff(q,end,failed,limit,Some(p))
    }
}
proof fn bounded<W>(first:u64, limit:u64, h:Seq<Attempt<W>>)
    requires first <= limit, chain(first,limit,h),
    ensures first + h.len() <= limit,
        h.len() > 0 ==> first + h.len() <= h.last().2.0 <= limit,
        forall|i:int| 0 <= i < h.len() ==> first < #[trigger] h[i].2.0 <= limit
            && h[i].0.contains_key(h[i].2.0) && h[i].0[h[i].2.0] == h[i].2.1,
        forall|i:int,j:int| 0 <= i < j < h.len() ==> #[trigger] h[i].2.0 < #[trigger] h[j].2.0,
    decreases h.len(),
{
    if h.len() > 0 {
        let prev = h.drop_last();
        bounded(first,limit,prev);
        assert forall|i:int| 0 <= i < prev.len() implies #[trigger] h[i].2.0 < h.last().2.0 by {
            assert(prev[i] == h[i]);
        }
        assert forall|i:int,j:int| 0 <= i < j < h.len() implies #[trigger] h[i].2.0 < #[trigger] h[j].2.0 by {
            if j < prev.len() { assert(prev[i] == h[i]); assert(prev[j] == h[j]); }
        }
        assert forall|i:int| 0 <= i < h.len() implies first < #[trigger] h[i].2.0 <= limit
            && h[i].0.contains_key(h[i].2.0) && h[i].0[h[i].2.0] == h[i].2.1 by {
            if i < prev.len() { assert(prev[i] == h[i]); }
        }
    }
}

spec fn removed<W>(q:Map<u64,W>, end:Map<u64,W>, k:u64, w:W) -> bool {
    &&& q.contains_key(k) && q[k] == w && end == q.remove(k)
    &&& forall|i:u64| #[trigger] q.contains_key(i) ==> k <= i
}

// Exact postcondition of the production step, including the two concrete maps.
spec fn contest<G,R>(g:Map<u64,(usize,G)>, r:Map<u64,R>, turn:bool,
    gg:Map<u64,(usize,G)>, rr:Map<u64,R>, next:bool, out:steps::Choice<G,R>) -> bool {
    &&& next != turn
    &&& match out {
        steps::Choice::Retry(k,w) => turn && gg == g && removed(r,rr,k,w),
        steps::Choice::Grant(w) => !turn && rr == r &&
            exists|k:u64| #[trigger] removed(g,gg,k,(1usize,w)),
    }
}

// Project each returned seat (including each in a batch) and the changes
// between returns. The watched binding stays parked throughout the prefix.
struct Lines<G,R> { grants:Map<u64,(usize,G)>, retries:Map<u64,R>, turn:bool }
struct Watch { retry:bool, id:u64 }
enum Event<G,R> {
    Mixed(steps::Choice<G,R>),
    SoloGrant(u64,G),
    SoloRetry(u64,R),
    Change,
    Rearm(u64),
}
spec fn queue<G,R>(s:Lines<G,R>, w:Watch) -> Set<u64> {
    if w.retry { s.retries.dom() } else { s.grants.dom() }
}
spec fn ahead<G,R>(s:Lines<G,R>, w:Watch) -> Set<u64> {
    queue(s,w).filter(|i:u64| i < w.id)
}
spec fn rank<G,R>(s:Lines<G,R>, w:Watch) -> nat {
    2 * ahead(s,w).len() + if s.turn == w.retry { 0nat } else { 1nat }
}
spec fn cost<G,R>(e:Event<G,R>) -> nat {
    match e { Event::Change | Event::Rearm(_) => 0, _ => 1 }
}
spec fn losses<G,R>(e:Event<G,R>, w:Watch) -> nat {
    match e { Event::Rearm(k) if w.retry && k < w.id => 1, _ => 0 }
}
// Fresh numbers are greater than the watched one. Replacement, cancellation,
// failure forwarding and immediate takes cannot add an older ticket. Only a
// previously selected retry may bind again under an earlier number.
spec fn step<G,R>(a:Lines<G,R>, b:Lines<G,R>, e:Event<G,R>, w:Watch) -> bool {
    &&& queue(a,w).contains(w.id) && queue(b,w).contains(w.id)
    &&& match e {
        Event::Mixed(out) => contest(a.grants,a.retries,a.turn,b.grants,b.retries,b.turn,out),
        Event::SoloGrant(k,g) => a.turn == b.turn && a.retries.dom().is_empty()
            && removed(a.grants,b.grants,k,(1usize,g)),
        Event::SoloRetry(k,r) => a.turn == b.turn && a.grants.dom().is_empty()
            && removed(a.retries,b.retries,k,r),
        Event::Change => a.turn == b.turn && ahead(b,w).subset_of(ahead(a,w)),
        Event::Rearm(k) => a.turn == b.turn && b.grants == a.grants
            && b.retries.dom() == a.retries.dom().insert(k),
    }
}
proof fn decreases_at_head<W>(a:Map<u64,W>, b:Map<u64,W>, k:u64, v:W, id:u64)
    requires removed(a,b,k,v), b.contains_key(id),
    ensures b.dom().filter(|i:u64| i < id).len() + 1 == a.dom().filter(|i:u64| i < id).len(),
{
    let left = a.dom().filter(|i:u64| i < id);
    assert(k < id);
    assert(left.contains(k));
    assert(b.dom().filter(|i:u64| i < id) =~= left.remove(k));
}
proof fn one_turn<G,R>(a:Lines<G,R>, b:Lines<G,R>, e:Event<G,R>, w:Watch)
    requires step(a,b,e,w),
    ensures cost(e) + rank(b,w) <= rank(a,w) + 2 * losses(e,w),
{
    match e {
        Event::Mixed(steps::Choice::Grant(g)) => {
            if !w.retry {
                let k = choose|k:u64| removed(a.grants,b.grants,k,(1usize,g));
                decreases_at_head(a.grants,b.grants,k,(1usize,g),w.id);
            }
        },
        Event::Mixed(steps::Choice::Retry(k,r)) => {
            if w.retry { decreases_at_head(a.retries,b.retries,k,r,w.id); }
        },
        Event::SoloGrant(k,g) => { decreases_at_head(a.grants,b.grants,k,(1usize,g),w.id); },
        Event::SoloRetry(k,r) => { decreases_at_head(a.retries,b.retries,k,r,w.id); },
        Event::Change => { vstd::set_lib::lemma_len_subset(ahead(b,w),ahead(a,w)); },
        Event::Rearm(k) => {
            if w.retry && k < w.id {
                assert(ahead(b,w) =~= ahead(a,w).insert(k));
            } else { assert(ahead(b,w) =~= ahead(a,w)); }
        },
    }
}
// No length bound, including on the number of fresh arrivals between seats.
type Trace<G,R> = Seq<(Lines<G,R>,Event<G,R>)>;
spec fn waiting<G,R>(start:Lines<G,R>, h:Trace<G,R>, end:Lines<G,R>, w:Watch) -> bool
    decreases h.len(),
{
    if h.len() == 0 { start == end } else {
        let (a,e) = h.last();
        waiting(start,h.drop_last(),a,w) && step(a,end,e,w)
    }
}
spec fn counts<G,R>(h:Trace<G,R>,w:Watch) -> (nat,nat) decreases h.len() {
    if h.len() == 0 { (0,0) } else {
        let (seats,rearms) = counts(h.drop_last(),w);
        (seats + cost(h.last().1), rearms + losses(h.last().1,w))
    }
}
proof fn overtakes<G,R>(start:Lines<G,R>, h:Trace<G,R>, end:Lines<G,R>, w:Watch)
    requires waiting(start,h,end,w),
    ensures counts(h,w).0 + rank(end,w) <= rank(start,w) + 2 * counts(h,w).1,
        counts(h,w).0 <= 2 * (ahead(start,w).len() + counts(h,w).1) + 1,
        !w.retry ==> counts(h,w).1 == 0,
    decreases h.len(),
{
    if h.len() > 0 {
        let (a,e) = h.last();
        overtakes(start,h.drop_last(),a,w);
        one_turn(a,end,e,w);
    }
}

// One uncontested cut: credit a batch, grant the fitting FIFO prefix, offer
// residual places, optionally take one. Zero returns models a poll alone.
struct Turn { before:usize, refund:usize, grants:nat, took:bool, calls:nat, after:usize }
spec fn debit(t:Turn) -> nat { t.grants + if t.took { 1nat } else { 0nat } }
spec fn balanced(t:Turn) -> bool {
    &&& t.before + t.refund == t.after + debit(t)
    &&& t.calls <= t.refund
    &&& t.calls > 0 ==> t.calls + t.grants <= t.refund
}
fn turn<W>(waiting:&mut BTreeMap<u64,(usize,W)>, served:&mut BTreeSet<u64>,
    line:&mut BTreeMap<u64,W>, free:&mut usize, units:usize, poll:bool) -> (out:(Vec<W>,Vec<(u64,W)>,bool))
    requires btree_map_wf(old(line)), btree_map_wf(old(waiting)), btree_set_wf(old(served)),
        super::separate(old(waiting)@,old(served)@), *old(free) + units <= usize::MAX,
    ensures exists|trace:Seq<(super::Cut<W>,u64)>| #![trigger super::charged(trace)]
        super::prefix(super::cut(old(waiting),old(served),(*old(free)+units) as usize),
            super::cut(final(waiting),final(served),(*final(free) + if out.2 { 1int } else { 0int }) as usize),out.0@,trace)
        && balanced(Turn { before:*old(free), refund:units, grants:super::charged(trace),
                           took:out.2, calls:out.1@.len(), after:*final(free) }),
{
    let before = steps::credit(free,units);
    let ghost start = super::cut(waiting,served,*free);
    let grants = super::line::serve(waiting,served,free);
    let ghost end = super::cut(waiting,served,*free);
    let ghost trace = choose|h:Seq<(super::Cut<W>,u64)>| super::prefix(start,end,grants@,h);
    proof { super::conservation(start,end,grants@,trace); }
    let calls = if waiting.is_empty() { steps::offer(line,before,*free) } else { Vec::new() };
    let took = poll && super::line::take(waiting,false,free,1);
    proof {
        assert(balanced(Turn { before, refund:units, grants:super::charged(trace), took, calls:calls@.len(), after:*free }));
    }
    (grants,calls,took)
}

// Arbitrary finite prefixes, not bounded by the size of a machine vector.
// Returns must correspond to held units. Registration, failure and departure
// without a refund stutter on this count, even if they change all bindings.
spec fn total(h:Seq<Turn>) -> (nat,nat,nat) decreases h.len() {
    if h.len() == 0 { (0,0,0) } else {
        let (returned,taken,calls) = total(h.drop_last());
        (returned + h.last().refund as nat,taken + debit(h.last()),calls + h.last().calls)
    }
}
spec fn history(h:Seq<Turn>,capacity:usize,free:usize) -> bool decreases h.len() {
    if h.len() == 0 { free == capacity } else {
        let t = h.last();
        history(h.drop_last(),capacity,t.before) && t.before + t.refund <= capacity && balanced(t) && t.after == free
    }
}
proof fn conservation(h:Seq<Turn>,capacity:usize,free:usize)
    requires history(h,capacity,free),
    ensures free <= capacity, capacity + total(h).0 == free + total(h).1, total(h).2 <= total(h).0,
    decreases h.len(),
{
    if h.len() > 0 { conservation(h.drop_last(),capacity,h.last().before); }
}
}
