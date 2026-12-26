// TicketExecutor::abort posts after a sticky store. Cancellation may be
// the first wake or may merge with an already published byte.
include!("ticket_gate.rs");
include!("../../ritsu/src/ticket_abort.rs");

macro_rules! check_abort {
    (fn request_abort($flag:ident:&AtomicBool) {
        $write:ident.store(true,Ordering::$store:ident);
     }
     fn can_poll($slot:ident:&AtomicBool)->bool {
        !$read:ident.load(Ordering::$load:ident)
     }) => {
        verus! {
            spec fn abort_store()->Ordering {Ordering::$store}
            spec fn abort_load()->Ordering {Ordering::$load}
            spec fn allowed(value:bool)->bool {
                if cfg!(abort_ignore_control) {true} else {!value}
            }
        }
    }
}
abort_steps!(check_abort);
verus! {
struct Abort {
    before:AtomicPointsTo<bool>,
    after:AtomicPointsTo<bool>,
    start:ThreadView,
    end:ThreadView,
    msg:ThreadView,
    ts:nat,
}
spec fn posted(a:Abort)->bool {
    &&& abort_store()==Ordering::Release
    &&& store_release(a.before,a.after,a.start,a.end,true,a.ts,a.msg)
}

// The initial false and all subsequent true stores are for one
// generation. The exclusive reset that precedes reuse starts a new one.
spec fn sticky(pt:AtomicPointsTo<bool>,since:nat)->bool {
    forall|t:nat|t>=since && #[trigger] pt.hist().contains_timestamp(t)
        ==> pt.hist().get(t).unwrap().0
}

proof fn repeat(previous:AtomicPointsTo<bool>,a:Abort,first:nat)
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
proof fn sticky_prefix(stores:Seq<Abort>,last:int,index:int,init:nat,view:ThreadView)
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

proof fn skip(value:bool)
    requires value,
    ensures !allowed(value),
{}

proof fn cancelled_in_burst(a:Abort,stores:Seq<Abort>,index:int,init:nat,view:ThreadView,
        g:Seq<Rmw<u8>>,first:int,abort:int,last:int,
        fifo:Seq<Rmw<u64>>,put:int,take:int,flag:AtomicPointsTo<bool>,
        before:ThreadView,after:ThreadView,msg:ThreadView,time:nat,value:bool)
    requires 0<=index<stores.len(),a==stores[index],flag==stores.last().after,
        stores[0].before.hist().is_singleton(init,(false,view)),
        forall|i:int|0<=i<stores.len() ==> posted(#[trigger] stores[i]) && init<stores[i].ts,
        forall|i:int|0<i<stores.len() ==> #[trigger] stores[i].before==stores[i-1].after,
        burst(g,first,last),first<=abort<last,g[abort].start.contains(a.end),
        g[last].order==begin_order(),g[last].next==IDLE,
        chain(fifo,put,take),put<take,fifo[put].order==commit(),fifo[take].order==commit(),
        fifo[put].start.contains(g[first].end),g[last].start.contains(fifo[take].end),
        before.contains(g[last].end),abort_load()==Ordering::Acquire,
        load_acquire(flag,before,after,value,time,msg),
    ensures !allowed(value),time>=a.ts,
        publishes(g[abort].previous)==(abort==first),after.contains(a.start),
{
    sticky_prefix(stores,stores.len()-1,index,init,view);
    unique_claim(g,first,last);
    owner_begin(g,first,last,fifo,put,take);
    assert(g[last].end.contains(g[abort].start));
    ThreadView::contains_trans(g[last].end,g[abort].start,a.end);
    ThreadView::contains_trans(before,g[last].end,a.end);
    flag.get_timestamp_loc(a.after,a.end);
    flag.get_timestamp_monotonic(before,a.end);
    assert(time>=a.ts);
    assert(flag.hist().contains_timestamp(time));
    skip(value);
    ThreadView::contains_strict_contains(a.end,a.start);
    ThreadView::contains_trans(before,a.end,a.start);
    ThreadView::contains_trans(after,before,a.start);
}
}
