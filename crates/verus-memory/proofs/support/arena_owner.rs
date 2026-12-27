// Private to the generated owner projection. The counted methods are
// the same checked constructor, clone, dereference and release used there.
use super::{Arena,Resident,Key,consistent,expired,new_groups,
    claim_group,release_group,drop_claim,close_resident,reclaim_resident,
    tail,recycle,tombstones,Group,Groups,held,live,admitted,Identity};

use vstd::cell::pcell::PCell as TableCell;

verus! {
type ResidentNode<T>=(vstd::atomic::PAtomicUsize,T);
type NodeTrace=Option<Vec<(bool,usize,usize)>>;
type Claim<T>=(Key,Counted<ResidentNode<T>>,Tracked<Group>);
type Table<T>=TableCell<Entries<T>>;
type TableRef<T>=(Counted<Table<T>>,Tracked<Pool<Table<T>>>,
    Tracked<vstd::cell::pcell::PointsTo<Entries<T>>>);
type Escaping<T>=(Claim<T>,Counted<Table<T>>);
spec fn node_layout<T>()->bool {
    &&& size_of::<Allocation<ResidentNode<T>>>()>0
    &&& size_of::<Allocation<Claim<T>>>()>0
    &&& size_of::<Allocation<Table<T>>>()>0
    &&& size_of::<Allocation<Escaping<T>>>()>0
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

spec fn owns_table<T>(h:&TableRef<T>)->bool {
    &&& linked(h.0.ptr.as_ptr(),&h.1@) && owns(&h.1@,&h.0.ownership@)
    &&& h.1@.count.value()==1
    &&& h.2@.id()==h.1@.credit.resource().value().value.id()
}

// Project the Mutex boundary as the unique cell permission. The public
// slot vector and free-list metadata are moved into that same cell.
#[verifier::spinoff_prover]
fn carry_table<T>(state:Entries<T>,receipt:Claim<T>,trace:NodeTrace)
    ->(out:(Claim<T>,TableRef<T>))
    requires node_layout::<T>(),
    ensures out.0==receipt,owns_table(&out.1),*out.1.2@.value()==state,
{
    let (cell,permit)=TableCell::new(state);
    let (root,Tracked(mut roots))=Counted::start(cell);
    match trace {
        None=>(receipt,(root,Tracked(roots),permit)),
        Some(steps)=>{
            let held=root.clone_once(Tracked(&mut roots)).unwrap();
            let rest=root.release(Tracked(roots),|_:Table<T>| ()).unwrap_err();
            assert(rest@.count.value()==1);
            let stored=(receipt,held);
            let (claim,table)=until_last(stored,steps,|x:Escaping<T>|->(r:Escaping<T>)
                ensures r==x,
            {x}).0;
            (claim,(table,rest,permit))
        }
    }
}

spec fn available<T>(table:&Entries<T>,key:Key)->bool {
    super::valid_key(table,key) && !table.slots@[key.index as int].value.unwrap().retired
}

// Scoped access borrows the table throughout the claim. A missing key
// or closed entry must leave both physical and logical state untouched.
#[verifier::spinoff_prover]
fn scoped_claim<T>(table:&Entries<T>,key:Key,
    Tracked(pool):Tracked<&mut Pool<ResidentNode<T>>>,Tracked(g):Tracked<&mut Groups>)
    ->(out:Option<(Counted<ResidentNode<T>>,Tracked<Group>)>)
    requires available(table,key) ==> {
        let node=table.slots@[key.index as int].value.unwrap().node;
        &&& linked(node.ptr.as_ptr(),old(pool)) && owns(old(pool),&node.ownership@)
        &&& live(&old(pool).credit.resource().value().value.0,old(g))
        &&& admitted(old(g)) && old(g).key==(key.arena,key.index,key.generation)
        &&& old(pool).count.value()<usize::MAX && 0<old(g).count.value()<usize::MAX
    },
    ensures out.is_some()==available(table,key),
        match out {
            None=>*final(g)==*old(g) && *final(pool)==*old(pool),
            Some((owner,ticket))=>{
                let node=table.slots@[key.index as int].value.unwrap().node;
                &&& linked(node.ptr.as_ptr(),final(pool)) && owns(final(pool),&node.ownership@)
                &&& owner.ptr.as_ptr()==node.ptr.as_ptr() && owns(final(pool),&owner.ownership@)
                &&& final(pool).credit.resource()==old(pool).credit.resource()
                &&& final(pool).credit.id()==old(pool).credit.id() && final(pool).free==old(pool).free
                &&& final(pool).count.value()==old(pool).count.value()+1
                &&& live(&final(pool).credit.resource().value().value.0,final(g))
                &&& final(g).key==old(g).key && final(g).auth.id()==old(g).auth.id()
                &&& admitted(final(g)) && final(g).count.value()==old(g).count.value()+1
                &&& held(final(g),&ticket@) && ticket@.key()!=0
            },
        },
{
    NATIVE_SCOPED_CLAIM
}

// Simulate a competing group release between observing the logical
// count and committing the new claim. The candidate already has a
// physical share throughout the failed and retried CAS operations.
#[verifier::spinoff_prover]
fn competing_claim<T>(entry:&Resident<Counted<ResidentNode<T>>>,identity:Identity,
    Tracked(pool):Tracked<Pool<ResidentNode<T>>>,Tracked(g):Tracked<&mut Groups>)
    ->(out:(Counted<ResidentNode<T>>,Tracked<Group>,Tracked<Pool<ResidentNode<T>>>))
    requires !entry.retired,linked(entry.node.ptr.as_ptr(),&pool),
        owns(&pool,&entry.node.ownership@),pool.count.value()==1,
        live(&pool.credit.resource().value().value.0,old(g)),
        old(g).count.value()==1,admitted(old(g)),identity==old(g).key,
    ensures linked(entry.node.ptr.as_ptr(),&out.2@),
        out.2@.credit.id()==pool.credit.id(),out.2@.credit.resource()==pool.credit.resource(),
        out.2@.count.value()==2,out.2@.free==pool.free,
        out.0.ptr.as_ptr()==entry.node.ptr.as_ptr(),owns(&out.2@,&out.0.ownership@),
        live(&pool.credit.resource().value().value.0,final(g)),
        final(g).key==identity,admitted(final(g)),final(g).count.value()==2,
        final(g).auth.id()==old(g).auth.id(),held(final(g),&out.1@),out.1@.key()!=0,
{
    let tracked mut current=pool;
    proof {entry.node.ownership.borrow().agree(&current.credit);}
    let (old_owner,first_right)=group_claim!(@steps entry.retired,
        before=verus_exec_expr!(entry.node.deref()),
        initial=verus_exec_expr!(entry.node.clone_once(Tracked(&mut current)).unwrap()),
        first=verus_exec_expr!({
            let seen=before.0.load(Tracked(&g.count));
            claim_group(&before.0,Tracked(&mut *g),seen).unwrap().unwrap()
        }),
        (initial,first)
    ).unwrap();
    proof {old_owner.ownership.borrow().agree(&current.credit);}
    let old_body=old_owner.deref();
    let (lease,ticket)=group_claim!(@steps entry.retired,
        body=verus_exec_expr!(entry.node.deref()),
        peer=verus_exec_expr!(entry.node.clone_once(Tracked(&mut current)).unwrap()),
        right=verus_exec_expr!({
            let mut seen=body.0.load(Tracked(&g.count));
            assert(seen==2 && current.count.value()==3);
            let n=old_body.0.load(Tracked(&g.count));
            let prior=release_group(&old_body.0,Tracked(&mut *g),n,first_right,identity).unwrap();
            assert(prior.is_none());
            let miss=claim_group(&body.0,Tracked(&mut *g),seen);
            let trial=refresh_word!(seen,miss);
            assert(trial.is_none() && seen==1);
            claim_group(&body.0,Tracked(&mut *g),seen).unwrap().unwrap()
        }),
        (peer,right)
    ).unwrap();
    let rest=old_owner.release(Tracked(current),|_:ResidentNode<T>| ()).unwrap_err();
    assert(rest@.count.value()==2);
    (lease,ticket,rest)
}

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
        !active.contains(out.1.index),old(arena).slots.len()<=final(arena).slots.len(),
        forall|j:int| 0<=j<old(arena).slots.len() && j!=out.1.index ==>
            #[trigger] final(arena).slots@[j]==old(arena).slots@[j],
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
    let (slot,Tracked(pool))=Counted::start((counter,value));
    let p=slot.as_ptr();
    let key=arena.insert_live(Resident{node:slot,retired:false},Ghost(chain),Ghost(active));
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
    let (lease,ticket,Tracked(mut pool))=competing_claim(resident,identity,Tracked(pool),Tracked(&mut groups));
    proof {lease.ownership.borrow().agree(&pool.credit);}
    let result=if early {
        let (other,observer)=scoped_claim(&*arena,key,Tracked(&mut pool),Tracked(&mut groups)).unwrap();
        proof {other.ownership.borrow().agree(&pool.credit);}
        let observer_body=other.deref();
        let callback=&observer_body.1;
        let once=close_resident(arena,key,Ghost(free),Ghost(occupied));
        assert(once);
        let ghost before_reentry=pool;
        let ghost rights_before=groups;
        let reentry=scoped_claim(&*arena,key,Tracked(&mut pool),Tracked(&mut groups));
        assert(reentry.is_none() && pool==before_reentry && groups==rights_before);
        let owner=arena.get(key).unwrap();
        proof {owner.node.ownership.borrow().agree(&pool.credit);}
        let admission_loan=owner.node.deref();
        let mut seen=admission_loan.0.load(Tracked(&groups.count));
        assert(seen==3);
        // An existing independent claim drops after the admission
        // load. Its logical debit does not require the table lock.
        let observed=use_ref(callback);
        assert(*observed==value);
        let n=observer_body.0.load(Tracked(&groups.count));
        let prior=release_group(&observer_body.0,Tracked(&mut groups),n,observer,identity).unwrap();
        assert(prior.is_none());
        let Tracked(pool)=other.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();
        assert(pool.count.value()==2);
        let rejected=release_group(&admission_loan.0,Tracked(&mut groups),seen,admission,identity);
        let (actual,retained)=rejected.unwrap_err();
        let miss:Result<usize,usize>=Err(actual);
        let pending=refresh_word!(seen,miss);
        assert(pending.is_none() && seen==2);
        let deferred=release_group(&admission_loan.0,Tracked(&mut groups),seen,retained,identity).unwrap();
        assert(deferred.is_none());
        // A private placeholder keeps the moved-out slot inaccessible.
        let mut state=Arena{id:0,slots:Vec::new(),free:None,len:0};
        std::mem::swap(&mut *arena,&mut state);
        let ((held,lease,ticket),(table,Tracked(roots),Tracked(mut guard)))=
            carry_table(state,(key,lease,ticket),trace);
        proof {table.ownership.borrow().agree(&roots.credit);}
        let cell=table.deref();
        let ghost expected=*cell;
        let slots=cell.borrow_mut(Tracked(&mut guard));
        assert(held==key);
        let loan=lease.deref();
        let detached=drop_claim(&mut *slots,&loan.0,held,Tracked(&mut groups),ticket,
            Ghost(free),Ghost(occupied)).unwrap();
        assert(detached.ptr.as_ptr()==p);
        let Tracked(rest)=detached.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();
        assert(rest.count.value()==1);
        let stale=slots.get(key);
        assert(stale.is_none());
        let ghost expected_slots=*guard.value();
        *arena=table.release(Tracked(roots),|cell:Table<T>|->(v:Entries<T>)
            requires cell==expected,
            ensures v==expected_slots,
        {cell.into_inner(Tracked(guard))}).unwrap();
        let still_live=use_ref(loan);
        assert(still_live.1==value);
        lease.release(Tracked(rest),|node:ResidentNode<T>|->(v:T)
            ensures v==node.1,
        {node.1}).unwrap()
    } else {
        let (held,lease,ticket)=last_claim((key,lease,ticket),trace);
        assert(held==key);
        let loan=lease.deref();
        let pending=drop_claim(&mut *arena,&loan.0,held,Tracked(&mut groups),ticket,
            Ghost(free),Ghost(occupied));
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
    if key.index!=0 && arena.slots.len()>0 {
        proof {
            if old(arena).slots.len()>0 {
                assert(arena.slots@[0]==old(arena).slots@[0]);
            }
        }
    }
    let ghost after=recycle(free,key.index,key.generation);
    proof {
        assert forall|j:int| 0<=j<old(arena).slots.len() && j!=key.index implies
            #[trigger] arena.slots@[j]==old(arena).slots@[j] by {}
        assert(occupied.remove(key.index) =~= active);
        assert(consistent(arena,after,active));
        if key.generation<u64::MAX {assert(after.len()>0 && after[0]==key.index);}
    }
    (result,key,Ghost(after))
}
}

group_history!(repeated_nodes,Entries,node_layout,NodeTrace,retire_node);
