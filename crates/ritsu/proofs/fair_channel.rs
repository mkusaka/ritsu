// Open queue under its mutex. The source projection in fair-queue.py
// checks that both arrivals and retries use these counts and that a
// rejected selected ticket is restored before considering forwarding.
include!("wait_queue.rs");

verus! {
spec fn ahead(overdue:Set<u128>,ticket:u128)->Set<u128> {
    overdue.filter(|k:u128|k<ticket)
}

fn unreserved(available:usize,reserved:usize)->(out:usize)
    ensures out>0 <==> available>reserved,
        available>reserved ==> out==available-reserved,
        available<=reserved ==> out==0,
{
    available.saturating_sub(reserved)
}

fn admits(available:usize,older:usize)->(out:bool)
    ensures out==(available>older),
{
    available>older
}

// Once a loser is overdue, any successful later consumer leaves
// enough units to cover that ticket and every earlier reservation.
proof fn protected(overdue:Set<u128>,key:u128,later:u128)
    requires overdue.contains(key),key<later,
    ensures ahead(overdue,key).len()<ahead(overdue,later).len(),
        ahead(overdue,key).len()<overdue.len(),
{
    let a=ahead(overdue,key);
    let b=ahead(overdue,later);
    assert(!a.contains(key));
    assert(a.insert(key).subset_of(b));
    assert(b.subset_of(overdue));
    vstd::set_lib::lemma_len_subset(a.insert(key),b);
    vstd::set_lib::lemma_len_subset(b,overdue);
}

fn later_turn(available:usize,reserved:usize,older:usize,registered:bool,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(key):Ghost<u128>,Ghost(later):Ghost<u128>)
    ->(take:bool)
    requires overdue.contains(key),key<later,reserved==overdue.len(),
        older==ahead(overdue,later).len(),
    ensures take ==> available>=ahead(overdue,key).len()+2,
{
    proof {protected(overdue,key,later);}
    if registered {admits(available,older)} else {unreserved(available,reserved)>0}
}

spec fn earlier(waiting:Set<u128>,id:u128)->bool {
    exists|k:u128| #[trigger] waiting.contains(k) && k<id
}

// The rejected retry transfers at most one other observer. Keep the
// observer paired with its key until after the mutex has been released.
fn restore_retry<W>(waiting:&mut BTreeMap<u128,W>,id:u128,waker:W,available:usize,
    Ghost(overdue):Ghost<Set<u128>>)->(out:(Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),!old(waiting)@.contains_key(id),
        available<=ahead(overdue,id).len(),
    ensures btree_map_wf(final(waiting)),out.1@==overdue.insert(id),
        final(waiting)@.contains_key(id) && final(waiting)@[id]==waker,
        out.0.is_some()==(available>0 && earlier(old(waiting)@.dom(),id)),
        match out.0 {
            Some((k,w))=>k<id && old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                && final(waiting)@==old(waiting)@.insert(id,waker).remove(k)
                && forall|j:u128| #[trigger] old(waiting)@.contains_key(j) ==> k<=j,
            None=>final(waiting)@==old(waiting)@.insert(id,waker),
        },
{
    let ghost marked=overdue.insert(id);
    let replaced=waiting.insert(id,waker);
    assert(replaced.is_none());
    let choice=first(waiting);
    assert(waiting@.contains_key(id));
    assert(choice.is_some());
    let oldest=choice.unwrap();
    assert(waiting@.contains_key(oldest));
    assert((oldest<id)==earlier(old(waiting)@.dom(),id)) by {
        if earlier(old(waiting)@.dom(),id) {
            let j=choose|j:u128| #[trigger] old(waiting)@.dom().contains(j) && j<id;
            assert(waiting@.contains_key(j));
        } else if oldest<id {
            assert(old(waiting)@.contains_key(oldest));
            assert(old(waiting)@.dom().contains(oldest));
        }
    }
    let forward=if available>0 && oldest<id {
        let ghost prior=waiting@;
        let (k,w)=extract(waiting).unwrap();
        assert(prior.contains_key(oldest));
        assert(k<=oldest);
        assert forall|j:u128| #[trigger] old(waiting)@.contains_key(j) implies k<=j by {
            assert(prior.contains_key(j));
        }
        Some((k,w))
    } else {None};
    (forward,Ghost(marked))
}

// The last selected retry cannot go back to sleep with a usable unit.
// Every older overdue ticket is either waiting or independently selected.
proof fn forwarding_required(waiting:Set<u128>,selected:Set<u128>,overdue:Set<u128>,id:u128,
    available:usize)
    requires overdue.subset_of(waiting.union(selected)),selected.contains(id),
        !waiting.contains(id),0<available<=ahead(overdue,id).len(),
    ensures earlier(waiting,id) || earlier(selected,id),
{
    let older=ahead(overdue,id);
    assert(!older.is_empty());
    let k=choose|k:u128| #[trigger] older.contains(k);
    assert(overdue.contains(k));
    assert(waiting.contains(k) || selected.contains(k));
}

fn denied_cut<W>(waiting:&mut BTreeMap<u128,W>,id:u128,waker:W,available:usize,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),!old(waiting)@.contains_key(id),
        selected.contains(id),overdue.subset_of(old(waiting)@.dom().union(selected)),
        available<=ahead(overdue,id).len(),
    ensures btree_map_wf(final(waiting)),out.1@==overdue.insert(id),
        final(waiting)@.contains_key(id) && final(waiting)@[id]==waker,
        available>0 ==> out.0.is_some() || earlier(selected.remove(id),id),
{
    let out=restore_retry(waiting,id,waker,available,Ghost(overdue));
    if available>0 && out.0.is_none() {
        proof {
            forwarding_required(old(waiting)@.dom(),selected,overdue,id,available);
            assert(earlier(selected,id));
            let j=choose|j:u128| #[trigger] selected.contains(j) && j<id;
            assert(selected.remove(id).contains(j));
        }
    }
    out
}
}
