// A full-looking *old* snapshot would also trigger Signal::notify's
// unreachable branch. Exclude those observations, including CAS misses.
include!("worker_cut.rs");
use vstd::bytes::{spec_u64_to_le_bytes,spec_u64_to_le_bytes_to_open};
verus! {
spec fn bounded(w:u64)->bool {
    forall|id:u8| #[trigger] rows(w).contains(id) ==> id<7
}

#[verifier::spinoff_prover]
proof fn range(f:Flow,j:int)
    requires flow(f,j),
    ensures bounded(f.q[j].next),
    decreases j,
{
    reveal(linked);
    if j>0 {
        range(f,j-1);
        link(f.q[j-1],f.q[j]);
        assert(bounded(f.q[j].previous));
    }
    let c=f.q[j];
    let a=rows(c.previous);
    let b=rows(c.next);
    assert(frame(f,j));
    assert forall|id:u8| #[trigger] b.contains(id) implies id<7 by {
        let n=b.index_of(id);
        assert(0<=n<b.len() && b[n]==id);
        match f.ops[j] {
            Change::Push(tag)=>{
                if n<a.len() {assert(a[n]==id);assert(a.contains(id));}
                else {assert(tag==id);}
            },
            Change::Pop(_)=>{assert(a[n+1]==id);assert(a.contains(id));},
            Change::Close=>{},
        }
    }
}

proof fn space(w:u64,id:u8)
    requires id<7,bounded(w),rows(w).no_duplicates(),!rows(w).contains(id),
    ensures spec_u64_to_le_bytes(w)[7]!=7,
{
    let present=rows(w).to_set();
    let all=set![0u8,1u8,2u8,3u8,4u8,5u8,6u8];
    assert(all.len()==7);
    assert forall|x:u8|present.insert(id).contains(x) implies #[trigger] all.contains(x) by {
        assert(x<7);
    }
    vstd::set_lib::lemma_len_subset(present.insert(id),all);
    rows(w).unique_seq_to_set();
    assert(present.insert(id).len()==present.len()+1);
    assert(rows(w).len()<7);
    spec_u64_to_le_bytes_to_open(w);
    if spec_u64_to_le_bytes(w)[7]==7 {assert(rows(w).len()==7);}
}

// No other append of this physical slot can precede the pending
// publication. Unrelated sends, receives and closure remain possible.
spec fn window(f:Flow,id:u8,base:int,j:int)->bool {
    &&& id<7 && flow(f,j) && 0<=base<=j
    &&& f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp)
    &&& f.ops[base]==Change::Pop(id)
    &&& forall|k:int|base<k<=j ==> #[trigger] f.ops[k]!=Change::Push(id)
}

proof fn not_inserted(c:Rmw<u64>,op:Change,w:Kick,id:u8)
    requires transition(c,op,w),op!=Change::Push(id),!rows(c.previous).contains(id),
    ensures !rows(c.next).contains(id),
{
    let a=rows(c.previous);
    let b=rows(c.next);
    if b.contains(id) {
        let i=b.index_of(id);
        match op {
            Change::Push(tag)=>{
                if i<a.len() {assert(a[i]==id);assert(a.contains(id));}
                else {assert(tag==id);}
            },
            Change::Pop(_)=>{assert(a[i+1]==id);assert(a.contains(id));},
            _=>{},
        }
    }
}

proof fn absent(f:Flow,id:u8,base:int,j:int)
    requires window(f,id,base,j),
    ensures !rows(f.q[j].next).contains(id),
    decreases j-base,
{
    reveal(linked);
    derive(f,j);
    let c=f.q[j];
    if j==base {
        prefix(f.q,f.ops,f.wakes,id,j);
        destructive(c,id);
    } else {
        absent(f,id,base,j-1);
        link(f.q[j-1],c);
        not_inserted(c,f.ops[j],f.wakes[j],id);
    }
}

proof fn tip(f:Flow,j:int)
    requires flow(f,j),f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
    ensures f.q[j].before.hist().is_max_timestamp(f.q[j].op.load_timestamp),
        f.q[j].after.hist().is_max_timestamp(f.q[j].op.load_timestamp+1),
        f.q[j].after.loc()==f.q[0].before.loc(),
    decreases j,
{
    reveal(linked);
    if j>0 {tip(f,j-1);}
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    history_insert_contains_inserted_timestamp(c.before.hist(),ts,c.next,c.op.store_message_view);
    assert forall|t:nat| #[trigger] c.after.hist().contains_timestamp(t) implies t<=ts by {
        history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    }
}

