// One modification order for the lifetime of one cancellation flag.
include!("queue.rs");
include!("../../ritsu/src/sync/token_steps.rs");
include!("../../verus-async/src/cancellation.rs");

macro_rules! flag_orders {
    (fn set_token($a:ident:&AtomicBool)->bool {
         $w:ident.swap(true,Ordering::$swap:ident)
     }
     fn read_token($b:ident:&AtomicBool)->bool {
         $r:ident.load(Ordering::$load:ident)
     }) => {
        verus! {
            spec fn swap_order()->Ordering {
                if cfg!(weak_token_control) {Ordering::Relaxed} else {Ordering::$swap}
            }
            spec fn read_order()->Ordering {Ordering::$load}
        }
    };
}
token_steps!(flag_orders);

verus! {
spec fn cancels(q:Seq<Rmw<bool>>,last:int)->bool {
    &&& chain(q,0,last) && !q[0].previous
    &&& forall|i:int|0<=i<=last ==> #[trigger] q[i].next && q[i].order==swap_order()
}

// Only the first swap detaches waiters. Each subsequent exchange also
// acquires its predecessor's published writes, including the winner's.
proof fn winner(q:Seq<Rmw<bool>>,last:int)
    requires cancels(q,last),
    ensures forall|k:int|0<=k<=last ==> (#[trigger] q[k].previous == (k!=0)),
        forall|k:int|0<k<=last ==> #[trigger] q[k].end.contains(q[0].start),
{
    reveal(linked);
    assert forall|k:int|0<=k<=last implies (#[trigger] q[k].previous == (k!=0)) by {
        if k>0 {link(q[k-1],q[k]);}
    }
    assert forall|k:int|0<k<=last implies #[trigger] q[k].end.contains(q[0].start) by {
        if sends(q[0]) && receives(q[k]) {visible(q,0,k);}
    }
}

fn detach_right<T>(previous:bool,queue:T,Ghost(q):Ghost<Seq<Rmw<bool>>>,Ghost(i):Ghost<int>)
    ->(out:Option<T>)
    requires cancels(q,i),previous==q[i].previous,
    ensures out==if i==0 {Some(queue)} else {None},
{
    proof {winner(q,i);}
    sticky_broadcast!(publish previous,queue)
}

// A read may be stale before synchronization. This case starts at
// the observed release-sequence prefix, not the latest wall-clock swap.
proof fn sees_cancellation(q:Seq<Rmw<bool>>,last:int,start:ThreadView,end:ThreadView,
    value:bool,msg:ThreadView)
    requires cancels(q,last),
        load_acquire(q[last].after,start,end,value,q[last].op.load_timestamp+1,msg),
    ensures value,read_order()==Ordering::Acquire,end.contains(q[0].start),
{
    reveal(linked);
    let c=q[last];
    if sends(q[0]) {carries(q,0,last);}
    assert(c.after.hist().get(c.op.load_timestamp+1)==Some((c.next,c.op.store_message_view)));
    ThreadView::contains_trans(end,msg,q[0].start);
}
}

verus! {
// Once the lock handoff or wake carries the winning swap, the subscriber
// cannot read the initial false. Repeated publishers may have advanced
// the history since the subscriber acquired the mutex.
proof fn suffix(q:Seq<Rmw<bool>>,j:int,init:ThreadView,t:nat,v:bool,msg:ThreadView)
    requires cancels(q,j),q[0].before.hist().is_singleton(q[0].op.load_timestamp,(false,init)),
        q[j].after.hist().get(t)==Some((v,msg)), t>q[0].op.load_timestamp,
    ensures v,
    decreases j,
{
    reveal(linked);
    let c=q[j];
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        assert(c.after.hist().get(ts)==Some((c.next,c.op.store_message_view)));
    } else if j>0 {
        suffix(q,j-1,init,t,v,msg);
    } else {assert(false);}
}
proof fn same_flag(q:Seq<Rmw<bool>>,j:int)
    requires cancels(q,j),
    ensures q[j].after.loc()==q[0].after.loc(),
    decreases j,
{
    reveal(linked);
    if j>0 {same_flag(q,j-1);}
}
proof fn after_handoff(q:Seq<Rmw<bool>>,j:int,init:ThreadView,start:ThreadView,
    end:ThreadView,v:bool,t:nat,msg:ThreadView)
    requires cancels(q,j),q[0].before.hist().is_singleton(q[0].op.load_timestamp,(false,init)),
        start.contains(q[0].end),load_acquire(q[j].after,start,end,v,t,msg),
    ensures v,t>q[0].op.load_timestamp,
{
    reveal(linked);
    same_flag(q,j);
    let point=q[j].after;
    point.get_timestamp_loc(q[0].after,q[0].end);
    point.get_timestamp_monotonic(start,q[0].end);
    assert(t>q[0].op.load_timestamp);
    suffix(q,j,init,t,v,msg);
}
}

verus! {
proof fn suffix_after_start(q:Seq<Rmw<bool>>,j:int)
    requires cancels(q,j),
    ensures q[j].op.load_timestamp==q[0].op.load_timestamp+j,
    decreases j,
{
    reveal(linked);
    if j>0 {suffix_after_start(q,j-1);}
}

// A successful load need not read the final exchange. Walk the actual
// history to its observed message. The initial false cannot witness
// success, and every later message carries the winner's publication.
proof fn published_message(q:Seq<Rmw<bool>>,j:int,init:ThreadView,t:nat,msg:ThreadView)
    requires cancels(q,j),q[0].before.hist().is_singleton(q[0].op.load_timestamp,(false,init)),
        q[j].after.hist().get(t)==Some((true,msg)),
    ensures t>q[0].op.load_timestamp, msg.contains(q[0].start),
    decreases j,
{
    reveal(linked);
    let c=q[j];
    let ts=c.op.load_timestamp+1;
    assert(c.after.hist().contains_timestamp(t));
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        assert(c.after.hist().get(ts)==Some((c.next,c.op.store_message_view)));
        if sends(q[0]) {carries(q,0,j);}
        suffix_after_start(q,j);
    } else if j>0 {
        published_message(q,j-1,init,t,msg);
    } else {
        assert(false);
    }
}

// Neither the initial fast read nor the locked recheck needs a
// preceding lock handoff when the returned bit itself is true.
proof fn read_any_cancellation(q:Seq<Rmw<bool>>,j:int,init:ThreadView,start:ThreadView,
    end:ThreadView,acquire:ThreadView,t:nat,msg:ThreadView)
    requires cancels(q,j),q[0].before.hist().is_singleton(q[0].op.load_timestamp,(false,init)),
        if read_order()==Ordering::Acquire {
            load_acquire(q[j].after,start,end,true,t,msg)
        } else {
            load_relaxed(q[j].after,start,end,acquire,true,t,msg)
        },
    ensures t>q[0].op.load_timestamp,end.contains(q[0].start),
{
    published_message(q,j,init,t,msg);
    assert(end.contains(msg));
    ThreadView::contains_trans(end,msg,q[0].start);
}
}
