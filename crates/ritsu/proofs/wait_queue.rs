use vstd::prelude::*;
include!("../src/primitives/wait_steps.rs");

macro_rules! checked {
    (fn next_ticket($id:ident: u128) -> Option<u128> $body:block
     fn forward($removed:ident: bool) -> bool $transfer:block) => {
        verus! {
            fn next_ticket($id:u128) -> (out: Option<u128>)
                ensures out.is_none() <==> $id == u128::MAX,
                    out.is_some() ==> out.unwrap() == $id + 1,
            $body
            fn forward($removed:bool) -> (out: bool)
                ensures out == !$removed,
            $transfer
        }
    }
}
wait_steps!(checked);

verus! {
spec fn fresh<W>(queue: Map<u128,W>, next:u128) -> bool {
    forall|i:u128| #[trigger] queue.contains_key(i) ==> i < next
}

// The map interface must insert at a fresh key and remove by identity.
// This proof does not cover the standard B-tree implementation.
proof fn register_then_cancel<W>(before:Map<u128,W>,id:u128,next:u128,value:W)
    requires fresh(before,id), next == id + 1,
    ensures
        !before.contains_key(id),
        fresh(before.insert(id,value),next),
        before.insert(id,value).remove(id) == before,
{
    assert(before.insert(id,value).remove(id) =~= before);
}

fn cancellation<W>(removed:Option<W>, Ghost(pending):Ghost<Map<u128,W>>, Ghost(ticket):Ghost<u128>)
    -> (transfer:bool)
    requires removed.is_some() == pending.contains_key(ticket),
        removed.is_some() ==> removed.unwrap() == pending[ticket],
    ensures transfer == !pending.contains_key(ticket),
{
    forward(removed.is_some())
}
}
fn main(){}
use std::collections::BTreeMap;
use vstd::std_specs::btree::*;
use vstd::std_specs::iter::IteratorSpec;
use vstd::laws_cmp::obeys_cmp;

macro_rules! checked_map {
    (fn book<W>($b:ident: &mut BTreeMap<u128,W>, $n:ident: &mut u128, $x:ident: W) -> u128 $book:block
     fn refresh<W>($r:ident: &mut BTreeMap<u128,W>, $i:ident: u128, $v:ident: W) -> Result<W,W> $refresh:block
     fn withdraw<W>($a:ident: &mut BTreeMap<u128,W>, $id:ident: u128) -> Option<W> $withdraw:block
     fn first<W>($m:ident: &BTreeMap<u128,W>) -> Option<u128> {
         let $keys:ident = $map:ident.keys();
         $($selection:tt)*
     }
     fn extract<W>($q:ident: &mut BTreeMap<u128,W>) -> Option<(u128,W)> $extract:block
     fn detach<W>($d:ident: &mut BTreeMap<u128,W>) -> BTreeMap<u128,W> $detach:block) => {
        verus! {
            fn book<W>($b:&mut BTreeMap<u128,W>, $n:&mut u128, $x:W) -> (out:u128)
                requires btree_map_wf(old($b)), fresh(old($b)@,*old($n)), *old($n)<u128::MAX,
                ensures out == *old($n), *final($n) == out + 1,
                    btree_map_wf(final($b)), final($b)@ == old($b)@.insert(out,$x),
                    fresh(final($b)@,*final($n)),
            $book

            fn refresh<W>($r:&mut BTreeMap<u128,W>, $i:u128, $v:W) -> (out:Result<W,W>)
                requires btree_map_wf(old($r)),
                ensures btree_map_wf(final($r)), final($r)@.dom() == old($r)@.dom(),
                    if old($r)@.contains_key($i) {
                        out == Ok::<W,W>(old($r)@[$i]) && final($r)@ == old($r)@.insert($i,$v)
                    } else {
                        out == Err::<W,W>($v) && final($r)@ == old($r)@
                    },
            $refresh

            fn withdraw<W>($a:&mut BTreeMap<u128,W>, $id:u128) -> (out:Option<W>)
                requires btree_map_wf(old($a)),
                ensures btree_map_wf(final($a)), final($a)@ == old($a)@.remove($id),
                    out == (if old($a)@.contains_key($id) { Some(old($a)@[$id]) } else { None }),
            $withdraw

            fn first<W>($m:&BTreeMap<u128,W>) -> (out:Option<u128>)
                requires btree_map_wf($m),
                ensures match out {
                    Some(k) => $m@.contains_key(k) && forall|j:u128| #[trigger] $m@.contains_key(j) ==> k<=j,
                    None => $m@ == Map::<u128,W>::empty(),
                },
            {
                let $keys = $map.keys();
                let ghost ks = $keys.remaining();
                proof {
                    assert(key_obeys_cmp_spec::<u128>());
                    assert(ks.unref().to_set() == $m@.dom());
                    assert(increasing_seq(ks));
                    assert(obeys_cmp::<u128>());
                    if ks.len() > 0 {
                        assert(ks.unref().to_set().contains(ks.unref()[0]));
                        assert forall|j:u128| #[trigger] $m@.contains_key(j) implies *ks[0] <= j by {
                            assert(ks.unref().contains(j));
                            let i = choose|i:int| 0<=i<ks.unref().len() && ks.unref()[i] == j;
                            assert(*ks[i] == j);
                            if i>0 {
                                assert(<&u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&ks[0], &ks[i]) is Less);
                                assert(<u128 as vstd::std_specs::cmp::OrdSpec>::cmp_spec(ks[0],ks[i]) is Less);
                            }
                        }
                    } else {
                        assert(ks.unref() =~= Seq::<u128>::empty());
                        assert($m@ =~= Map::<u128,W>::empty());
                    }
                }
                $($selection)*
            }

            fn extract<W>($q:&mut BTreeMap<u128,W>) -> (out:Option<(u128,W)>)
                requires btree_map_wf(old($q)),
                ensures btree_map_wf(final($q)), match out {
                    Some((k,w)) => old($q)@.contains_key(k) && old($q)@[k] == w
                        && final($q)@ == old($q)@.remove(k)
                        && forall|j:u128| #[trigger] old($q)@.contains_key(j) ==> k<=j,
                    None => old($q)@ == Map::<u128,W>::empty() && final($q)@ == old($q)@,
                },
            $extract

            fn detach<W>($d:&mut BTreeMap<u128,W>) -> (out:BTreeMap<u128,W>)
                requires btree_map_wf(old($d)),
                ensures btree_map_wf(final($d)), btree_map_wf(&out),
                    final($d)@ == Map::<u128,W>::empty(), out@ == old($d)@,
            $detach
        }
    }
}
ticket_map!(checked_map);

