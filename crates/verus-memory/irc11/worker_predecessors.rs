// Repeated writes behind a pending byte can change the tail, even
// restoring an old numeric word. The surviving prefix before that
// byte is always a suffix of the original predecessors.
include!("worker_ordered.rs");

verus! {
spec fn populated(actions:Seq<Activity>,ids:Seq<usize>,used:Set<usize>)->bool {
    &&& actions.len()==ids.len() && ids.no_duplicates()
    &&& forall|k:int|0<=k<ids.len() ==> used.contains(#[trigger] ids[k])
        && actions[k]==Activity::Drain(ids[k])
}


#[verifier::spinoff_prover]
proof fn survivor_prefix(f:Flow,id:u8,i:int,j:int)
    requires physical(f,j),pending_byte(f,id,i,j),
    ensures ({
        let start=rows(f.q[i].next);
        let current=rows(f.q[j].next);
        let n=consumed(f,i,j);
        &&& n<start.len()<=7
        &&& start.len()-n<=current.len()
        &&& start.last()==id
        &&& forall|p:int|n<=p<start.len() ==> #[trigger] current[p-n]==start[p]
    }),
    decreases j-i,
{
    reveal(linked);
    let start=rows(f.q[i].next);
    let current=rows(f.q[j].next);
    if i==j {
        post_rank(f,id,i);
        derive(f,i);
        assert(transition(f.q[i],f.ops[i],f.wakes[i]));
        assert(start[start.len()-1]==id);
    } else {
        survivor_prefix(f,id,i,j-1);
        link(f.q[j-1],f.q[j]);
        derive(f,j);
        let h=consumed(f,i,j-1);
        let n=consumed(f,i,j);
        let before=rows(f.q[j].previous);
        assert(transition(f.q[j],f.ops[j],f.wakes[j]));
        if let Change::Pop(other)=f.ops[j] {
            if h+1==start.len() {
                assert(before[start.len()-1-h]==start[start.len()-1]);
                assert(before[0]==other);
            }
        }
        assert forall|p:int|n<=p<start.len() implies #[trigger] current[p-n]==start[p] by {
            assert(before[p-h]==start[p]);
            match f.ops[j] {
                Change::Pop(_)=>{assert(before[p-h]==current[p-n]);},
                _=>{},
            }
        }
    }
}

proof fn preceding(l:Late,k:int,b:u8)
    requires delayed(l),l.put<k<l.take,l.f.ops[k]==Change::Pop(b),
    ensures ({
        let original=rows(l.f.q[l.put].previous);
        let n=consumed(l.f,l.put,k-1);
        &&& n<original.len()<=6
        &&& original[n as int]==b && b!=l.id && original.no_duplicates()
    }),
{
    reveal(linked);
    let f=l.f;
    let i=l.put;
    survivor_prefix(f,l.id,i,k-1);
    derive(f,k);
    link(f.q[k-1],f.q[k]);
    let a=rows(f.q[i].previous);
    let start=rows(f.q[i].next);
    let n=consumed(f,i,k-1);
    let before=rows(f.q[k].previous);
    assert(transition(f.q[i],f.ops[i],f.wakes[i]));
    assert(transition(f.q[k],f.ops[k],f.wakes[k]));
    assert(before[n-n]==start[n as int]);
    assert(before[0]==b);
    assert(a[n as int]==b);
    if i>0 {
        derive(f,i-1);
        link(f.q[i-1],f.q[i]);
    }
}
}

verus! {
spec fn covered_word(used:Set<usize>,shard:usize,original:Seq<u8>)->bool {
    forall|p:int|0<=p<original.len() ==> {
        let slot=shard as int*7+#[trigger] original[p];
        &&& slot<=usize::MAX
        &&& used.contains(slot as usize)
    }
}
spec fn earlier(slot:usize,shard:usize,original:Seq<u8>,n:nat)->bool {
    exists|p:int|0<=p<n && p<original.len() && slot==shard as int*7+#[trigger] original[p]
}

proof fn released_prefix(l:Late,k:int,shard:usize,used:Set<usize>)->(ids:Seq<usize>)
    requires delayed(l),l.put<=k<l.take,covered_word(used,shard,rows(l.f.q[l.put].previous)),
    ensures populated(moves(l.f,shard,l.put+1,k+1),ids,used),
        ids.len()<=consumed(l.f,l.put,k)<=6,
        forall|x:usize| #[trigger] ids.contains(x) ==>
            earlier(x,shard,rows(l.f.q[l.put].previous),consumed(l.f,l.put,k)),
    decreases k-l.put,
{
    reveal(linked);
    let f=l.f;
    let first=l.put;
    let now=moves(f,shard,first+1,k+1);
    let a=rows(f.q[first].previous);
    let n=consumed(f,first,k);
    survivor_prefix(f,l.id,first,k);
    if k==first {return Seq::empty();}
    let prior=released_prefix(l,k-1,shard,used);
    let prev=moves(f,shard,first+1,k);
    let h=consumed(f,first,k-1);
    let next=match stale_stamp(f,k) {
        Some((b,g))=>{
            stamped(f,k);
            preceding(l,k,b);
            let slot=(shard as int*7+b) as usize;
            assert(a[h as int]==b);
            assert(used.contains(slot));
            assert(n==h+1);
            if prior.contains(slot) {
                assert(earlier(slot,shard,a,h));
                let p=choose|p:int|0<=p<h && p<a.len() && slot==shard as int*7+#[trigger] a[p];
                assert(a[p]!=a[h as int]);
            }
            assert(earlier(slot,shard,a,n));
            let more=prior.push(slot);
            assert forall|p:int,q:int|0<=p<q<more.len() implies more[p]!=more[q] by {
                if q==prior.len() {assert(prior.contains(more[p]));}
            }
            assert forall|p:int|0<=p<more.len() implies used.contains(#[trigger] more[p])
                && now[p]==Activity::Drain(more[p]) by {
                if p<prior.len() {assert(now[p]==prev[p]);}
            }
            more
        },
        None=>prior,
    };
    assert forall|x:usize| #[trigger] next.contains(x) implies earlier(x,shard,a,n) by {
        if prior.contains(x) {
            let p=choose|p:int|0<=p<h && p<a.len() && x==shard as int*7+#[trigger] a[p];
            assert(x==shard as int*7+a[p]);
        }
    }
    next
}
}
