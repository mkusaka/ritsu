// A different thread can close first. The owner's redundant close
// observes the sealed word at its load or on a failed candidate CAS.
include!("worker_snapshot.rs");
verus! {
spec fn initially_open(q:Seq<Rmw<u64>>,j:int,init:ThreadView)->bool {
    &&& chain(q,0,j)
    &&& q[0].before.hist().is_singleton(q[0].op.load_timestamp,(0u64,init))
    &&& forall|k:int|0<=k<j ==> #[trigger] spec_u64_to_le_bytes(q[k].next)[7]<8
}
spec fn first_close(q:Seq<Rmw<u64>>,j:int,init:ThreadView)->bool {
    &&& initially_open(q,j,init) && q[j].order==commit()
    &&& spec_u64_to_le_bytes(q[j].next)[7]>=8
}

proof fn previous_open(q:Seq<Rmw<u64>>,j:int,init:ThreadView,t:nat,w:u64,msg:ThreadView)
    requires initially_open(q,j,init),q[j].before.hist().get(t)==Some((w,msg)),
    ensures spec_u64_to_le_bytes(w)[7]<8,t<=q[j].op.load_timestamp,
    decreases j,
{
    reveal(linked);
    if j==0 {
        assert(q[0].before.hist().contains_timestamp(t));
        assert(w==0);
        bytes::zero_header();
    } else {
        let c=q[j-1];
        link(c,q[j]);
        let ts=c.op.load_timestamp+1;
        history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
        if t==ts {
            assert(w==c.next);
            assert(spec_u64_to_le_bytes(q[j-1].next)[7]<8);
        } else {previous_open(q,j-1,init,t,w,msg);}
    }
}

proof fn unique_close(q:Seq<Rmw<u64>>,j:int,init:ThreadView,t:nat,w:u64,msg:ThreadView)
    requires first_close(q,j,init),q[j].after.hist().get(t)==Some((w,msg)),
        spec_u64_to_le_bytes(w)[7]>=8,
    ensures w==q[j].next,t==q[j].op.load_timestamp+1,msg==q[j].op.store_message_view,
        q[j].before.hist().is_max_timestamp(q[j].op.load_timestamp),
{
    reveal(linked);
    let c=q[j];
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t!=ts {previous_open(q,j,init,t,w,msg);}
    assert forall|k:nat| #[trigger] c.before.hist().contains_timestamp(k)
        implies k<=c.op.load_timestamp by {
        let (a,m)=c.before.hist().get(k).unwrap();
        previous_open(q,j,init,k,a,m);
    }
}

proof fn remote_seal(q:Seq<Rmw<u64>>,j:int,init:ThreadView,r:ClosedInbox,word:u64)
    requires first_close(q,j,init),r.points==q[j].after,
        load_acquire(r.points,r.before,r.after,word,r.timestamp,r.msg),
        spec_u64_to_le_bytes(word)[7]>=8,
    ensures word==q[j].next,r.after.contains(q[j].end),
        q[j].before.hist().is_max_timestamp(q[j].op.load_timestamp),
{
    reveal(linked);
    unique_close(q,j,init,r.timestamp,word,r.msg);
    ThreadView::contains_trans(r.after,r.msg,q[j].end);
}
proof fn retry_seal(q:Seq<Rmw<u64>>,j:int,init:ThreadView,a:retry::Attempt<u64>)
    requires first_close(q,j,init),a.points==q[j].after,retry::missed(a),
        a.order==refresh_order(),spec_u64_to_le_bytes(a.actual)[7]>=8,
    ensures a.actual==q[j].next,a.end.contains(q[j].end),
        q[j].before.hist().is_max_timestamp(q[j].op.load_timestamp),
{
    reveal(linked);
    unique_close(q,j,init,a.op.load_timestamp,a.actual,a.op.load_message_view);
    if a.order==Ordering::Acquire {ThreadView::contains_trans(a.end,a.op.load_message_view,q[j].end);}
}
}

verus! {
enum CloseObservation {
    Read(ClosedInbox,u64),
    Lost(retry::Attempt<u64>),
}
spec fn redundant(o:CloseObservation,c:Rmw<u64>,owner:ThreadView)->bool {
    match o {
        CloseObservation::Read(r,w)=>r.points==c.after && spec_u64_to_le_bytes(w)[7]>=8 &&
            load_acquire(r.points,r.before,r.after,w,r.timestamp,r.msg) && owner.contains(r.after),
        CloseObservation::Lost(a)=>a.points==c.after && retry::missed(a) &&
            a.order==refresh_order() && spec_u64_to_le_bytes(a.actual)[7]>=8 && owner.contains(a.end),
    }
}

proof fn owner_observed_close(q:Seq<Rmw<u64>>,j:int,init:ThreadView,o:CloseObservation,
        next:ClosedInbox,w:u64)
    requires first_close(q,j,init),redundant(o,q[j],next.before),q[j].after==next.points,
        load_acquire(next.points,next.before,next.after,w,next.timestamp,next.msg),
    ensures observed_last(q[j],next,w),w==q[j].next,
{
    reveal(linked);
    match o {
        CloseObservation::Read(r,v)=>{
            remote_seal(q,j,init,r,v);
            ThreadView::contains_trans(next.before,r.after,q[j].end);
        },
        CloseObservation::Lost(a)=>{
            retry_seal(q,j,init,a);
            ThreadView::contains_trans(next.before,a.end,q[j].end);
        },
    }
    latest_close(q[j],next,w);
}
}

verus! {
fn refresh_seal(mut old:u64,actual:u64)->(out:u64)
    requires old!=actual,
    ensures out==actual,out!=old,
{
    let failed=Err::<bool,u64>(if cfg!(missed_seal_control) {old} else {actual});
    let answer=refresh_word!(old,failed);
    assert(answer.is_none());
    old
}

fn recheck_seal(old:u64,actual:u64,b:[u8;8],Ghost(p):Ghost<pick::Board>,
        Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,Ghost(init):Ghost<ThreadView>,
        Ghost(a):Ghost<retry::Attempt<u64>>)->(out:bool)
    requires first_close(q,j,init),a.points==q[j].after,retry::missed(a),
        a.order==refresh_order(),spec_u64_to_le_bytes(a.actual)[7]>=8,
        actual==a.actual,old==a.expected,pick::live(b,p),actual==vstd::bytes::spec_u64_from_le_bytes(b@),
    ensures !out,a.end.contains(q[j].end),actual==q[j].next,
{
    let current=refresh_seal(old,actual);
    proof {
        retry_seal(q,j,init,a);
        pick::seen_sealed(b,p);
    }
    let (next,_)=pick::owner_edit(b,true,Ghost(p));
    let cas=Err::<u64,u64>(0);
    index_attempt!(current,next,b[7]<8,cas).unwrap()
}
}