verus! {
// One user replaces its waker then cancels. Whether selection or
// withdrawal wins, the second waiter receives exactly one grant.
fn race<W>(initial: W, replacement: W, survivor: W, cancel_first: bool)
    -> (out:(W,W,W))
    ensures out == (initial,replacement,survivor),
{
    let mut pending = BTreeMap::<u128,W>::new();
    let mut next = 0u128;
    assert(fresh(pending@,next));
    let first = book(&mut pending, &mut next, initial);
    let second = book(&mut pending, &mut next, survivor);
    let prev = match refresh(&mut pending, first, replacement) {Ok(v)=>v,Err(v)=> {assert(false);v}};
    let removed = if cancel_first {
        let prior = withdraw(&mut pending, first);
        let owed = forward(prior.is_some()); assert(!owed);
        prior.unwrap()
    } else {
        let (id, callback) = extract(&mut pending).unwrap();
        assert(id == first);
        let prior = withdraw(&mut pending, first);
        let owed = forward(prior.is_some()); assert(owed);
        callback
    };
    assert(pending@ =~= Map::<u128,W>::empty().insert(second, survivor));
    assert(pending@.contains_key(second));
    assert(removed == replacement);
    let (id, wake) = extract(&mut pending).unwrap();
    assert(id == second);
    assert(pending@ =~= Map::<u128,W>::empty());
    let extra = extract(&mut pending);
    assert(extra.is_none());
    (prev,removed,wake)
}

fn broadcast_boundary<W>(original: W, later: W) -> (out:(W,W))
    ensures out == (original,later),
{
    let mut live = BTreeMap::<u128,W>::new();
    let mut next = 0u128;
    assert(fresh(live@,next));
    let id = book(&mut live, &mut next, original);
    let mut batch = detach(&mut live);
    assert(fresh(live@,next));
    let successor = book(&mut live, &mut next, later);
    let stale = withdraw(&mut live,id);
    assert(stale.is_none());
    let (selected,wake) = extract(&mut batch).unwrap();
    assert(selected == id);
    let current = withdraw(&mut live,successor).unwrap();
    (wake,current)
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
