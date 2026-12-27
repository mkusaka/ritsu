// The latch mutex passes each predecessor's post-store view to the
// next finisher. The flag never returns to false.
include!("queue.rs");
include!("../../ritsu/src/worker_error_steps.rs");

macro_rules! checked_error {
    (fn depart<R>(flag:&AtomicBool,failed:bool,finish:impl FnOnce()->R)->R {
        if failed {flag.store(true,Ordering::$put:ident);}
        finish()
    }
    fn failed_worker(flag:&AtomicBool)->bool {
        flag.load(Ordering::$get:ident)
    }) => {
        verus! {
            proof fn orders()
                ensures Ordering::$put==Ordering::Release, Ordering::$get==Ordering::Acquire,
            {}
        }
    };
}
worker_error_steps!(checked_error);
verus! {
struct Failure {
    before:AtomicPointsTo<bool>,
    after:AtomicPointsTo<bool>,
    start:ThreadView,
    end:ThreadView,
    msg:ThreadView,
    ts:nat,
}
spec fn posted(a:Failure)->bool {
    &&& store_release(a.before,a.after,a.start,a.end,true,a.ts,a.msg)
}

// The initial false and all later true stores of one latch.
spec fn sticky(pt:AtomicPointsTo<bool>,since:nat)->bool {
    forall|t:nat|t>=since && #[trigger] pt.hist().contains_timestamp(t)
        ==> pt.hist().get(t).unwrap().0
}

proof fn repeat(previous:AtomicPointsTo<bool>,a:Failure,first:nat)
    requires posted(a),previous==a.before,sticky(previous,first),
    ensures sticky(a.after,first),a.after.loc()==previous.loc(),
{
    assert forall|t:nat| t>=first && #[trigger] a.after.hist().contains_timestamp(t)
            implies a.after.hist().get(t).unwrap().0 by {
        history_insert_contains_timestamp_cases(previous.hist(),a.ts,true,a.msg,t);
        if t==a.ts {
            history_insert_contains_inserted_timestamp(previous.hist(),a.ts,true,a.msg);
        } else {
            assert(previous.hist().contains_timestamp(t));
        }
    }
}

// Store order in this list is proof-history insertion order. Concurrent
// writers need not choose increasing timestamps relative to one another.
proof fn sticky_prefix(stores:Seq<Failure>,last:int,index:int,init:nat,view:ThreadView)
    requires 0<=index<=last<stores.len(),
        stores[0].before.hist().is_singleton(init,(false,view)),
        forall|i:int|0<=i<=last ==> posted(#[trigger] stores[i]) && init<stores[i].ts,
        forall|i:int|0<i<=last ==> #[trigger] stores[i].before==stores[i-1].after,
    ensures sticky(stores[last].after,init+1),
        stores[last].after.loc()==stores[index].after.loc(),
    decreases last,
{
    let current=stores[last];
    if last==0 {
        assert forall|t:nat|t>=init+1 && #[trigger] current.before.hist().contains_timestamp(t)
            implies current.before.hist().get(t).unwrap().0 by {assert(false);}
    } else {
        sticky_prefix(stores,last-1,if index==last {0int} else {index},init,view);
    }
    repeat(current.before,current,init+1);
}
}
verus! {
proof fn propagate(xs:Seq<ThreadView>,k:int,j:int,view:ThreadView)
    requires 0<=k<=j<xs.len(),xs[k].contains(view),
        forall|m:int|k<m<xs.len() ==> #[trigger] xs[m].contains(xs[m-1]),
    ensures xs[j].contains(view),
    decreases j-k,
{
    if k<j {
        propagate(xs,k,j-1,view);
        ThreadView::contains_trans(xs[j],xs[j-1],view);
    }
}

proof fn at_zero(stores:Seq<Failure>,i:int,init:nat,initial:ThreadView,
        exits:Seq<ThreadView>,k:int,before:ThreadView,after:ThreadView,
        value:bool,time:nat,msg:ThreadView)
    requires 0<=i<stores.len(),0<=k<exits.len(),
        stores[0].before.hist().is_singleton(init,(false,initial)),
        forall|j:int|0<=j<stores.len() ==> posted(#[trigger] stores[j]) && init<stores[j].ts,
        forall|j:int|0<j<stores.len() ==> #[trigger] stores[j].before==stores[j-1].after,
        exits[k].contains(stores[i].end),
        forall|j:int|k<j<exits.len() ==> #[trigger] exits[j].contains(exits[j-1]),
        !cfg!(skip_latch_control) ==> before.contains(exits.last()),
        load_acquire(stores.last().after,before,after,value,time,msg),
    ensures value && time>=stores[i].ts,
{
    orders();
    sticky_prefix(stores,stores.len()-1,i,init,initial);
    let a=stores[i];
    let flag=stores.last().after;
    propagate(exits,k,exits.len()-1,a.end);
    ThreadView::contains_trans(before,exits.last(),a.end);
    flag.get_timestamp_loc(a.after,a.end);
    flag.get_timestamp_monotonic(before,a.end);
    assert(time>=a.ts);
    assert(flag.hist().contains_timestamp(time));
}
}
