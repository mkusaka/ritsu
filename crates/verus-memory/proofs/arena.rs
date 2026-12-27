include!("storage.rs");
include!("../src/arena_steps.rs");
macro_rules! checked_arena {
    (struct Cell<T> $fields:tt
     fn allocate_cell<T>($s:ident:&mut Vec<Cell<T>>,$f:ident:&mut Option<usize>,$x:ident:T)
        ->(usize,u64) $alloc:block
     fn retire_cell<T>($slot:ident:&mut Cell<T>,$idx:ident:usize,$free:ident:&mut Option<usize>)
        ->Option<T> $retire:block) => {
        verus! {
            struct Cell<T> $fields
            fn allocate_cell<T>($s:&mut Vec<Cell<T>>,$f:&mut Option<usize>,$x:T)
                ->(out:(usize,u64))
                requires match *old($f) {
                    Some(i)=>i<old($s).len() && old($s)@[i as int].value.is_none(),
                    None=>old($s).len()<usize::MAX,
                },
                ensures match *old($f) {
                    Some(i)=>out==(i,old($s)@[i as int].generation)
                        && *final($f)==old($s)@[i as int].next
                        && final($s)@==old($s)@.update(i as int,Cell{
                            generation:out.1,value:Some($x),next:None}),
                    None=>out==(old($s).len() as usize,0u64) && final($f).is_none()
                        && final($s)@==old($s)@.push(Cell{generation:0,value:Some($x),next:None}),
                },
            $alloc
            fn retire_cell<T>($slot:&mut Cell<T>,$idx:usize,$free:&mut Option<usize>)
                ->(out:Option<T>)
                requires old($slot).value.is_some(),old($slot).next.is_none(),
                ensures out==old($slot).value,final($slot).value.is_none(),
                    if old($slot).generation==u64::MAX {
                        final($slot).generation==u64::MAX && final($slot).next.is_none()
                        && *final($free)==*old($free)
                    } else {
                        final($slot).generation==old($slot).generation+1
                        && final($slot).next==*old($free) && *final($free)==Some($idx)
                    },
            $retire
        }
    };
}
arena_steps!(checked_arena);

verus! {
spec fn link(chain:Seq<usize>,j:int)->Option<usize> {
    if j<chain.len() {Some(chain[j])} else {None}
}
spec fn linked_cell<T>(v:Seq<Cell<T>>,chain:Seq<usize>,j:int)->bool {
    let i=chain[j] as int;
    &&& i<v.len()
    &&& v[i].value.is_none()
    &&& v[i].next==link(chain,j+1)
}
spec fn state<T>(v:Seq<Cell<T>>,free:Option<usize>,chain:Seq<usize>,live:Set<usize>)->bool {
    &&& free==link(chain,0)
    &&& chain.no_duplicates()
    &&& forall|j:int| 0<=j<chain.len() ==> #[trigger] linked_cell(v,chain,j)
    &&& forall|i:usize| #[trigger] live.contains(i) == (i<v.len() && v[i as int].value.is_some())
    &&& forall|i:usize| i<v.len() && !chain.contains(i) ==> (
        #[trigger] v[i as int].next.is_none()
        && (v[i as int].value.is_none() ==> v[i as int].generation==u64::MAX))
}
proof fn empty<T>()
    ensures state(Seq::<Cell<T>>::empty(),None,Seq::empty(),Set::empty()),
{}

proof fn in_chain<T>(v:Seq<Cell<T>>,free:Option<usize>,chain:Seq<usize>,live:Set<usize>,i:usize)
    requires state(v,free,chain,live),chain.contains(i),
    ensures i<v.len(),v[i as int].value.is_none(),!live.contains(i),
{
    let j=choose|j:int| 0<=j<chain.len() && chain[j]==i;
    assert(linked_cell(v,chain,j));
}
spec fn tail(chain:Seq<usize>)->Seq<usize> {
    if chain.len()>0 {chain.skip(1)} else {chain}
}
fn insert<T>(v:&mut Vec<Cell<T>>,free:&mut Option<usize>,x:T,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
    ->(out:(usize,u64))
    requires state(old(v)@,*old(free),chain,live),
        old(free).is_none() ==> old(v).len()<usize::MAX,
    ensures state(final(v)@,*final(free),tail(chain),live.insert(out.0)),
        old(v).len()<=final(v).len()<=old(v).len()+1,
        old(free).is_none() ==> out.0==old(v).len() && out.1==0,
        old(free).is_some() ==> out.0==old(free).unwrap() && out.1==old(v)@[out.0 as int].generation,
        forall|i:usize,g:u64| #[trigger] expired(old(v)@,chain,i,g) ==>
            expired(final(v)@,tail(chain),i,g),
        !live.contains(out.0),live.insert(out.0).len()==live.len()+1,
        out.0<final(v).len(),final(v)@[out.0 as int].value==Some(x),
        final(v)@[out.0 as int].generation==out.1,
        forall|i:int|0<=i<old(v).len() && i!=out.0 ==> #[trigger] final(v)@[i]==old(v)@[i],
{
    let ghost before=v@;
    proof {
        if chain.len()>0 { assert(linked_cell(before,chain,0)); }
    }
    let (id,g)=allocate_cell(v,free,x);
    proof {
        let rest=tail(chain);
        if chain.len()>0 {
            assert(linked_cell(before,chain,0));
            assert(id==chain[0]);
            assert(rest.no_duplicates());
            assert(!rest.contains(id));
            assert forall|j:int| 0<=j<rest.len() implies #[trigger] linked_cell(v@,rest,j) by {
                assert(linked_cell(before,chain,j+1));
                assert(rest[j]==chain[j+1] && rest[j]!=id);
            }
        }
        assert forall|i:usize,t:u64| #[trigger] expired(before,chain,i,t) implies
            expired(v@,rest,i,t) by {
            if i==id {
                assert(chain[0]==i);
                assert(chain.contains(i));
            } else if rest.contains(i) {
                let j=choose|j:int| 0<=j<rest.len() && rest[j]==i;
                assert(chain[j+1]==i);
            }
        }
        assert forall|i:usize| #[trigger] live.insert(id).contains(i) ==
            (i<v.len() && v@[i as int].value.is_some()) by {
            assert(live.contains(i)==(i<before.len() && before[i as int].value.is_some()));
        }
        assert forall|i:usize| i<v.len() && !rest.contains(i) implies (
            #[trigger] v@[i as int].next.is_none()
            && (v@[i as int].value.is_none() ==> v@[i as int].generation==u64::MAX)) by {
            if i!=id {
                if chain.contains(i) {
                    let j=choose|j:int| 0<=j<chain.len() && chain[j]==i;
                    assert(j>0);
                    assert(rest[j-1]==i);
                }
                assert(before[i as int].next.is_none());
            }
        }
    }
    (id,g)
}
}

