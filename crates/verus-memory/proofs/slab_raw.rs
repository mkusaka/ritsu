// A retired lease group must reclaim its arena entry during the last
// physical release, before the group's allocation is returned.
include!("slab.rs");
mod owner {
    include!("strong_bound.rs");
    verus! {
    pub(super) closed spec fn sized<T>()->bool {
        size_of::<Allocation<T>>()>0
    }
    pub(super) fn retain_until_last<T,R,F:FnOnce(T)->R>(v:T,trace:Vec<(bool,usize,usize)>,f:F)->(out:R)
        requires sized::<T>(),f.requires((v,)),
        ensures f.ensures((v,),out),
    {
        history(v,trace,f)
    }
    }
}

verus! {
type Receipt=(Identity,Tracked<Group>);
type Recovered<T>=(Vec<Cell<T>>,Option<usize>,T);

fn finalize<T>(slots:Vec<Cell<T>>,free:Option<usize>,counter:PAtomicUsize,
    bundle:Tracked<Groups>,r:Receipt,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Recovered<T>)
    requires live(&counter,&bundle@),bundle@.key==r.0,held(&bundle@,&r.1@),bundle@.count.value()==1,
        state(slots@,free,chain,active),active.contains(r.0.1),slots@[r.0.1 as int].generation==r.0.2,
    ensures out.2==slots@[r.0.1 as int].value.unwrap(),
        state(out.0@,out.1,recycle(chain,r.0.1,r.0.2),active.remove(r.0.1)),
        expired(out.0@,recycle(chain,r.0.1,r.0.2),r.0.1,r.0.2),
{
    let mut slots=slots;
    let mut free=free;
    let Tracked(mut groups)=bundle;
    let (token,Tracked(credit))=r;
    let n=counter.load(Tracked(&groups.count));
    let right=release_group(&counter,Tracked(&mut groups),n,Tracked(credit),token).unwrap();
    assert(right==Some(token));
    let result=reclaim(&counter,Tracked(groups),&mut slots,&mut free,token.0,right.unwrap(),
        Ghost(chain),Ghost(active)).unwrap();
    (slots,free,result)
}

fn carry<T>(slots:Vec<Cell<T>>,free:Option<usize>,counter:PAtomicUsize,
    bundle:Tracked<Groups>,receipt:Receipt,trace:Vec<(bool,usize,usize)>,
    chain:Ghost<Seq<usize>>,active:Ghost<Set<usize>>)->(out:Recovered<T>)
    requires live(&counter,&bundle@),bundle@.key==receipt.0,held(&bundle@,&receipt.1@),bundle@.count.value()==1,
        state(slots@,free,chain@,active@),active@.contains(receipt.0.1),slots@[receipt.0.1 as int].generation==receipt.0.2,
        owner::sized::<Receipt>(),
    ensures out.2==slots@[receipt.0.1 as int].value.unwrap(),
        state(out.0@,out.1,recycle(chain@,receipt.0.1,receipt.0.2),active@.remove(receipt.0.1)),
        expired(out.0@,recycle(chain@,receipt.0.1,receipt.0.2),receipt.0.1,receipt.0.2),
{
    owner::retain_until_last(receipt,trace,|r:Receipt| -> (out:Recovered<T>)
        requires r==receipt,
        ensures out.2==slots@[r.0.1 as int].value.unwrap(),
            state(out.0@,out.1,recycle(chain@,r.0.1,r.0.2),active@.remove(r.0.1)),
            expired(out.0@,recycle(chain@,r.0.1,r.0.2),r.0.1,r.0.2),
    {
        finalize(slots,free,counter,bundle,r,chain,active)
    })
}

fn last_lease<T>(arena:usize,slots:Vec<Cell<T>>,free:Option<usize>,value:T,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,
    trace:Vec<(bool,usize,usize)>)->(out:Recovered<T>)
    requires state(slots@,free,chain,active),owner::sized::<Receipt>(),
        free.is_none() ==> slots.len()<usize::MAX,
    ensures out.2==value,
        exists|after:Seq<usize>| #[trigger] state(out.0@,out.1,after,active),
{
    let mut slots=slots;
    let mut free=free;
    let (id,generation)=insert(&mut slots,&mut free,value,Ghost(chain),Ghost(active));
    let key=(arena,id,generation);
    let (counter,Tracked(mut groups),Tracked(admission))=new_groups(Ghost(key));
    let first=counter.load(Tracked(&groups.count));
    let lease=claim_group(&counter,Tracked(&mut groups),first).unwrap().unwrap();
    let mut retired=false;
    let once=retire_once(&mut retired);
    assert(once);
    let seen=counter.load(Tracked(&groups.count));
    let result=release_group(&counter,Tracked(&mut groups),seen,Tracked(admission),key).unwrap();
    assert(result.is_none() && !admitted(&groups));
    let ghost live_ids=active.insert(id);
    let ghost after=recycle(tail(chain),id,generation);
    let receipt=(key,lease);
    let out=carry(slots,free,counter,Tracked(groups),receipt,trace,Ghost(tail(chain)),Ghost(live_ids));
    proof {assert(live_ids.remove(id) =~= active);}
    reject_stale(&out.0,arena,arena,id,generation,Ghost(after));
    assert(state(out.0@,out.1,after,active));
    out
}
}
