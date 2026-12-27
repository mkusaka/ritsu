include!("arena.rs");
include!("../src/arena_claim.rs");
include!("support/arena_lookup.rs");
use vstd::atomic::{PAtomicUsize, PermissionUsize};

verus! {
fn issue(counter:&PAtomicUsize,Tracked(perm):Tracked<&mut PermissionUsize>,seen:usize)
    ->(out:Result<Option<usize>,usize>)
    requires old(perm).id()==counter.id(), seen<=old(perm).value(),
    ensures final(perm).id()==counter.id(), final(perm).value()>=old(perm).value(),
        match out {
            Err(actual)=>actual>seen && actual==old(perm).value() && actual==final(perm).value(),
            Ok(None)=>seen==usize::MAX && final(perm).value()==usize::MAX,
            Ok(Some(id))=>id==old(perm).value() && final(perm).value()==id+1,
        },
{
    let permission=Tracked(perm);
    issue_id!(seen,next,counter.compare_exchange(permission,seen,next))
}
}

// The SC projection uses the checked issue step for each native CAS.
// A swap represents arbitrary intervening allocations. The rank is the
// remaining ID space and does not depend on how many cuts were supplied.
macro_rules! project_claim {
    (fn claim_identifier(counter:&AtomicUsize)->Option<usize> {
        let mut $id:ident=counter.load(Ordering::Relaxed);
        loop {
            match issue_id!(id,next,counter.compare_exchange(id,next,Ordering::Relaxed,Ordering::Relaxed)) {
                Ok($grant:ident)=>return $answer:ident,
                Err($actual:ident)=>$current:ident=$observed:expr,
            }
        }
    }) => {
        verus! {
        fn claim_identifier(counter:&PAtomicUsize,Tracked(p):Tracked<&mut PermissionUsize>,
            cuts:&Vec<usize>)->(out:Option<usize>)
            requires old(p).id()==counter.id(),
            ensures final(p).id()==counter.id(),old(p).value()<=final(p).value(),
                match out {
                    None=>final(p).value()==usize::MAX,
                    Some(n)=>old(p).value()<=n<usize::MAX && final(p).value()==n+1,
                },
        {
            let mut $id=counter.load(Tracked(&*p));
            let mut i=0usize;
            loop
                invariant p.id()==counter.id(),p.value()==$id,old(p).value()<=$id,i<=cuts.len(),
                decreases usize::MAX-$id,
            {
                if i<cuts.len() {
                    let advanced=cuts[i];
                    if advanced>$id {
                        let _=counter.swap(Tracked(&mut *p),advanced);
                    }
                    i+=1;
                }
                match issue(counter,Tracked(&mut *p),$id) {
                    Ok($grant)=>return $answer,
                    Err($actual)=>{
                        $current=$observed;
                        assert($id==p.value());
                    }
                }
            }
        }
        }
    };
}
arena_claim!(project_claim);

include!("../src/arena_layout.rs");

verus! {
impl<T> Arena<T> {
    pub closed spec fn occupied_count(&self)->usize { self.len }
}

pub closed spec fn valid_key<T>(a:&Arena<T>,key:Key)->bool {
    &&& key.arena==a.id && key.index<a.slots.len()
    &&& a.slots@[key.index as int].generation==key.generation
    &&& a.slots@[key.index as int].value.is_some()
}
pub closed spec fn insert_ready<T>(a:&Arena<T>)->bool {
    &&& a.len<usize::MAX
    &&& match a.free {
        Some(i)=>i<a.slots.len() && a.slots@[i as int].value.is_none(),
        None=>a.slots.len()<usize::MAX,
    }
}
pub closed spec fn inserted<T>(a:&Arena<T>,b:&Arena<T>,x:T,key:Key)->bool {
    &&& b.id==a.id && b.len==a.len+1 && key.arena==a.id
    &&& allocation_effect(a.slots@,b.slots@,a.free,b.free,x,(key.index,key.generation))
}
pub closed spec fn resident<T>(a:&Arena<T>,key:Key)->Option<T> {
    a.slots@[key.index as int].value
}
pub closed spec fn edited<T>(a:&Arena<T>,b:&Arena<T>,key:Key,value:T)->bool {
    &&& b.id==a.id && b.len==a.len && b.free==a.free
    &&& b.slots@==a.slots@.update(key.index as int,Cell{
        generation:key.generation,next:a.slots@[key.index as int].next,value:Some(value)})
}
}
