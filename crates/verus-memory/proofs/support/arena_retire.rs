// Included by the generated public Arena client. T is the payload kept
// by the resident node. The logical counter has a separate permission.
verus! {
struct Resident<T> { node:T,retired:bool }

#[verifier::spinoff_prover]
fn close_resident<T>(arena:&mut Arena<Resident<T>>,key:Key,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:bool)
    requires consistent(old(arena),chain,active),valid_key(old(arena),key),
    ensures consistent(final(arena),chain,active),valid_key(final(arena),key),
        final(arena).id==old(arena).id,final(arena).len==old(arena).len,
        final(arena).slots.len()==old(arena).slots.len(),
        forall|i:int| 0<=i<old(arena).slots.len() && i!=key.index ==>
            #[trigger] final(arena).slots@[i]==old(arena).slots@[i],
        final(arena).slots@[key.index as int].value.unwrap().retired,
        forall|i:usize,g:u64| #[trigger] expired(old(arena).slots@,chain,i,g) ==>
            expired(final(arena).slots@,chain,i,g),
        out==!old(arena).slots@[key.index as int].value.unwrap().retired,
        final(arena).slots@[key.index as int].value.unwrap().node==
            old(arena).slots@[key.index as int].value.unwrap().node,
{
    let entry=arena.get_mut(key).unwrap();
    let first=retire_once(&mut entry.retired);
    proof {
        assert(active.contains(key.index));
        value_frame(old(arena).slots@,arena.slots@,arena.free,chain,active,key.index);
    }
    first
}

#[verifier::spinoff_prover]
fn reclaim_resident<T>(arena:&mut Arena<Resident<T>>,Ghost(counter):Ghost<PAtomicUsize>,
    Tracked(groups):Tracked<Groups>,last:Option<Identity>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:T)
    requires consistent(old(arena),chain,active),live(&counter,&groups),
        groups.count.value()==0,last==Some(groups.key),groups.key.0==old(arena).id,
        active.contains(groups.key.1),old(arena).slots@[groups.key.1 as int].generation==groups.key.2,
        old(arena).slots@[groups.key.1 as int].value.unwrap().retired,
    ensures out==old(arena).slots@[groups.key.1 as int].value.unwrap().node,
        final(arena).len+1==old(arena).len,final(arena).id==old(arena).id,
        final(arena).slots.len()==old(arena).slots.len(),
        forall|i:int| 0<=i<old(arena).slots.len() && i!=groups.key.1 ==>
            #[trigger] final(arena).slots@[i]==old(arena).slots@[i],
        consistent(final(arena),recycle(chain,groups.key.1,groups.key.2),active.remove(groups.key.1)),
        expired(final(arena).slots@,recycle(chain,groups.key.1,groups.key.2),groups.key.1,groups.key.2),
        forall|i:usize,g:u64| #[trigger] expired(old(arena).slots@,chain,i,g) ==>
            expired(final(arena).slots@,recycle(chain,groups.key.1,groups.key.2),i,g),
{
    proof {
        assert(groups.auth@.dom() =~= Set::<nat>::empty());
        assert(!admitted(&groups));
        assert(old(arena).slots@[groups.key.1 as int].value.is_some());
    }
    let retired=group_remove!(@steps last,k,verus_exec_expr!({
        let key=Key{arena:k.0,index:k.1,generation:k.2};
        arena.remove_live(key,Ghost(chain),Ghost(active))
    }));
    let entry=retired.unwrap().unwrap();
    assert(entry.retired);
    entry.node
}
}

verus! {
#[verifier::spinoff_prover]
fn through_public_arena<T>(arena:&mut Arena<Resident<T>>,value:T,early:bool,trace:Option<Vec<bool>>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)->(out:(T,Key,Ghost<Seq<usize>>))
    requires consistent(old(arena),chain,active),
        old(arena).free.is_none() ==> old(arena).slots.len()<usize::MAX,
    ensures out.0==value,final(arena).len==old(arena).len,final(arena).id==old(arena).id,
        consistent(final(arena),out.2@,active),out.1.arena==old(arena).id,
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
    let key=group_insert!(@steps initial,node=value,retired,verus_exec_expr!({
        assert(initial==1);
        arena.insert_live(Resident{node,retired},Ghost(chain),Ghost(active))
    }));
    let ghost occupied=active.insert(key.index);
    let ghost free=tail(chain);
    proof {
        if expired(old(arena).slots@,chain,key.index,key.generation) {
            assert(expired(arena.slots@,free,key.index,key.generation));
            assert(false);
        }
    }
    let identity=(key.arena,key.index,key.generation);
    let (counter,Tracked(mut groups),admission)=new_groups(Ghost(identity));
    let seen=counter.load(Tracked(&groups.count));
    let entry=arena.get(key).unwrap();
    let ticket=group_claim!(@steps entry.retired,table=(),node=(),
        token=verus_exec_expr!(claim_group(&counter,Tracked(&mut groups),seen).unwrap().unwrap()),token);
    let lease=ticket.unwrap();
    let last=if early {
        let closed=close_resident(arena,key,Ghost(free),Ghost(occupied));
        assert(closed);
        let previous=counter.load(Tracked(&groups.count));
        let first=release_group(&counter,Tracked(&mut groups),previous,admission,identity).unwrap();
        assert(first.is_none());
        lease_group(&counter,Tracked(&mut groups),lease,identity,trace)
    } else {
        let first=lease_group(&counter,Tracked(&mut groups),lease,identity,trace);
        assert(first.is_none());
        let closed=close_resident(arena,key,Ghost(free),Ghost(occupied));
        assert(closed);
        let previous=counter.load(Tracked(&groups.count));
        release_group(&counter,Tracked(&mut groups),previous,admission,identity).unwrap()
    };
    let again=close_resident(arena,key,Ghost(free),Ghost(occupied));
    assert(!again);
    let census=arena.listed(Ghost(free),Ghost(occupied));
    assert(census.len()==old(arena).len+1);
    let item=arena.get(key).unwrap();
    let denied=group_claim!(@steps item.retired,table=(),node=(),()=(),());
    assert(denied.is_none());
    assert(last==Some(identity) && groups.count.value()==0);
    let returned=reclaim_resident(arena,Ghost(counter),Tracked(groups),last,Ghost(free),Ghost(occupied));
    let stale=arena.get(key);
    assert(stale.is_none());
    proof {
        assert forall|j:int| 0<=j<old(arena).slots.len() && j!=key.index implies
            #[trigger] arena.slots@[j]==old(arena).slots@[j] by {}
        assert(occupied.remove(key.index) =~= active);
        assert(consistent(arena,recycle(free,key.index,key.generation),active));
    }
    let ghost rest=recycle(free,key.index,key.generation);
    proof {
        if key.generation<u64::MAX {assert(rest.len()>0 && rest[0]==key.index);}
    }
    (returned,key,Ghost(rest))
}
}

