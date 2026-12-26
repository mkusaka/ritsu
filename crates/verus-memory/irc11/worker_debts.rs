// A drain-only cut records actual retirement status at publication.
// Recover enough outstanding release rights instead of assuming their
// count from the eventual CAS history.
include!("worker_predecessors.rs");
verus! {
spec fn no_retirement(g:Gap)->bool {
    forall|n:int|0<=n<g.events.len() ==> !(#[trigger] g.events[n] is Retire)
}
spec fn stable_jobs(l:Late)->bool {
    forall|k:int,b:int|l.put<k<l.take && 0<=b<7 ==> no_retirement(#[trigger] l.f.frames[k].gaps[b])
}
spec fn ledger(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>)->bool {
    let original=rows(l.f.q[l.put].previous);
    &&& jobs.subset_of(used) && covered_word(used,shard,original)
    &&& forall|b:u8|b<7 && original.contains(b) &&
        #[trigger] l.f.frames[l.put].pre[b as int].draining
        ==> !jobs.contains((shard as int*7+b) as usize)
}

proof fn no_new_debt(g:Gap,s:Seat,t:Seat,n:int)
    requires connects(g,s,t),cfg!(fresh_debt_control) || no_retirement(g),
        0<=n<=g.events.len(),g.states[n].draining,
    ensures s.draining,
    decreases n,
{
    if n>0 {
        let e=g.events[n-1];
        assert(between(g.states[n-1],g.states[n],e));
        assert(!(e is Retire));
        match e {
            Event::Notify(_)=>{},
            Event::Begin(_)=>{},
            _=>{assert(false);}
        }
        no_new_debt(g,s,t,n-1);
    }
}

proof fn prior_debt(l:Late,b:u8,k:int)
    requires delayed(l),stable_jobs(l),l.put<=k<l.take,b<7,l.f.frames[k].pre[b as int].draining,
    ensures l.f.frames[l.put].pre[b as int].draining,
    decreases k-l.put,
{
    if k==l.put {return;}
    let f=l.f;
    let x=f.frames[k];
    let g=x.gaps[b as int];
    assert(frame(f,k));
    let s=prior(f,k,b);
    let t=x.pre[b as int];
    assert(connects(g,s,t));
    assert(g.states[g.events.len() as int]==t);
    no_new_debt(g,s,t,g.events.len() as int);
    assert(frame(f,k-1));
    let gap=f.frames[k-1].gaps[b as int];
    assert(cut(f.frames[k-1].pre[b as int],s,b,f.ops[k-1]));
    prior_debt(l,b,k-1);
}

proof fn classified(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>,k:int,x:usize)
    requires delayed(l),stable_jobs(l),ledger(l,shard,used,jobs),l.put<=k<l.take,
        moves(l.f,shard,l.put+1,k+1).contains(Activity::Drain(x)),
    ensures !jobs.contains(x),
    decreases k-l.put,
{
    reveal(linked);
    let f=l.f;
    let a=moves(f,shard,l.put+1,k+1);
    let i=a.index_of(Activity::Drain(x));
    if k==l.put {assert(a.len()==0);return;}
    let prev=moves(f,shard,l.put+1,k);
    if i<prev.len() {
        assert(prev[i]==Activity::Drain(x));
        classified(l,shard,used,jobs,k-1,x);
    } else {
        let (b,_)=stale_stamp(f,k).unwrap();
        stamped(f,k);
        preceding(l,k,b);
        prior_debt(l,b,k);
        assert(rows(f.q[l.put].previous).contains(b));
        assert(x==(shard as int*7+b) as usize);
    }
}

proof fn debt_count(l:Late,shard:usize,used:Set<usize>,jobs:Set<usize>,ids:Seq<usize>)
    requires delayed(l),stable_jobs(l),ledger(l,shard,used,jobs),
        populated(moves(l.f,shard,l.put+1,l.take),ids,used),
    ensures jobs.len()+ids.len()<=used.len(),ids.to_set().disjoint(jobs),
{
    let a=moves(l.f,shard,l.put+1,l.take);
    ids.unique_seq_to_set();
    let pending=ids.to_set();
    assert forall|x:usize| #[trigger] pending.contains(x) implies used.contains(x) && !jobs.contains(x) by {
        let k=ids.index_of(x);
        assert(ids[k]==x);
        assert(a[k]==Activity::Drain(x));
        classified(l,shard,used,jobs,l.take-1,x);
    }
    assert(pending.disjoint(jobs));
    vstd::set_lib::lemma_set_disjoint_lens(pending,jobs);
    vstd::set_lib::lemma_len_subset(pending+jobs,used);
}
}
