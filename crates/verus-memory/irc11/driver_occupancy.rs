// The private reactor owner is the only inserter. Other workers may
// remove registrations. The table lock serializes count publication.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;

verus! {
// The latest owner insertion starts a new interval. Subsequent removals
// can only lower the current number of registrations.
spec fn lower_bound(p:AtomicPointsTo<usize>,start:nat,live:usize)->bool {
    forall|t:nat| start<=t && (#[trigger] p.hist().get(t)).is_some()
        ==> live<=p.hist().get(t).unwrap().0
}

proof fn owner_publish(before:AtomicPointsTo<usize>,after:AtomicPointsTo<usize>,
    writer:ThreadView,published:ThreadView,release:ThreadView,message:ThreadView,
    live:usize,stamp:nat)
    requires store_relaxed(before,after,writer,published,release,live,stamp,message),
        forall|t:nat| #[trigger] before.hist().contains_timestamp(t) ==> t<stamp,
    ensures lower_bound(after,stamp,live),
{
    assert forall|t:nat| stamp<=t && (#[trigger] after.hist().get(t)).is_some()
        implies live<=after.hist().get(t).unwrap().0 by {
        assert(after.hist().contains_timestamp(t));
        history_insert_contains_timestamp_cases(before.hist(),stamp,live,message,t);
        assert(t==stamp);
        assert(after.hist().get(t)==Some((live,message)));
    }
}

proof fn foreign_removal(before:AtomicPointsTo<usize>,after:AtomicPointsTo<usize>,
    writer:ThreadView,published:ThreadView,release:ThreadView,message:ThreadView,
    start:nat,prior:usize,live:usize,stamp:nat)
    requires lower_bound(before,start,prior),live<=prior,
        store_relaxed(before,after,writer,published,release,live,stamp,message),
    ensures lower_bound(after,start,live),
{
    assert forall|t:nat| start<=t && (#[trigger] after.hist().get(t)).is_some()
        implies live<=after.hist().get(t).unwrap().0 by {
        if t==stamp {assert(after.hist().get(t)==Some((live,message)));}
        else {assert(after.hist().get(t)==before.hist().get(t));}
    }
}

// A stale high count may cost an extra poll. A stale zero from before
// the owner's last insertion cannot suppress service for a live socket.
proof fn owner_read(flag:AtomicPointsTo<usize>,owner:ThreadView,reader:ThreadView,
    observed:ThreadView,acquire:ThreadView,sample:usize,load:nat,seen:ThreadView,
    start:nat,live:usize)
    requires lower_bound(flag,start,live),
        flag.get_timestamp(owner)==Some(start),
        reader.contains(owner) || cfg!(forget_owner_cut),
        load_relaxed(flag,reader,observed,acquire,sample,load,seen),
    ensures sample>=live, sample==0 ==> live==0,
{
    if reader.contains(owner) {
        flag.get_timestamp_monotonic(reader,owner);
        assert(load>=start);
    }
    assert(flag.hist().get(load)==Some((sample,seen)));
}
}
fn main() {}
