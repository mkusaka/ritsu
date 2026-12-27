// The private reactor owner is the only inserter. Other workers may
// remove registrations. The table lock serializes count publication.
use vstd::atomic_weak::*;
use vstd::prelude::*;
use vstd::thread_view::ThreadView;

include!("../../ritsu/src/io/occupancy_access.rs");
macro_rules! check_count_access {
    (impl Occupancy {
        pub(crate) fn set(&self,$arg:ident:usize) {
            self.0.store($value:ident,Ordering::Relaxed);
        }
        pub(crate) fn vacant(&self)->bool {
            self.0.load(Ordering::Relaxed)==$zero:literal
        }
    }) => {
verus! {
// The latest owner insertion starts a new interval. Subsequent removals
// can only lower the current number of registrations.
spec fn lower_bound(p:AtomicPointsTo<usize>,start:nat,live:usize)->bool {
    forall|t:nat| start<=t && (#[trigger] p.hist().get(t)).is_some()
        ==> live<=p.hist().get(t).unwrap().0
}

proof fn owner_publish(before:AtomicPointsTo<usize>,after:AtomicPointsTo<usize>,
    writer:ThreadView,published:ThreadView,release:ThreadView,message:ThreadView,
    $arg:usize,stamp:nat)
    requires store_relaxed(before,after,writer,published,release,$value,stamp,message),
        forall|t:nat| #[trigger] before.hist().contains_timestamp(t) ==> t<stamp,
    ensures lower_bound(after,stamp,$arg),
{
    assert forall|t:nat| stamp<=t && (#[trigger] after.hist().get(t)).is_some()
        implies $arg<=after.hist().get(t).unwrap().0 by {
        assert(after.hist().contains_timestamp(t));
        history_insert_contains_timestamp_cases(before.hist(),stamp,$value,message,t);
        assert(t==stamp);
        assert(after.hist().get(t)==Some(($arg,message)));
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
    ensures sample>=live, sample==$zero ==> live==0,
{
    if reader.contains(owner) {
        flag.get_timestamp_monotonic(reader,owner);
        assert(load>=start);
    }
    assert(flag.hist().get(load)==Some((sample,seen)));
}
}
    };
}
occupancy_access!(check_count_access);

verus! {

// Publication records are ordered by the store mutex. A key is the
// (deadline, local stamp) pair with an opaque integer for Instant.
type TimerKey = (int,u64);
struct CountWrite {
    before:AtomicPointsTo<usize>,
    after:AtomicPointsTo<usize>,
    writer:ThreadView,
    published:ThreadView,
    release:ThreadView,
    message:ThreadView,
    stamp:nat,
    keys:Set<TimerKey>,
    count:usize,
}

spec fn publication(s:CountWrite)->bool {
    &&& s.keys.len()==s.count
    &&& store_relaxed(s.before,s.after,s.writer,s.published,s.release,s.count,s.stamp,s.message)
}

spec fn removals(q:Seq<CountWrite>,end:int)->bool {
    &&& 0<=end<q.len()
    &&& forall|i:int| 0<=i<=end ==> publication(#[trigger] q[i])
    &&& forall|i:int| 0<i<=end ==> {
        &&& (#[trigger] q[i]).before==q[i-1].after
        &&& q[i].keys.subset_of(q[i-1].keys)
    }
    &&& forall|t:nat| #[trigger] q[0].before.hist().contains_timestamp(t) ==> t<q[0].stamp
}

proof fn lower_after_removals(q:Seq<CountWrite>,end:int)
    requires removals(q,end),
    ensures lower_bound(q[end].after,q[0].stamp,q[end].count),
    decreases end,
{
    let s=q[end];
    if end==0 {
        owner_publish(s.before,s.after,s.writer,s.published,s.release,s.message,s.count,s.stamp);
    } else {
        lower_after_removals(q,end-1);
        assert(s.keys.subset_of(q[end-1].keys));
        vstd::set_lib::lemma_len_subset(s.keys,q[end-1].keys);
        assert(s.keys.len()<=q[end-1].keys.len());
        foreign_removal(s.before,s.after,s.writer,s.published,s.release,s.message,
            q[0].stamp,q[end-1].count,s.count,s.stamp);
    }
}

proof fn retained_deadline(q:Seq<CountWrite>,end:int,key:TimerKey,
    reader:ThreadView,observed:ThreadView,acquire:ThreadView,sample:usize,load:nat,seen:ThreadView)
    requires removals(q,end),q[end].keys.contains(key),
        q[end].after.get_timestamp(q[0].published)==Some(q[0].stamp),
        reader.contains(q[0].published),
        load_relaxed(q[end].after,reader,observed,acquire,sample,load,seen),
    ensures sample>0,
{
    lower_after_removals(q,end);
    owner_read(q[end].after,q[0].published,reader,observed,acquire,sample,load,seen,q[0].stamp,q[end].count);
    assert(Set::<TimerKey>::empty().insert(key).subset_of(q[end].keys));
    vstd::set_lib::lemma_len_subset(Set::<TimerKey>::empty().insert(key),q[end].keys);
}
}

fn main() {}
