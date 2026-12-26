// The latch mutex passes each predecessor's post-store view to the
// next finisher. Reuse the sticky true history of an abort flag.
include!("worker_abort.rs");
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
                ensures Ordering::$put==abort_store(), Ordering::$get==Ordering::Acquire,
            {}
        }
    };
}
worker_error_steps!(checked_error);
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

proof fn at_zero(stores:Seq<Abort>,i:int,init:nat,initial:ThreadView,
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
