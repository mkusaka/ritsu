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
pub closed spec fn removal_ready<T>(a:&Arena<T>,key:Key)->bool {
    valid_key(a,key) ==> a.len>0 && a.slots@[key.index as int].next.is_none()
}
pub closed spec fn removed_key<T>(a:&Arena<T>,b:&Arena<T>,key:Key,out:Option<T>)->bool {
    if valid_key(a,key) {
        &&& b.id==a.id && b.len+1==a.len
        &&& retirement_effect(a.slots@,b.slots@,a.free,b.free,key.index,out)
    } else {out.is_none() && *a==*b}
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

verus! {
spec fn consistent<T>(a:&Arena<T>,chain:Seq<usize>,live:Set<usize>)->bool {
    state(a.slots@,a.free,chain,live) && a.len==live.len()
}

proof fn bound_count(live:Set<usize>,n:nat)
    requires n<=usize::MAX,forall|k:usize| #[trigger] live.contains(k) ==> k<n,
    ensures live.len()<=n,
    decreases n,
{
    if n==0 {
        assert(live =~= Set::<usize>::empty());
    } else {
        let i=(n-1) as usize;
        assert forall|k:usize| #[trigger] live.remove(i).contains(k) implies k<i by {
            assert(live.contains(k));
        }
        bound_count(live.remove(i),i as nat);
        if !live.contains(i) {assert(live.remove(i) =~= live);}
    }
}

proof fn has_space<T>(a:&Arena<T>,chain:Seq<usize>,live:Set<usize>)
    requires consistent(a,chain,live),a.free.is_none() ==> a.slots.len()<usize::MAX,
    ensures a.len<usize::MAX,
{
    assert forall|i:usize| #[trigger] live.contains(i) implies i<a.slots.len() by {}
    if let Some(i)=a.free {
        assert(chain.len()>0 && chain[0]==i);
        in_chain(a.slots@,a.free,chain,live,i);
        assert forall|k:usize| #[trigger] live.insert(i).contains(k) implies k<a.slots.len() by {
            if k!=i {assert(live.contains(k));}
        }
        bound_count(live.insert(i),a.slots.len() as nat);
        assert(live.insert(i).len()==live.len()+1);
    } else {bound_count(live,a.slots.len() as nat);}
}

// Bridge the physical methods to clients carrying logical live membership.
impl<T> Arena<T> {
    fn insert_live(&mut self,value:T,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
        ->(out:Key)
        requires consistent(old(self),chain,live),old(self).free.is_none() ==> old(self).slots.len()<usize::MAX,
        ensures consistent(final(self),tail(chain),live.insert(out.index)),final(self).id==old(self).id,
            final(self).len==old(self).len+1,valid_key(final(self),out),!live.contains(out.index),
            final(self).slots@[out.index as int].value==Some(value),
            old(self).slots.len()<=final(self).slots.len()<=old(self).slots.len()+1,
            forall|i:int| 0<=i<old(self).slots.len() && i!=out.index ==>
                #[trigger] final(self).slots@[i]==old(self).slots@[i],
            old(self).free.is_none() ==> out.index==old(self).slots.len() && out.generation==0,
            old(self).free.is_some() ==> out.index==old(self).free.unwrap() &&
                out.generation==old(self).slots@[out.index as int].generation,
            forall|i:usize,g:u64| #[trigger] expired(old(self).slots@,chain,i,g) ==>
                expired(final(self).slots@,tail(chain),i,g),
    {
        proof {
            has_space(self,chain,live);
            if let Some(i)=self.free {
                assert(chain.len()>0 && chain[0]==i);
                assert(linked_cell(self.slots@,chain,0));
            }
        }
        let key=self.insert(value);
        proof {
            allocation_refines(old(self).slots@,self.slots@,old(self).free,self.free,
                value,(key.index,key.generation),chain,live);
        }
        key
    }
    fn remove_live(&mut self,key:Key,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
        ->(out:Option<T>)
        requires consistent(old(self),chain,live),
        ensures final(self).id==old(self).id,
            if valid_key(old(self),key) {
                &&& out.is_some() && out==old(self).slots@[key.index as int].value
                &&& consistent(final(self),recycle(chain,key.index,key.generation),live.remove(key.index))
                &&& expired(final(self).slots@,recycle(chain,key.index,key.generation),key.index,key.generation)
                &&& final(self).len+1==old(self).len
                &&& final(self).slots.len()==old(self).slots.len()
                &&& forall|i:int| 0<=i<old(self).slots.len() && i!=key.index ==>
                    #[trigger] final(self).slots@[i]==old(self).slots@[i]
                &&& forall|i:usize,g:u64| #[trigger] expired(old(self).slots@,chain,i,g) ==>
                    expired(final(self).slots@,recycle(chain,key.index,key.generation),i,g)
            } else {out.is_none() && *final(self)==*old(self)},
    {
        proof {
            if valid_key(self,key) {
                let id=key.index;
                assert(live.contains(id));
                if chain.contains(id) {in_chain(self.slots@,self.free,chain,live,id);}
                assert(self.slots@[id as int].next.is_none());
                assert(live.remove(id).len()+1==live.len());
            }
        }
        let out=self.remove(key);
        proof {
            if valid_key(old(self),key) {
                retirement_refines(old(self).slots@,self.slots@,old(self).free,self.free,
                    key.index,out,chain,live);
            }
        }
        out
    }
}
}
