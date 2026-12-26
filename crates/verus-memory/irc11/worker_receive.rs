// The owner must not return Empty or Closed from an obsolete word
// after synchronizing with an unpark for a still-pending byte.
include!("worker_commit.rs");
verus! {
spec fn pending_byte(f:Flow,id:u8,i:int,j:int)->bool {
    &&& flow(f,j) && 0<=i<=j && f.ops[i]==Change::Push(id)
    &&& f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp)
    &&& forall|k:int|i<k<=j ==> #[trigger] f.ops[k]!=Change::Pop(id)
}

proof fn still_present(f:Flow,id:u8,i:int,j:int)
    requires pending_byte(f,id,i,j),
    ensures rows(f.q[j].next).contains(id),
    decreases j-i,
{
    reveal(linked);
    derive(f,j);
    let c=f.q[j];
    let a=rows(c.previous);
    let b=rows(c.next);
    if j==i {
        assert(b[a.len() as int]==id);
    } else {
        still_present(f,id,i,j-1);
        link(f.q[j-1],c);
        let n=a.index_of(id);
        match f.ops[j] {
            Change::Push(_)=>{assert(b[n]==id);},
            Change::Pop(other)=>{assert(a[0]==other);assert(n>0);assert(b[n-1]==id);},
            _=>{},
        }
    }
}

proof fn pending_snapshot(f:Flow,id:u8,i:int,j:int,t:nat,w:u64,msg:ThreadView)
    requires pending_byte(f,id,i,j),f.q[i].op.load_timestamp+1<=t,
        f.q[j].after.hist().get(t)==Some((w,msg)),
    ensures rows(w).contains(id),
    decreases j-i,
{
    reveal(linked);
    let c=f.q[j];
    assert(frame(f,j));
    let ts=c.op.load_timestamp+1;
    history_insert_contains_timestamp_cases(c.before.hist(),ts,c.next,c.op.store_message_view,t);
    if t==ts {
        assert(w==c.next);
        still_present(f,id,i,j);
    } else if i<j {
        pending_snapshot(f,id,i,j-1,t,w,msg);
    } else {
        tip(f,j);
        assert(c.before.hist().contains_timestamp(t));
    }
}

// OS notification is a premise. A spurious park return has no matching
// view and cannot establish this lower bound.
proof fn observed_timestamp(point:AtomicPointsTo<u64>,start:ThreadView,posted:ThreadView,ts:nat)
    requires cfg!(empty_after_wake_control) || start.contains(posted),
        point.get_timestamp(posted).is_some(),point.get_timestamp(posted).unwrap()>=ts,
    ensures point.get_timestamp(start).is_some(),point.get_timestamp(start).unwrap()>=ts,
{
    if start.contains(posted) {point.get_timestamp_monotonic(start,posted);}
}

proof fn synchronized(f:Flow,i:int,j:int,start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires flow(f,j),0<=i<=j,
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        start.contains(f.q[i].end),
        load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures t>=f.q[i].op.load_timestamp+1,
{
    reveal(linked);
    tip(f,i);
    tip(f,j);
    let c=f.q[i];
    assert(frame(f,i));
    let point=f.q[j].after;
    point.get_timestamp_loc(c.after,c.end);
    observed_timestamp(point,start,c.end,c.op.load_timestamp+1);
}

proof fn nonempty(f:Flow,id:u8,i:int,j:int,start:ThreadView,end:ThreadView,w:u64,t:nat,msg:ThreadView)
    requires pending_byte(f,id,i,j),start.contains(f.q[i].end),
        load_acquire(f.q[j].after,start,end,w,t,msg),
    ensures rows(w).contains(id),spec_u64_to_le_bytes(w)[7]!=0,
        spec_u64_to_le_bytes(w)[7]!=8,end.contains(f.q[i].end),
{
    synchronized(f,i,j,start,end,w,t,msg);
    pending_snapshot(f,id,i,j,t,w,msg);
    spec_u64_to_le_bytes_to_open(w);
    let n=spec_u64_to_le_bytes(w)[7];
    if n==0 || n==8 {assert(rows(w).len()==0);}
    ThreadView::contains_trans(end,start,f.q[i].end);
}

proof fn receive_miss(f:Flow,id:u8,i:int,j:int,a:retry::Attempt<u64>)
    requires pending_byte(f,id,i,j),retry::missed(a),a.points==f.q[j].after,
        a.order==refresh_order(),a.start.contains(f.q[i].end),
    ensures rows(a.actual).contains(id),spec_u64_to_le_bytes(a.actual)[7]!=0,
        spec_u64_to_le_bytes(a.actual)[7]!=8,a.end.contains(f.q[i].end),
{
    nonempty(f,id,i,j,a.start,a.end,a.actual,a.op.load_timestamp,a.op.load_message_view);
}
}
