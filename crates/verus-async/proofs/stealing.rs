// Arbitrary worker pair. A job is an immutable ghost identity, including
// its admission policy. Held minus queued is the owner-local population.
use vstd::prelude::*;

verus! {
struct Job {
    serial: nat,
    home: nat,
    movable: bool,
}

struct Inbox {
    worker: nat,
    closed: bool,
    live: nat,
    held: Set<Job>,
    queued: Set<Job>,
}

spec fn valid(s: Inbox, cap: nat) -> bool {
    &&& 0 < cap <= usize::MAX
    &&& s.live <= cap
    &&& s.live == s.held.len()
    &&& forall |j: Job| #[trigger] s.queued.contains(j) ==>
        s.held.contains(j) && j.home == s.worker
    &&& forall |j: Job| #[trigger] s.held.contains(j) ==>
        j.movable || j.home == s.worker
}

spec fn admit(s: Inbox, j: Job) -> Inbox {
    Inbox {
        live: s.live + 1,
        held: s.held.insert(j),
        queued: s.queued.insert(j),
        ..s
    }
}

spec fn claim(s: Inbox, j: Job) -> Inbox {
    Inbox { queued: s.queued.remove(j), ..s }
}

// The same decrement occurs for a discarded inbox job and a local release.
spec fn remove(s: Inbox, j: Job) -> Inbox {
    Inbox {
        live: (s.live - 1) as nat,
        held: s.held.remove(j),
        queued: s.queued.remove(j),
        ..s
    }
}

spec fn eligible(src: Inbox, dst: Inbox, j: Job, cap: nat) -> bool {
    &&& src.worker != dst.worker
    &&& !src.closed && !dst.closed
    &&& dst.live != cap && dst.queued.is_empty()
    &&& src.queued.contains(j) && j.movable
}

spec fn receive(dst: Inbox, j: Job) -> Inbox {
    Inbox { held: dst.held.insert(j), live: dst.live + 1, ..dst }
}

proof fn empty(worker: nat, cap: nat)
    requires 0 < cap <= usize::MAX,
    ensures valid(Inbox {
        worker, closed: false, live: 0, held: Set::empty(), queued: Set::empty(),
    }, cap),
{}

proof fn admission(s: Inbox, j: Job, cap: nat)
    requires valid(s, cap), !s.closed, s.live != cap,
        j.home == s.worker, !s.held.contains(j),
    ensures
        valid(admit(s, j), cap),
        admit(s, j).live == s.live + 1 <= usize::MAX,
        admit(s, j).queued.contains(j),
{}

spec fn try_admit(s: Inbox, j: Job, cap: nat) -> Inbox {
    if s.closed || s.live == cap { s } else { admit(s, j) }
}

proof fn admission_gate(s: Inbox, j: Job, cap: nat)
    requires valid(s, cap), j.home == s.worker, !s.held.contains(j),
    ensures ({
        let t = try_admit(s, j, cap);
        &&& valid(t, cap)
        &&& (t.held.contains(j) <==> !s.closed && s.live < cap)
        &&& (s.closed || s.live == cap) ==> t == s
    }),
{
    if !s.closed && s.live != cap { admission(s, j, cap); }
}

proof fn local_claim(s: Inbox, j: Job, cap: nat)
    requires valid(s, cap), !s.closed, s.queued.contains(j),
    ensures
        valid(claim(s, j), cap),
        claim(s, j).live == s.live,
        claim(s, j).held.contains(j),
        !claim(s, j).queued.contains(j),
        j.home == s.worker,
{}

proof fn release(s: Inbox, j: Job, cap: nat)
    requires valid(s, cap), s.held.contains(j),
    ensures
        s.live > 0,
        valid(remove(s, j), cap),
        remove(s, j).live + 1 == s.live,
        !remove(s, j).held.contains(j),
        !remove(s, j).queued.contains(j),
        s.live == cap ==> remove(s, j).live < cap,
{}

proof fn transfer(src: Inbox, dst: Inbox, j: Job, cap: nat)
    requires valid(src, cap), valid(dst, cap),
        src.held.disjoint(dst.held), eligible(src, dst, j, cap),
    ensures ({
        let a = remove(src, j);
        let b = receive(dst, j);
        &&& valid(a, cap) && valid(b, cap)
        &&& a.live + 1 == src.live && b.live == dst.live + 1 <= usize::MAX
        &&& a.live + b.live == src.live + dst.live
        &&& a.held.disjoint(b.held)
        &&& a.held.union(b.held) == src.held.union(dst.held)
        &&& !a.held.contains(j) && b.held.contains(j) && !b.queued.contains(j)
        &&& forall |k: Job| k != j ==> (
            a.held.contains(k) == src.held.contains(k) &&
            b.held.contains(k) == dst.held.contains(k))
    }),
{
    release(src, j, cap);
    assert(!dst.held.contains(j));
    assert(remove(src, j).held.union(receive(dst, j).held)
        =~= src.held.union(dst.held));
}

// With no intervening action, dropping the transferred job restores the
// destination's original reservations. The source cannot release it again.
proof fn release_after_transfer(src: Inbox, dst: Inbox, j: Job, cap: nat)
    requires valid(src, cap), valid(dst, cap),
        src.held.disjoint(dst.held), eligible(src, dst, j, cap),
    ensures
        !remove(src, j).held.contains(j),
        remove(receive(dst, j), j) == dst,
        !eligible(receive(dst, j), src, j, cap),
{
    transfer(src, dst, j, cap);
    release(receive(dst, j), j, cap);
    assert(!dst.held.contains(j));
    assert(remove(receive(dst, j), j).held =~= dst.held);
    assert(remove(receive(dst, j), j).queued =~= dst.queued);
}

proof fn preserve_other_workers(src: Inbox, dst: Inbox, other: Inbox, j: Job)
    requires src.held.disjoint(other.held), dst.held.disjoint(other.held), src.held.contains(j),
    ensures
        remove(src, j).held.disjoint(other.held),
        receive(dst, j).held.disjoint(other.held),
{}

proof fn pinned_or_started(src: Inbox, dst: Inbox, j: Job, cap: nat)
    requires valid(src, cap), src.held.contains(j), !j.movable || !src.queued.contains(j),
    ensures
        !eligible(src, dst, j, cap),
        !j.movable ==> j.home == src.worker,
{}

proof fn close(s: Inbox, dst: Inbox, j: Job, cap: nat)
    requires valid(s, cap),
    ensures ({
        let t = Inbox { closed: true, ..s };
        &&& valid(t, cap) && t.live == s.live
        &&& !eligible(t, dst, j, cap) && !eligible(dst, t, j, cap)
    }),
{}
}