verus! {
spec fn recycle(chain:Seq<usize>,id:usize,g:u64)->Seq<usize> {
    if g==u64::MAX {chain} else {seq![id]+chain}
}
spec fn expired<T>(v:Seq<Cell<T>>,chain:Seq<usize>,id:usize,g:u64)->bool {
    &&& id<v.len()
    &&& (g<v[id as int].generation || (v[id as int].generation==u64::MAX
        && !chain.contains(id) && v[id as int].value.is_none()))
}
fn retire<T>(v:&mut [Cell<T>],id:usize,free:&mut Option<usize>,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
    ->(out:Option<T>)
    requires state(old(v)@,*old(free),chain,live),live.contains(id),
    ensures
        state(final(v)@,*final(free),recycle(chain,id,old(v)@[id as int].generation),live.remove(id)),
        live.remove(id).len()+1==live.len(),
        forall|i:usize,g:u64| #[trigger] expired(old(v)@,chain,i,g) ==>
            expired(final(v)@,recycle(chain,id,old(v)@[id as int].generation),i,g),
        out==old(v)@[id as int].value,out.is_some(),
        expired(final(v)@,recycle(chain,id,old(v)@[id as int].generation),
            id,old(v)@[id as int].generation),
        old(v).len()==final(v).len(),
        forall|i:int| 0<=i<old(v).len() && i!=id ==> #[trigger] final(v)@[i]==old(v)@[i],
{
    let ghost before=v@;
    let ghost g=before[id as int].generation;
    proof {
        if chain.contains(id) {in_chain(before,*free,chain,live,id);}
        assert(before[id as int].next.is_none());
    }
    let result=retire_cell(&mut v[id],id,free);
    proof {
        let after=recycle(chain,id,g);
        assert(after.no_duplicates());
        assert forall|i:usize,t:u64| #[trigger] expired(before,chain,i,t) implies
            expired(v@,after,i,t) by {
            if i!=id && after.contains(i) && g<u64::MAX {
                let j=choose|j:int| 0<=j<after.len() && after[j]==i;
                assert(j>0 && chain[j-1]==i);
            }
        }
        assert forall|j:int| 0<=j<after.len() implies #[trigger] linked_cell(v@,after,j) by {
            if g==u64::MAX || j>0 {
                let a=if g==u64::MAX {j} else {j-1};
                assert(linked_cell(before,chain,a));
                assert(chain[a]==after[j] && chain[a]!=id);
            }
        }
        assert forall|i:usize| #[trigger] live.remove(id).contains(i) ==
            (i<v.len() && v@[i as int].value.is_some()) by {
            assert(live.contains(i)==(i<before.len() && before[i as int].value.is_some()));
        }
        assert forall|i:usize| i<v.len() && !after.contains(i) implies (
            #[trigger] v@[i as int].next.is_none()
            && (v@[i as int].value.is_none() ==> v@[i as int].generation==u64::MAX)) by {
            if i==id && g<u64::MAX { assert(after[0]==id); }
            if i!=id {
                if chain.contains(i) {
                    let a=choose|a:int| 0<=a<chain.len() && chain[a]==i;
                    assert(after[a+1]==i);
                }
                assert(before[i as int].next.is_none());
            }
        }
    }
    result
}
}

verus! {
fn reject_expired<T>(v:&[Cell<T>],id:usize,g:u64,Ghost(chain):Ghost<Seq<usize>>)
    requires expired(v@,chain,id,g),
{
    let slot=&v[id];
    if matches_generation(g,slot.generation) {
        assert(slot.value.is_none());
    }
}
}
