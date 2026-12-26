// Projection from the actual pending map to temporal/permit.rs.
// A tracked waiter is continuously registered until selection.
include!("wait_queue.rs");
include!("../src/primitives/grant_steps.rs");

macro_rules! checked_grant {
    (fn subscribe<W>($q:ident:&mut BTreeMap<u128,W>, $n:ident:&mut u128, $t:ident:&mut Option<u128>, $w:ident:W) $book:block
     fn abandon<W>($a:ident:&mut BTreeMap<u128,W>, $h:ident:&mut Option<u128>) -> (Option<W>, bool) $drop:block) => {
        verus! {
            fn subscribe<W>($q:&mut BTreeMap<u128,W>, $n:&mut u128, $t:&mut Option<u128>, $w:W)
                requires btree_map_wf(old($q)), fresh(old($q)@,*old($n)),
                    *old($n)<u128::MAX, old($t).is_none(),
                ensures btree_map_wf(final($q)), *final($n)==*old($n)+1,
                    *final($t)==Some(*old($n)),
                    final($q)@ == old($q)@.insert(*old($n),$w),
                    fresh(final($q)@,*final($n)),
            $book

            fn abandon<W>($a:&mut BTreeMap<u128,W>, $h:&mut Option<u128>) -> (out:(Option<W>,bool))
                requires btree_map_wf(old($a)),
                ensures btree_map_wf(final($a)), final($h).is_none(),
                    match *old($h) {
                        None => out == (None::<W>,false) && final($a)@ == old($a)@,
                        Some(id) => final($a)@ == old($a)@.remove(id)
                            && (if old($a)@.contains_key(id) {
                                out == (Some(old($a)@[id]), false)
                            } else { out == (None::<W>,true) }),
                    },
            $drop
        }
    }
}
grant_steps!(checked_grant);

verus! {
spec fn ahead<W>(q:Map<u128,W>, target:u128) -> Set<u128> {
    q.dom().filter(|key:u128| key < target)
}

// A competitor cannot jump ahead by registering or replacing a waker.
fn arrival<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, target:u128, w:W, second:W)
    -> (out:(u128,W))
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
        fresh(old(q)@,*old(next)), *old(next)<u128::MAX,
    ensures btree_map_wf(final(q)), fresh(final(q)@,*final(next)),
        final(q)@.contains_key(target), out.0 > target, out.1 == w,
        ahead(final(q)@,target) == ahead(old(q)@,target),
{
    let mut ours = None;
    subscribe(q, next, &mut ours, w);
    let id = ours.unwrap();
    let previous = match refresh(q, id, second) { Ok(v) => v, Err(v) => {assert(false);v} };
    assert(ahead(q@,target) =~= ahead(old(q)@,target));
    (id, previous)
}

proof fn rank_after_removal<W>(q:Map<u128,W>, key:u128, target:u128)
    requires q.contains_key(target), key != target,
    ensures q.remove(key).contains_key(target),
        ahead(q.remove(key),target).len() +
            (if key < target && q.contains_key(key) { 1int } else { 0int }) == ahead(q,target).len(),
{
    assert(ahead(q.remove(key),target) =~= ahead(q,target).remove(key));
}

fn other_drop<W>(q:&mut BTreeMap<u128,W>, target:u128, other:u128)
    -> (out:(Option<W>,bool))
    requires btree_map_wf(old(q)), old(q)@.contains_key(target), other != target,
    ensures btree_map_wf(final(q)), final(q)@.contains_key(target),
        ahead(final(q)@,target).len() +
            (if other < target && out.0.is_some() { 1int } else { 0int }) == ahead(old(q)@,target).len(),
        out.1 == !old(q)@.contains_key(other),
{
    let mut ticket=Some(other);
    let result=abandon(q,&mut ticket);
    let again=abandon(q,&mut ticket);
    assert(!again.1 && again.0.is_none());
    proof { rank_after_removal(old(q)@,other,target); }
    result
}

// A service step cannot stutter. A selection at rank zero transfers
// the tracked grant. Otherwise exactly one predecessor is removed.
fn service<W>(q:&mut BTreeMap<u128,W>, target:u128) -> (out:(u128,W))
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)),
        if ahead(old(q)@,target).len() == 0 {
            out.0 == target && !final(q)@.contains_key(target) && out.1 == old(q)@[target]
        } else {
            out.0 < target && final(q)@.contains_key(target)
                && ahead(final(q)@,target).len()+1 == ahead(old(q)@,target).len()
        },
{
    let (id,w) = extract(q).unwrap();
    if id == target {
        assert(ahead(old(q)@,target) =~= Set::<u128>::empty());
    } else {
        assert(id < target);
        proof { rank_after_removal(old(q)@,id,target); }
    }
    (id,w)
}
}

verus! {
// No fairness assumption is needed for this finite bound in service
// steps. Lifting the bound to elapsed time requires actual grant
// progress and an eventual poll of the selected owner.
fn service_bound<W>(q:&mut BTreeMap<u128,W>, target:u128)
    requires btree_map_wf(old(q)), old(q)@.contains_key(target),
    ensures btree_map_wf(final(q)), !final(q)@.contains_key(target),
    decreases ahead(old(q)@,target).len(),
{
    let (id,_) = service(q,target);
    if id != target { service_bound(q,target); }
}

// An absent selected key stays absent after a new arrival. Its next
// poll receives back the unused waker, independent of later selection.
fn repoll<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, selected:u128, later:W, wake:W)
    -> (out:W)
    requires btree_map_wf(old(q)), fresh(old(q)@,*old(next)),
        *old(next)<u128::MAX, selected < *old(next), !old(q)@.contains_key(selected),
    ensures out == wake, btree_map_wf(final(q)), !final(q)@.contains_key(selected),
        final(q)@.contains_key(*old(next)),
{
    let mut ticket = None;
    subscribe(q,next,&mut ticket,later);
    match refresh(q,selected,wake) {
        Err(value) => value,
        Ok(value) => { assert(false); value }
    }
}
}

verus! {
spec fn selected_prefix<W>(q:Map<u128,W>,live:Set<u128>)->bool {
    // Detached grants form a prefix of the remaining live tickets,
    // even if a selected recipient has not polled or observed its wake.
    forall|i:u128,j:u128| #[trigger] live.contains(i) && #[trigger] q.contains_key(j)
        && !q.contains_key(i) ==> i<j
}
}

verus! {
// An immediate guard may only bypass an empty population. Once
// enrolled, only the oldest live ticket may acquire the payload.
spec fn at_front(live:Set<u128>,ticket:Option<u128>)->bool {
    match ticket {
        Some(id)=>live.contains(id) && forall|j:u128| #[trigger] live.contains(j) ==> id<=j,
        None=>live.is_empty(),
    }
}
}
