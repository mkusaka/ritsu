// The current worker is the sole receiver and closer. Until its
// next successful pop, only appends can race the target probe.
include!("worker_installed.rs");
verus! {
spec fn appending(f:Flow,id:u8,i:int,j:int)->bool {
    &&& physical(f,j) && pending_byte(f,id,i,j)
    &&& forall|k:int|i<k<=j ==> #[trigger] f.ops[k] is Push
}

#[verifier::spinoff_prover]
proof fn remaining_space(f:Flow,id:u8,i:int,j:int)
    requires appending(f,id,i,j),
    ensures f.q[j].op.load_timestamp==f.q[i].op.load_timestamp+(j-i),
        rows(f.q[j].next).len()==rows(f.q[i].next).len()+(j-i)<=7,
        j-i<=6,
    decreases j-i,
{
    reveal(linked);
    derive(f,j);
    headers(f,j);
    let c=f.q[j];
    assert(transition(c,f.ops[j],f.wakes[j]));
    spec_u64_to_le_bytes_to_open(c.next);
    assert(rows(c.next).len()<=7);
    still_present(f,id,i,i);
    assert(rows(f.q[i].next).len()>0);
    if i<j {
        remaining_space(f,id,i,j-1);
        link(f.q[j-1],c);
        assert(adjacent(f.q[j-1],c));
        assert(f.ops[j] is Push);
        assert(rows(c.next).len()==rows(c.previous).len()+1);
        assert(rows(c.previous)==rows(f.q[j-1].next));
    }
}

struct ScanLoad {
    start:ThreadView,
    end:ThreadView,
    index:int,
    word:u64,
    ts:nat,
    msg:ThreadView,
}
spec fn loaded(f:Flow,i:int,r:ScanLoad)->bool {
    &&& i<=r.index && r.start.contains(f.q[i].end)
    &&& load_acquire(f.q[r.index].after,r.start,r.end,r.word,r.ts,r.msg)
}

spec fn scan_failure(f:Flow,m:Misses,k:int)->bool {
    let a=m.attempts[k];
    &&& retry::missed(a) && a.order==refresh_order()
    &&& a.points==f.q[m.index[k]].after
    &&& k>0 ==> m.index[k-1]<=m.index[k] && a.start.contains(m.attempts[k-1].end)
        && a.expected==m.attempts[k-1].actual
}
spec fn scan_losses(f:Flow,id:u8,i:int,r:ScanLoad,m:Misses,n:int)->bool {
    &&& 0<=n<m.attempts.len()==m.index.len()
    &&& appending(f,id,i,m.index[n]) && loaded(f,i,r)
    &&& r.index<=m.index[0] && m.attempts[0].expected==r.word && m.attempts[0].start.contains(r.end)
    &&& forall|k:int|0<=k<=n ==> #[trigger] scan_failure(f,m,k) && r.index<=m.index[k]
}
proof fn first_loss(f:Flow,id:u8,i:int,r:ScanLoad,m:Misses)
    requires scan_losses(f,id,i,r,m,0),
    ensures m.attempts[0].op.load_timestamp>r.ts>=f.q[i].op.load_timestamp+1,
        m.attempts[0].start.contains(f.q[i].end),
{
    reveal(linked);
    let a=m.attempts[0];
    assert(scan_failure(f,m,0));
    let j=m.index[0];
    synchronized(f,i,r.index,r.start,r.end,r.word,r.ts,r.msg);
    ThreadView::contains_trans(r.end,r.start,f.q[i].end);
    ThreadView::contains_trans(a.start,r.end,f.q[i].end);
    tip(f,r.index);
    tip(f,j);
    retained_timestamp(f,r.index,j,r.ts,r.word,r.msg);
    a.points.get_timestamp_loc(f.q[r.index].after,r.end);
    a.points.get_timestamp_monotonic(a.start,r.end);
    assert(a.op.load_timestamp>=r.ts);
}
}

verus! {
// Restrict the prefix before introducing timestamp and header facts.
#[verifier::spinoff_prover]
proof fn scan_prefix(f:Flow,id:u8,i:int,r:ScanLoad,m:Misses,n:int)
    requires scan_losses(f,id,i,r,m,n),n>0,
    ensures scan_losses(f,id,i,r,m,n-1),
{
    reveal(linked);
    let p=m.index[n-1];
    let j=m.index[n];
    assert(scan_failure(f,m,n));
    assert(scan_failure(f,m,n-1));
    assert(i<=r.index<=p<=j);
    assert(physical(f,p));
    assert(pending_byte(f,id,i,p));
    assert forall|k:int|i<k<=p implies #[trigger] f.ops[k] is Push by {
        assert(k<=j);
    }
    assert(appending(f,id,i,p));
}

#[verifier::spinoff_prover]
proof fn receive_bound(f:Flow,id:u8,i:int,r:ScanLoad,m:Misses,n:int)
    requires scan_losses(f,id,i,r,m,n),
    ensures ({
        let a=m.attempts[n];
        &&& linked_misses(m.attempts,n)
        &&& a.op.load_timestamp>=r.ts+n+1
        &&& r.ts>=f.q[i].op.load_timestamp+1
        &&& n+1<=m.index[n]-i<=6
        &&& rows(a.actual).contains(id)
        &&& a.end.contains(f.q[i].end)
        &&& spec_u64_to_le_bytes(a.actual)[7]<16
        &&& spec_u64_to_le_bytes(a.actual)[7]!=0 && spec_u64_to_le_bytes(a.actual)[7]!=8
    }),
    decreases n,
{
    reveal(linked);
    let a=m.attempts[n];
    let j=m.index[n];
    assert(scan_failure(f,m,n));
    tip(f,j);
    if n>0 {
        assert(scan_failure(f,m,n-1));
        let p=m.index[n-1];
        let b=m.attempts[n-1];
        scan_prefix(f,id,i,r,m,n);
        tip(f,p);
        receive_bound(f,id,i,r,m,n-1);
        ThreadView::contains_trans(a.start,b.end,f.q[i].end);
        retained_timestamp(f,p,j,b.op.load_timestamp,b.actual,b.op.load_message_view);
        retry::fresh(b,a);
    } else {
        first_loss(f,id,i,r,m);
    }
    append_miss(m.attempts,n);
    receive_miss(f,id,i,j,a);
    remaining_space(f,id,i,j);
    assert(a.points.hist().contains_timestamp(a.op.load_timestamp));
    snapshot_header(f,i,j,a.op.load_timestamp,a.actual,a.op.load_message_view);
}
}