verus! {
spec fn tombstones<T>(arena:&Arena<Resident<T>>,free:Seq<usize>,keys:Seq<Key>)->bool {
    &&& forall|j:int| #![trigger keys[j]] 0<=j<keys.len() ==> {
        let k=keys[j];
        k.arena==arena.id && expired(arena.slots@,free,k.index,k.generation)
    }
    &&& keys.no_duplicates()
    &&& keys.len()>0 && keys.last().generation<u64::MAX ==> arena.free==Some(keys.last().index)
}

type PlainTrace=Option<Vec<bool>>;
type PlainEntries<T>=Arena<Resident<T>>;
spec fn plain_layout<T>()->bool {true}
}

// Run the same history induction over both slot representations.
macro_rules! group_history {
    ($name:ident,$arena:ident,$ready:ident,$trace:ident,$run:ident) => {
verus! {
#[verifier::spinoff_prover]
fn $name<T>(arena:&mut $arena<T>,input:T,schedule:Vec<(bool,$trace)>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:(T,Vec<Key>,Ghost<Seq<usize>>))
    requires $ready::<T>(),consistent(old(arena),chain,active),
    ensures out.0==input,final(arena).id==old(arena).id,final(arena).len==old(arena).len,
        consistent(final(arena),out.2@,active),tombstones(final(arena),out.2@,out.1@),
        old(arena).slots.len()<=final(arena).slots.len(),
        forall|j:int| 0<=j<old(arena).slots.len() && active.contains(j as usize) ==>
            #[trigger] final(arena).slots@[j]==old(arena).slots@[j],
        out.1.len()<=schedule.len(),
        out.1.len()<schedule.len() ==> final(arena).free.is_none() && final(arena).slots.len()==usize::MAX,
{
    let mut current=input;
    let mut keys=Vec::<Key>::new();
    let ghost mut free=chain;
    let mut work=schedule;
    while work.len()>0
        invariant $ready::<T>(),consistent(arena,free,active),tombstones(arena,free,keys@),
            arena.id==old(arena).id,arena.len==old(arena).len,current==input,
            keys.len()+work.len()==schedule.len(),
            old(arena).slots.len()<=arena.slots.len(),
            forall|j:int| 0<=j<old(arena).slots.len() && active.contains(j as usize) ==>
                #[trigger] arena.slots@[j]==old(arena).slots@[j],
        decreases work.len(),
    {
        if arena.free.is_none() && arena.slots.len()==usize::MAX {
            return (current,keys,Ghost(free));
        }
        let (early,trace)=work.pop().unwrap();
        let ghost before=arena.slots@;
        let ghost previous=keys@;
        let (returned,key,Ghost(after))= $run(arena,current,early,trace,Ghost(free),Ghost(active));
        proof {
            assert forall|j:int| 0<=j<old(arena).slots.len() && active.contains(j as usize) implies
                #[trigger] arena.slots@[j]==old(arena).slots@[j] by {
                assert(j!=key.index);
                assert(arena.slots@[j]==before[j]);
            }
            if previous.contains(key) {
                let i=choose|j:int| 0<=j<previous.len() && previous[j]==key;
                assert(expired(before,free,previous[i].index,previous[i].generation));
                assert(false);
            }
            if previous.len()>0 && previous.last().generation<u64::MAX {
                let k=previous[previous.len()-1];
                assert(expired(before,free,k.index,k.generation));
                assert(k.index==key.index && k.generation<key.generation);
            }
        }
        keys.push(key);
        proof {
            assert(keys@.no_duplicates());
            assert forall|j:int| #![trigger keys@[j]] 0<=j<keys.len() implies {
                let k=keys@[j];
                k.arena==arena.id && expired(arena.slots@,after,k.index,k.generation)
            } by {
                if j<previous.len() {
                    assert(keys@[j]==previous[j]);
                    assert(expired(before,free,previous[j].index,previous[j].generation));
                } else {assert(keys@[j]==key);}
            }
            free=after;
        }
        current=returned;
    }
    (current,keys,Ghost(free))
}
}
    };
}
group_history!(repeated_groups,PlainEntries,plain_layout,PlainTrace,through_public_arena);
