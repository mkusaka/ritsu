// The history need not name a stale receipt. Infer exactly when the
// retired generation can leave quarantine, even with later byte reuse.
include!("worker_escape.rs");
verus! {
spec fn outstanding_until(l:Late,last:int)->bool {
    let f=l.f;
    let p=l.put;
    let id=l.id;
    let t=f.frames[p].pre[id as int];
    let w=f.wakes[p];
    &&& physical(f,last) && started(f,last,l.init) && 0<=p<=last && id<7
    &&& f.ops[p]==Change::Push(id) && safe(l.seat,false) && l.seat.owed
    &&& between(l.seat,t,Event::Retire(l.close)) && w.gate[w.begin]==l.close
}

spec fn cost(position:nat)->nat {
    position+if cfg!(one_short_control) {0nat} else {1nat}
}
spec fn required(l:Late)->nat {
    cost(rows(l.f.q[l.put].previous).len())
}

proof fn pending_cost(initial:nat,now:nat,services:nat)
    requires phase::rank(Turn::Published(now))+services==initial+4,
    ensures services<cost(initial),cost(initial)==services+cost(now),
{}

proof fn pop_prefix(f:Flow,i:int,k:int,last:int)
    requires 0<=i<=k<=last<f.ops.len(),
    ensures consumed(f,i,k)<=consumed(f,i,last),
    decreases last-k,
{
    if k<last {pop_prefix(f,i,k,last-1);}
}

// The exact threshold covers a singleton just as it covers a full word.
proof fn horizon(l:Late,last:int)
    requires outstanding_until(l,last),
    ensures 1<=required(l)<=7,
        (consumed(l.f,l.put,last)<required(l))==pending_byte(l.f,l.id,l.put,last),
{
    reveal(linked);
    let f=l.f;
    let i=l.put;
    let id=l.id;
    post_rank(f,id,i);
    if pending_byte(f,id,i,last) {
        pending_rank(f,id,i,last);
        pending_cost(rows(f.q[i].previous).len(),rows(f.q[last].next).index_of(id) as nat,
            consumed(f,i,last));
    } else {
        assert(i<last);
        let k=first_receipt(f,id,i,last);
        receipt_rank(f,id,i,k);
        pop_prefix(f,i,k,last);
    }
}

proof fn debt_repaid(l:Late,last:int)->(k:int)
    requires outstanding_until(l,last),consumed(l.f,l.put,last)>=required(l),
    ensures l.put<k<=last,delayed(Late{take:k,..l}),
        source(l.f.q,carries_byte(l.id),l.put,k),
        consumed(l.f,l.put,k)==required(l),
        l.f.q[k].end.contains(obligation(l).end),
        between(l.f.frames[k].post[l.id as int],initial(l.seat.generation+1),Event::Reuse),
        !l.f.frames[k].post[l.id as int].selected,
        forall|h:int|l.put<=h<k ==> #[trigger] consumed(l.f,l.put,h)<required(l),
{
    reveal(linked);
    let f=l.f;
    let id=l.id;
    let i=l.put;
    horizon(l,last);
    assert(i<last);
    let k=first_receipt(f,id,i,last);
    receipt_rank(f,id,i,k);
    let debt=Late{take:k,..l};
    assert(delayed(debt));
    exact_late(debt);
    wake_origin(debt);
    still_draining(debt,k);
    assert(frame(f,k));
    let g=f.frames[k].gaps[id as int];
    assert(cut(f.frames[k].pre[id as int],f.frames[k].post[id as int],id,f.ops[k]));
    assert forall|h:int|i<=h<k implies #[trigger] consumed(f,i,h)<required(l) by {
        pop_prefix(f,i,h,k-1);
    }
    k
}
}