proof fn suffix(f:Flow,id:u8,base:int,j:int,t:nat,w:u64,msg:ThreadView)
    requires window(f,id,base,j),f.q[base].op.load_timestamp+1<=t,
        f.q[j].after.hist().get(t)==Some((w,msg)),
    ensures spec_u64_to_le_bytes(w)[7]!=7,
    decreases j-base,
{
    reveal(linked);
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        assert(w==c.next);
        absent(f,id,base,j);
        range(f,j);
        derive(f,j);
        space(w,id);
    } else if base<j {
        suffix(f,id,base,j-1,t,w,msg);
    } else {
        // A successful RMW reads the newest entry in the modeled prefix.
        tip(f,j);
        assert(c.before.hist().is_max_timestamp(c.op.load_timestamp));
        assert(c.before.hist().contains_timestamp(t));
    }
}
}

verus! {
// An owner begins only after popping this ticket. Its gate reset releases
// the new FIFO view to the next notifier, across the opposite direction
// of the edge used to transfer a notification into a poll.
spec fn next_wake_order()->Ordering {
    if cfg!(stale_full_control) {Ordering::Release} else {wake_order()}
}
proof fn carry_reset(g:Seq<Rmw<u8>>,reset:int,claim:int)
    requires chain(g,reset,claim),reset<claim,
        g[reset].order==begin_order(),g[claim].order==next_wake_order(),
    ensures g[claim].end.contains(g[reset].start),
{
    if receives(g[claim]) {visible(g,reset,claim);}
}

proof fn observe_suffix(f:Flow,id:u8,base:int,j:int,
        start:ThreadView,end:ThreadView,w:u64,ts:nat,msg:ThreadView)
    requires window(f,id,base,j),start.contains(f.q[base].end),
        load_acquire(f.q[j].after,start,end,w,ts,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,
{
    reveal(linked);
    tip(f,base);
    tip(f,j);
    let q=f.q[base];
    assert(frame(f,base));
    let point=f.q[j].after;
    point.get_timestamp_loc(q.after,q.end);
    point.get_timestamp_monotonic(start,q.end);
    assert(ts>=q.op.load_timestamp+1);
    suffix(f,id,base,j,ts,w,msg);
}

proof fn wake_snapshot(f:Flow,id:u8,base:int,j:int,g:Seq<Rmw<u8>>,reset:int,claim:int,
        start:ThreadView,end:ThreadView,w:u64,ts:nat,msg:ThreadView)
    requires window(f,id,base,j),chain(g,reset,claim),reset<claim,
        g[reset].order==begin_order(),g[reset].next==IDLE,g[reset].start.contains(f.q[base].end),
        g[claim].order==next_wake_order(),publishes(g[claim].previous),
        start.contains(g[claim].end),snapshot()==Ordering::Acquire,
        load_acquire(f.q[j].after,start,end,w,ts,msg),
    ensures spec_u64_to_le_bytes(w)[7]!=7,end.contains(f.q[base].end),
{
    carry_reset(g,reset,claim);
    ThreadView::contains_trans(start,g[claim].end,g[reset].start);
    ThreadView::contains_trans(start,g[reset].start,f.q[base].end);
    observe_suffix(f,id,base,j,start,end,w,ts,msg);
    ThreadView::contains_trans(end,start,f.q[base].end);
}

// A failed CAS substitutes its actual observed word for the next
// iteration. Its view retains the lower bound for any later miss.
proof fn wake_miss(f:Flow,id:u8,base:int,j:int,a:retry::Attempt<u64>)
    requires window(f,id,base,j),retry::missed(a),a.points==f.q[j].after,
        a.order==refresh_order(),a.start.contains(f.q[base].end),
    ensures spec_u64_to_le_bytes(a.actual)[7]!=7,a.end.contains(f.q[base].end),
{
    observe_suffix(f,id,base,j,a.start,a.end,a.actual,a.op.load_timestamp,a.op.load_message_view);
    ThreadView::contains_trans(a.end,a.start,f.q[base].end);
}

enum SendError { Full(u8),Closed(u8) }
}
include!("../src/word_reply.rs");
macro_rules! reply {
    (fn send_status($b:ident:[u8;8], $id:ident:u8)->Result<(), SendError> $body:block
     $receive:item $close:item) => {
        verus! {
            fn send_status($b:[u8;8],$id:u8)->(out:Result<(),SendError>)
                requires $b[7]!=7,
                ensures out.is_ok() || out==Err::<(),SendError>(SendError::Closed($id)),
                    out.is_ok()==($b[7]<7),
            $body
        }
    };
}
word_reply!(reply);

verus! {
fn reply_from_observation(w:u64,id:u8)->(out:Result<(),SendError>)
    requires spec_u64_to_le_bytes(w)[7]!=7,
    ensures out.is_ok() || out==Err::<(),SendError>(SendError::Closed(id)),
        out.is_ok()==(spec_u64_to_le_bytes(w)[7]<7),
{
    let b=vstd::bytes::u64_to_le_bytes(w);
    send_status([b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7]],id)
}
}
