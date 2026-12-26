// The very same transition predicates as the temporal worker proof.
// A committed packed receipt either selects the byte or removes exactly
// one predecessor. Other appends and closure preserve its position.
include!("worker_reject.rs");
mod phase {
    use vstd::prelude::*;
    include!("../../verus-async/proofs/shared/packet_progress.rs");
}
use phase::Abort as Turn;
verus! {
spec fn projected(w:u64,id:u8)->Turn {
    Turn::Published(rows(w).index_of(id) as nat)
}

proof fn at_position(w:u64,id:u8,n:int)
    requires rows(w).no_duplicates(),0<=n<rows(w).len(),rows(w)[n]==id,
    ensures rows(w).contains(id),rows(w).index_of(id)==n,projected(w,id)==Turn::Published(n as nat),
{
    let a=rows(w);
    assert(a.contains(id));
    let k=a.index_of(id);
    if k!=n {assert(a[k]!=a[n]);}
}

proof fn post_rank(f:Flow,id:u8,i:int)
    requires physical(f,i),f.ops[i]==Change::Push(id),
    ensures phase::posting()(Turn::Owed,projected(f.q[i].next,id)),
        rows(f.q[i].next).index_of(id)==rows(f.q[i].previous).len(),
        rows(f.q[i].previous).len()<7,
{
    derive(f,i);
    headers(f,i);
    let c=f.q[i];
    let a=rows(c.previous);
    let b=rows(c.next);
    assert(transition(c,f.ops[i],f.wakes[i]));
    assert(b[a.len() as int]==id);
    at_position(c.next,id,a.len() as int);
    spec_u64_to_le_bytes_to_open(c.next);
    assert(b.len()<=7);
}

spec fn pop_change(c:Change)->bool {
    c is Pop
}
spec fn receipt_turn(f:Flow,id:u8,j:int)->Turn {
    if f.ops[j]==Change::Pop(id) {Turn::Claimed} else {projected(f.q[j].next,id)}
}

proof fn project_change(f:Flow,id:u8,i:int,j:int)
    requires physical(f,j),i<j,pending_byte(f,id,i,j-1),
    ensures phase::next()(projected(f.q[j].previous,id),receipt_turn(f,id,j)),
        !pop_change(f.ops[j]) ==> receipt_turn(f,id,j)==projected(f.q[j].previous,id),
        pop_change(f.ops[j]) ==> phase::owner_service()(projected(f.q[j].previous,id),receipt_turn(f,id,j)),
        pop_change(f.ops[j]) ==> phase::rank(receipt_turn(f,id,j))+1==phase::rank(projected(f.q[j].previous,id)),
{
    reveal(linked);
    derive(f,j);
    still_present(f,id,i,j-1);
    let c=f.q[j];
    link(f.q[j-1],c);
    let a=rows(c.previous);
    let b=rows(c.next);
    let n=a.index_of(id);
    assert(transition(c,f.ops[j],f.wakes[j]));
    match f.ops[j] {
        Change::Push(_)=>{assert(b[n]==id);at_position(c.next,id,n);},
        Change::Close=>{},
        Change::Pop(k)=>{
            assert(a[0]==k);
            if id==k {
                derive(f,j-1);
                at_position(c.previous,id,0);
            } else {
                assert(n>0 && b[n-1]==id);
                at_position(c.next,id,n-1);
            }
        },
    }
}
}

verus! {
spec fn consumed(f:Flow,i:int,j:int)->nat
    recommends 0<=i<=j<f.ops.len()
    decreases j-i,
{
    if i>=j {0} else {consumed(f,i,j-1)+if pop_change(f.ops[j]) {1nat} else {0nat}}
}

proof fn pending_rank(f:Flow,id:u8,i:int,j:int)
    requires physical(f,j),pending_byte(f,id,i,j),
    ensures rows(f.q[j].next).contains(id),
        phase::legal(projected(f.q[j].next,id)),
        phase::rank(projected(f.q[j].next,id))+consumed(f,i,j)==rows(f.q[i].previous).len()+4,
        consumed(f,i,j)<7,
    decreases j-i,
{
    reveal(linked);
    post_rank(f,id,i);
    still_present(f,id,i,j);
    if j>i {
        pending_rank(f,id,i,j-1);
        link(f.q[j-1],f.q[j]);
        project_change(f,id,i,j);
    }
}

// Pick the first matching pop, even in a trace with later slot reuse.
proof fn first_receipt(f:Flow,id:u8,i:int,j:int)->(k:int)
    requires physical(f,j),0<=i<j,f.ops[i]==Change::Push(id),
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        !pending_byte(f,id,i,j),
    ensures i<k<=j,f.ops[k]==Change::Pop(id),pending_byte(f,id,i,k-1),
    decreases j-i,
{
    reveal(linked);
    if pending_byte(f,id,i,j-1) {
        assert(f.ops[j]==Change::Pop(id));
        j
    } else {
        first_receipt(f,id,i,j-1)
    }
}

proof fn uninterrupted(f:Flow,id:u8,i:int,k:int)
    requires physical(f,k),pending_byte(f,id,i,k-1),
    ensures source(f.q,carries_byte(id),i,k),
{
    reveal(linked);
    derive(f,k);
    assert(transition(f.q[i],f.ops[i],f.wakes[i]));
    still_present(f,id,i,i);
    assert forall|h:int|i<h<k implies carries_byte(id)(#[trigger] f.q[h].previous)
            && carries_byte(id)(f.q[h].next) by {
        still_present(f,id,i,h-1);
        still_present(f,id,i,h);
        link(f.q[h-1],f.q[h]);
    }
}

proof fn matched_origin(f:Flow,id:u8,i:int,k:int)
    requires physical(f,k),pending_byte(f,id,i,k-1),id<7,f.ops[k]==Change::Pop(id),
    ensures source(f.q,carries_byte(id),i,k),
        f.frames[i].post[id as int].generation==f.frames[k].pre[id as int].generation,
        f.q[k].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
{
    uninterrupted(f,id,i,k);
    let h=selection(f,id,k);
    assert(h==i);
}

proof fn receipt_rank(f:Flow,id:u8,i:int,k:int)
    requires physical(f,k),pending_byte(f,id,i,k-1),f.ops[k]==Change::Pop(id),
    ensures consumed(f,i,k)==rows(f.q[i].previous).len()+1,
{
    reveal(linked);
    pending_rank(f,id,i,k-1);
    project_change(f,id,i,k);
    link(f.q[k-1],f.q[k]);
    assert(receipt_turn(f,id,k)==Turn::Claimed);
    assert(consumed(f,i,k)==consumed(f,i,k-1)+1);
}

proof fn seventh_pop(f:Flow,id:u8,i:int,j:int)->(k:int)
    requires physical(f,j),0<=i<j,id<7,f.ops[i]==Change::Push(id),
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        consumed(f,i,j)>=7,
    ensures i<k<=j,f.ops[k]==Change::Pop(id),source(f.q,carries_byte(id),i,k),
        consumed(f,i,k)==rows(f.q[i].previous).len()+1,
        f.frames[i].post[id as int].generation==f.frames[k].pre[id as int].generation,
        f.q[k].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
{
    reveal(linked);
    if pending_byte(f,id,i,j) {pending_rank(f,id,i,j);}
    let k=first_receipt(f,id,i,j);
    receipt_rank(f,id,i,k);
    matched_origin(f,id,i,k);
    k
}
}
