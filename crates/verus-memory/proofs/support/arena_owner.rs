// Private to the generated owner projection. The counted methods are
// the same checked constructor, clone, dereference and release used there.
use super::{Arena,Resident,Key,consistent,expired,new_groups,
    claim_group,release_group,lease_group,close_resident,reclaim_resident,
    tail,recycle,tombstones,Group};

verus! {
type ResidentNode<T>=(vstd::atomic::PAtomicUsize,T);
type NodeTrace=Option<Vec<(bool,usize,usize)>>;
type Claim<T>=(Key,Counted<ResidentNode<T>>,Tracked<Group>);
spec fn node_layout<T>()->bool {
    size_of::<Allocation<ResidentNode<T>>>()>0 && size_of::<Allocation<Claim<T>>>()>0
}

// A scoped credit remains on the stack. An escaping claim owns a
// single node share even when many lease handles exist.
fn last_claim<T>(receipt:Claim<T>,trace:NodeTrace)->(out:Claim<T>)
    requires node_layout::<T>(),
    ensures out==receipt,
{
    match trace {
        None=>receipt,
        Some(steps)=>until_last(receipt,steps,|owned:Claim<T>|->(r:Claim<T>)
            ensures r==owned,
        {owned}).0,
    }
}
type Entries<T>=Arena<Resident<Counted<ResidentNode<T>>>>;

#[verifier::spinoff_prover]
fn retire_node<T>(arena:&mut Entries<T>,value:T,early:bool,trace:NodeTrace,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(T,Key,Ghost<Seq<usize>>))
    requires node_layout::<T>(),
        consistent(old(arena),chain,active),
        old(arena).free.is_none() ==> old(arena).slots.len()<usize::MAX,
    ensures out.0==value,out.1.arena==old(arena).id,
        final(arena).id==old(arena).id,final(arena).len==old(arena).len,
        consistent(final(arena),out.2@,active),
        expired(final(arena).slots@,out.2@,out.1.index,out.1.generation),
        !expired(old(arena).slots@,chain,out.1.index,out.1.generation),
        old(arena).free.is_some() ==> out.1.index==old(arena).free.unwrap() &&
            out.1.generation==old(arena).slots@[out.1.index as int].generation,
        out.1.generation<u64::MAX ==> final(arena).free==Some(out.1.index),
        forall|i:usize,g:u64| #[trigger] expired(old(arena).slots@,chain,i,g) ==>
            expired(final(arena).slots@,out.2@,i,g),
{
    let ghost planned=match arena.free {
        Some(i)=>(arena.id,i,arena.slots@[i as int].generation),
        None=>(arena.id,arena.slots.len() as usize,0u64),
    };
    let (counter,Tracked(mut groups),admission)=new_groups(Ghost(planned));
    let (p,Tracked(mut pool),share)=first((counter,value));
    let slot=Counted{ptr:owner_pointer!(new p),ownership:share};
    let key=arena.insert(Resident{node:slot,retired:false},Ghost(chain),Ghost(active));
    let identity=(key.arena,key.index,key.generation);
    assert(identity==planned);
    let ghost occupied=active.insert(key.index);
    let ghost free=tail(chain);
    proof {
        if expired(old(arena).slots@,chain,key.index,key.generation) {
            assert(expired(arena.slots@,free,key.index,key.generation));
            assert(false);
        }
    }
    let resident=arena.get(key).unwrap();
    proof {resident.node.ownership.borrow().agree(&pool.credit);}
    let (lease,ticket)=group_claim!(@steps resident.retired,
        body=verus_exec_expr!(resident.node.deref()),
        peer=verus_exec_expr!(resident.node.clone_once(Tracked(&mut pool)).unwrap()),
        right=verus_exec_expr!({
            let seen=body.0.load(Tracked(&groups.count));
            claim_group(&body.0,Tracked(&mut groups),seen).unwrap().unwrap()
        }),
        (peer,right)
    ).unwrap();
    proof {lease.ownership.borrow().agree(&pool.credit);}
    let result=if early {
        let once=close_resident(arena,key,Ghost(free),Ghost(occupied));
        assert(once);
        let owner=arena.get(key).unwrap();
        proof {owner.node.ownership.borrow().agree(&pool.credit);}
        let admission_loan=owner.node.deref();
        let seen=admission_loan.0.load(Tracked(&groups.count));
        let deferred=release_group(&admission_loan.0,Tracked(&mut groups),seen,admission,identity).unwrap();
        assert(deferred.is_none());
        let (held,lease,ticket)=last_claim((key,lease,ticket),trace);
        assert(held==key);
        let loan=lease.deref();
        let last=lease_group(&loan.0,Tracked(&mut groups),ticket,(held.arena,held.index,held.generation),None);
        let detached=reclaim_resident(arena,Ghost(loan.0),Tracked(groups),last,Ghost(free),Ghost(occupied));
        assert(detached.ptr.as_ptr()==p);
        let Tracked(rest)=detached.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();
        assert(rest.count.value()==1);
        let stale=arena.get(key);
        assert(stale.is_none());
        let still_live=use_ref(loan);
        assert(still_live.1==value);
        lease.release(Tracked(rest),|node:ResidentNode<T>|->(v:T)
            ensures v==node.1,
        {node.1}).unwrap()
    } else {
        let (held,lease,ticket)=last_claim((key,lease,ticket),trace);
        assert(held==key);
        let loan=lease.deref();
        let pending=lease_group(&loan.0,Tracked(&mut groups),ticket,(held.arena,held.index,held.generation),None);
        assert(pending.is_none());
        let Tracked(slot_only)=lease.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();
        assert(slot_only.count.value()==1);
        let once=close_resident(arena,key,Ghost(free),Ghost(occupied));
        assert(once);
        let resident=arena.get(key).unwrap();
        proof {resident.node.ownership.borrow().agree(&slot_only.credit);}
        let body=resident.node.deref();
        let seen=body.0.load(Tracked(&groups.count));
        let last=release_group(&body.0,Tracked(&mut groups),seen,admission,identity).unwrap();
        let ghost counter_id=body.0;
        let detached=reclaim_resident(arena,Ghost(counter_id),Tracked(groups),last,Ghost(free),Ghost(occupied));
        assert(detached.ptr.as_ptr()==p);
        detached.release(Tracked(slot_only),|node:ResidentNode<T>|->(v:T)
            ensures v==node.1,
        {node.1}).unwrap()
    };
    let ghost after=recycle(free,key.index,key.generation);
    proof {
        assert(occupied.remove(key.index) =~= active);
        assert(consistent(arena,after,active));
        if key.generation<u64::MAX {assert(after.len()>0 && after[0]==key.index);}
    }
    (result,key,Ghost(after))
}
}

group_history!(repeated_nodes,Entries,node_layout,NodeTrace,retire_node);