fn main() {}

// Reuse the live counter proof from the actual mutex-backed worker.
// A drained credit represents a job already absent from held. Its
// physical count may lag this projection until the next locked turn.
mod return_counts {
    include!("../../ritsu/proofs/returns.rs");
    verus! {
        pub(super) fn transfer_count(src:&mut usize,dst:&mut usize)
            requires *old(src)>0,*old(dst)<usize::MAX,
            ensures *final(src)+1==*old(src),*final(dst)==*old(dst)+1,
        {
            transfer_live(src,dst);
        }
    }
}

verus! {
fn drain_and_admit(live:&mut usize,batch:usize,cap:usize,closed:bool,
    Ghost(s):Ghost<Inbox>,Ghost(j):Ghost<Job>)->(ok:bool)
    requires valid(s,cap as nat),j.home==s.worker,!s.held.contains(j),
        *old(live)==s.live+batch,*old(live)<=cap,closed==s.closed,
    ensures ({
        let next=try_admit(s,j,cap as nat);
        &&& valid(next,cap as nat)
        &&& ok==next.held.contains(j)
        &&& ok==(!closed && s.live<cap)
        &&& *final(live)==next.live+(if closed {batch as nat}else{0nat})
    }),
{
    proof {admission_gate(s,j,cap as nat);}
    if closed {return false;}
    return_counts::apply_returns(live,batch);
    if *live==cap {return false;}
    return_counts::admit_live(live);
    true
}

// The source need not be drained before a steal. Its outstanding
// credits survive unchanged. Only the destination reclaims its batch.
fn drain_then_move(src:&mut usize,dst:&mut usize,batch:usize,cap:usize,
    Ghost(a):Ghost<Inbox>,Ghost(b):Ghost<Inbox>,Ghost(j):Ghost<Job>,Ghost(debt):Ghost<nat>)
    requires valid(a,cap as nat),valid(b,cap as nat),a.held.disjoint(b.held),
        eligible(a,b,j,cap as nat),
        *old(src)==a.live+debt,*old(src)<=cap,
        *old(dst)==b.live+batch,*old(dst)<=cap,
    ensures *final(src)==remove(a,j).live+debt,*final(dst)==receive(b,j).live,
        *final(src)+*final(dst)+batch==*old(src)+*old(dst),
        remove(a,j).held.disjoint(receive(b,j).held),
        receive(b,j).held.contains(j),!remove(a,j).held.contains(j),
{
    proof {
        transfer(a,b,j,cap as nat);
        release(a,j,cap as nat);
    }
    return_counts::apply_returns(dst,batch);
    return_counts::transfer_count(src,dst);
}
}
