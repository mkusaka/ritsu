// Couple logical group retirement and physical node credits. The
// receipt's raw allocation outlives both releases of the raw node.
include!("slab_raw.rs");
mod node {
include!("strong_borrow.rs");
use super::{owner,Identity,Cell,Group,Groups,live,held,new_groups,claim_group,
    release_group,retire_once,admitted,reclaim,insert,state,expired,reject_stale,tail,recycle};

verus! {
type Node<T>=(PAtomicUsize,T);
type Ptr<T>=*mut Allocation<Node<T>>;
type Entry<T>=(Ptr<T>,Tracked<Share<Node<T>>>);
type Lease<T>=(Identity,Tracked<Group>,Entry<T>);
type Arena<T>=Vec<Cell<Entry<T>>>;

type Rest<T>=(Arena<T>,Option<usize>,T);
spec fn returned<T>(out:Rest<T>,v:T,k:Identity,chain:Seq<usize>,active:Set<usize>)->bool {
    let after=recycle(chain,k.1,k.2);
    &&& out.2==v
    &&& state(out.0@,out.1,after,active.remove(k.1))
    &&& expired(out.0@,after,k.1,k.2)
}

spec fn valid<T>(slots:&Arena<T>,free:Option<usize>,groups:Tracked<Groups>,
    node:Tracked<Pool<Node<T>>>,r:Lease<T>,chain:Seq<usize>,active:Set<usize>)->bool {
    let key=r.0;
    let p=r.2.0;
    let g=&groups@;
    let s=&node@;
    let stored=slots@[key.1 as int].value.unwrap();
    &&& active.contains(key.1)
    &&& state(slots@,free,chain,active)
    &&& slots@[key.1 as int].generation==key.2
    &&& linked(p,s) && s.count.value()==2
    &&& owns(s,&r.2.1@)
    &&& stored.0==p && owns(s,&stored.1@)
    &&& live(&s.credit.resource().value().value.0,g)
    &&& g.key==key && held(g,&r.1@) && g.count.value()==1 && !admitted(g)
}

fn final_drop<T>(slots:Arena<T>,free:Option<usize>,groups:Tracked<Groups>,
    node:Tracked<Pool<Node<T>>>,r:Lease<T>,chain:Ghost<Seq<usize>>,active:Ghost<Set<usize>>)->(out:Rest<T>)
    requires valid(&slots,free,groups,node,r,chain@,active@),
    ensures returned(out,node@.credit.resource().value().value.1,r.0,chain@,active@),
{
    let mut slots=slots;
    let mut free=free;
    let Tracked(mut g)=groups;
    let Tracked(s)=node;
    let (key,Tracked(ticket),(p,share))=r;
    proof {share.borrow().agree(&s.credit);}
    let body=independent(p,Tracked(share.borrow()));
    let seen=body.0.load(Tracked(&g.count));
    let right=release_group(&body.0,Tracked(&mut g),seen,Tracked(ticket),key).unwrap();
    let removed=group_remove!(@steps right,current,
        verus_exec_expr!(reclaim(&body.0,Tracked(g),&mut slots,&mut free,key.0,current,chain,active)));
    let (address,slot)=removed.unwrap().unwrap();
    reject_stale(&slots,key.0,key.0,key.1,key.2,Ghost(recycle(chain@,key.1,key.2)));
    assert(address==p);
    let Tracked(rest)=release_share(address,Tracked(s),slot,|_:Node<T>| ()).unwrap_err();
    // The arena has relinquished its physical credit. The claim's loan
    // still accesses the same value after the slot has gone stale.
    let remaining=use_ref(body);
    assert(remaining.1==rest.credit.resource().value().value.1);
    let result=release_share(p,Tracked(rest),share,|v:Node<T>| -> (x:T) ensures x==v.1, {v.1}).unwrap();
    (slots,free,result)
}

fn handoff<T>(slots:Arena<T>,free:Option<usize>,groups:Tracked<Groups>,
    node:Tracked<Pool<Node<T>>>,receipt:Lease<T>,trace:Vec<(bool,usize,usize)>,
    chain:Ghost<Seq<usize>>,active:Ghost<Set<usize>>)->(out:Rest<T>)
    requires valid(&slots,free,groups,node,receipt,chain@,active@),owner::sized::<Lease<T>>(),
    ensures returned(out,node@.credit.resource().value().value.1,receipt.0,chain@,active@),
{
    owner::retain_until_last(receipt,trace,|r:Lease<T>| -> (v:Rest<T>)
        requires r==receipt,
        ensures returned(v,node@.credit.resource().value().value.1,r.0,chain@,active@),
    {
        final_drop(slots,free,groups,node,r,chain,active)
    })
}

fn retire<T>(arena:usize,v:T,trace:Vec<(bool,usize,usize)>,slots:Arena<T>,free:Option<usize>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:Rest<T>)
    requires size_of::<Allocation<Node<T>>>()>0,owner::sized::<Lease<T>>(),
        state(slots@,free,chain,active),free.is_none() ==> slots.len()<usize::MAX,
    ensures out.2==v,exists|after:Seq<usize>| #[trigger] state(out.0@,out.1,after,active),
{
    let mut slots=slots;
    let mut free=free;
    let ghost planned=match free {
        Some(i)=>(arena,i,slots@[i as int].generation),
        None=>(arena,slots.len() as usize,0u64),
    };
    let (counter,Tracked(mut groups),Tracked(admission))=new_groups(Ghost(planned));
    let (p,Tracked(mut node),slot)=first((counter,v));
    let (id,generation)=insert(&mut slots,&mut free,(p,slot),Ghost(chain),Ghost(active));
    let key=(arena,id,generation);
    assert(key==planned);
    let entry=slots[id].value.as_ref().unwrap();
    proof {entry.1.borrow().agree(&node.credit);}
    let mut closed=false;
    let (body,share,ticket)=group_claim!(
        @steps closed,
        held_body=verus_exec_expr!(independent(p,Tracked(entry.1.borrow()))),
        fresh=verus_exec_expr!(clone_share(p,Tracked(&mut node),Tracked(entry.1.borrow()),1).unwrap().unwrap()),
        group=verus_exec_expr!({
            let observed=held_body.0.load(Tracked(&groups.count));
            claim_group(&held_body.0,Tracked(&mut groups),observed).unwrap().unwrap()
        }),
        (held_body,fresh,group),
    ).unwrap();
    let once=retire_once(&mut closed);
    assert(once);
    let n=body.0.load(Tracked(&groups.count));
    let result=release_group(&body.0,Tracked(&mut groups),n,Tracked(admission),key).unwrap();
    assert(result.is_none());
    let out=handoff(slots,free,Tracked(groups),Tracked(node),(key,ticket,(p,share)),trace,
        Ghost(tail(chain)),Ghost(active.insert(id)));
    proof {
        assert(active.insert(id).remove(id) =~= active);
        assert(state(out.0@,out.1,recycle(tail(chain),id,generation),active));
    }
    out
}
}
}
