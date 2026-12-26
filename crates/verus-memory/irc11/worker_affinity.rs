// An intervening push, seal, owner drain or competing peer claim cannot
// strip the local-only marker of a pending admission.
verus! {
pub closed spec fn edit(before:u64,after:u64)->bool {
    let a=rows(before);
    let b=rows(after);
    ||| a==b
    ||| exists|n:int|0<=n<a.len() && b==#[trigger] a.remove(n)
    ||| exists|v:u8|b==#[trigger] a.push(v) && (v>=128 || !ticket(v)(before))
}

proof fn preserve_tag(before:u64,after:u64,id:u8)
    requires edit(before,after),id<7,ticket(id)(before),!rows(before).contains(id),
    ensures !rows(after).contains(id),
{
    let a=rows(before);
    let b=rows(after);
    if b.contains(id) {
        let k=b.index_of(id);
        if exists|n:int|0<=n<a.len() && b==#[trigger] a.remove(n) {
            let n=choose|n:int|0<=n<a.len() && b==#[trigger] a.remove(n);
            a.remove_ensures(n);
            assert(a[if k<n {k} else {k+1}]==id);
        } else {
            let v=choose|v:u8|b==#[trigger] a.push(v) && (v>=128 || !ticket(v)(before));
            if k<a.len() {assert(a[k]==id);} else {assert(v==id);}
        }
    }
}

spec fn edits(x:Theft)->bool {
    forall|k:int|x.put<k<x.steal ==> #[trigger] edit(x.ready[k].previous,x.ready[k].next)
}
#[verifier::spinoff_prover]
proof fn pin_chain(x:Theft,id:u8,j:int)
    requires inbox_context(x),edits(x),source(x.ready,ticket(id),x.put,x.steal),
        id<7,x.put<j<=x.steal,!rows(x.ready[x.put].next).contains(id),
    ensures !rows(x.ready[j].previous).contains(id),
    decreases j-x.put,
{
    reveal(linked);
    let q=x.ready;
    assert(adjacent(q[j-1],q[j]));
    link(q[j-1],q[j]);
    if j>x.put+1 {
        pin_chain(x,id,j-1);
        assert(x.put<j-1<x.steal);
        assert(ticket(id)(q[j-1].previous));
        assert(edit(q[j-1].previous,q[j-1].next));
        preserve_tag(q[j-1].previous,q[j-1].next,id);
    }
}
}
