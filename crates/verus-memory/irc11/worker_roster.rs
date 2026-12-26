// A worker's roster is local to each seat. Use the pre-append gate
// state and slot ownership, without requiring a separate roster entry
// for each byte in the eventual observed word.
include!("worker_debts.rs");
verus! {
spec fn roster_view(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>)->bool {
    &&& jobs.subset_of(used)
    &&& forall|b:u8|b<7 && b!=l.id ==> {
        let s=#[trigger] l.f.frames[l.put].pre[b as int];
        let index=shard as int*7+b;
        (s.gate==QUEUED || s.draining) ==> index<=usize::MAX &&
            used.contains(index as usize) && jobs.contains(index as usize)==!s.draining
    }
}

proof fn entry_ownership(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>,b:u8)
    requires delayed(l),roster_view(l,shard,used,jobs),rows(l.f.q[l.put].previous).contains(b),
    ensures b<7,b!=l.id,shard as int*7+b<=usize::MAX,used.contains((shard as int*7+b) as usize),
        jobs.contains((shard as int*7+b) as usize)==!l.f.frames[l.put].pre[b as int].draining,
{
    reveal(linked);
    let i=l.put;
    let f=l.f;
    let a=rows(f.q[i].previous);
    if i>0 {
        derive(f,i-1);
        range(f,i-1);
        link(f.q[i-1],f.q[i]);
    }
    assert(b<7);
    assert(frame(f,i));
    pre_cut(f,i,b);
    let s=f.frames[i].pre[b as int];
    assert(safe(s,true));
    if b==l.id {
        let g=f.frames[i].gaps[b as int];
        assert(cut(s,f.frames[i].post[b as int],b,f.ops[i]));
        assert(s.owed);
    }
    assert(s.gate==QUEUED || s.draining);
}

proof fn whole_ledger(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>)
    requires delayed(l),roster_view(l,shard,used,jobs),
    ensures ledger(l,shard,used,jobs),
{
    let a=rows(l.f.q[l.put].previous);
    assert forall|b:u8| #[trigger] a.contains(b) implies
        shard as int*7+b<=usize::MAX && used.contains((shard as int*7+b) as usize)
        && jobs.contains((shard as int*7+b) as usize)==!l.f.frames[l.put].pre[b as int].draining by {
        entry_ownership(l,shard,used,jobs,b);
    }
    assert forall|p:int|0<=p<a.len() implies {
        let slot=shard as int*7+#[trigger] a[p];
        &&& slot<=usize::MAX
        &&& used.contains(slot as usize)
    } by {assert(a.contains(a[p]));}
}
}

verus! {
proof fn remaining_jobs(cap:usize,used:Set<usize>,jobs:Set<usize>,free:Seq<usize>,
        regions:Seq<usize>,ids:Seq<usize>,target:usize,after:Set<usize>,counts:Seq<usize>)
    requires partition(used,cap,free,regions),jobs.subset_of(used),jobs.contains(target),
        ids.to_set().disjoint(jobs),partition(after,cap,(free+ids).push(target),counts),
    ensures jobs.remove(target).subset_of(after),jobs.remove(target).len()+1==jobs.len(),
        forall|x:usize| #[trigger] jobs.contains(x) ==> after.contains(x)==(x!=target),
{
    let stack=(free+ids).push(target);
    assert forall|x:usize| #[trigger] jobs.contains(x) implies after.contains(x)==(x!=target) by {
        assert(used.contains(x));
        if x==target {
            assert(stack[stack.len()-1]==x);
        } else if stack.contains(x) {
            let i=stack.index_of(x);
            if i<free.len() {assert(free[i]==x);}
            else {assert(ids[i-free.len()]==x);assert(ids.to_set().contains(x));}
        }
    }
}
}
