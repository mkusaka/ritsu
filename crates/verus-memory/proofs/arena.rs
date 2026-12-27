include!("storage.rs");
include!("../src/arena_steps.rs");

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
spec fn allocation_effect<T>(before:Seq<Cell<T>>,after:Seq<Cell<T>>,
    head:Option<usize>,remaining:Option<usize>,x:T,out:(usize,u64))->bool {
    match head {
        Some(i)=>out==(i,before[i as int].generation) && remaining==before[i as int].next
            && after==before.update(i as int,Cell{generation:out.1,value:Some(x),next:None}),
        None=>out==(before.len() as usize,0u64) && remaining.is_none()
            && after==before.push(Cell{generation:0,value:Some(x),next:None}),
    }
}

proof fn allocation_refines<T>(before:Seq<Cell<T>>,after:Seq<Cell<T>>,
    head:Option<usize>,remaining:Option<usize>,x:T,out:(usize,u64),chain:Seq<usize>,live:Set<usize>)
    requires state(before,head,chain,live),before.len()<=usize::MAX,
        allocation_effect(before,after,head,remaining,x,out),
    ensures state(after,remaining,tail(chain),live.insert(out.0)),
        before.len()<=after.len()<=before.len()+1,
        head.is_none() ==> out.0==before.len() && out.1==0,
        head.is_some() ==> out.0==head.unwrap() && out.1==before[out.0 as int].generation,
        forall|i:usize,g:u64| #[trigger] expired(before,chain,i,g) ==>
            expired(after,tail(chain),i,g),
        !live.contains(out.0),live.insert(out.0).len()==live.len()+1,
        out.0<after.len(),after[out.0 as int].value==Some(x),
        after[out.0 as int].generation==out.1,
        forall|i:int|0<=i<before.len() && i!=out.0 ==> #[trigger] after[i]==before[i],
{
    let id=out.0;
    let rest=tail(chain);
    if chain.len()>0 {
        assert(linked_cell(before,chain,0));
        assert(id==chain[0]);
        assert(rest.no_duplicates());
        assert(!rest.contains(id));
        assert forall|j:int| 0<=j<rest.len() implies #[trigger] linked_cell(after,rest,j) by {
            assert(linked_cell(before,chain,j+1));
            assert(rest[j]==chain[j+1] && rest[j]!=id);
        }
    }
    assert forall|i:usize,t:u64| #[trigger] expired(before,chain,i,t) implies
        expired(after,rest,i,t) by {
        if i==id {
            assert(chain[0]==i);
            assert(chain.contains(i));
        } else if rest.contains(i) {
            let j=choose|j:int| 0<=j<rest.len() && rest[j]==i;
            assert(chain[j+1]==i);
        }
    }
    assert forall|i:usize| #[trigger] live.insert(id).contains(i) ==
        (i<after.len() && after[i as int].value.is_some()) by {
        assert(live.contains(i)==(i<before.len() && before[i as int].value.is_some()));
    }
    assert forall|i:usize| i<after.len() && !rest.contains(i) implies (
        #[trigger] after[i as int].next.is_none()
        && (after[i as int].value.is_none() ==> after[i as int].generation==u64::MAX)) by {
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
        allocation_refines(before,v@,*old(free),*free,x,(id,g),chain,live);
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
spec fn retirement_effect<T>(before:Seq<Cell<T>>,cells:Seq<Cell<T>>,
    head:Option<usize>,remaining:Option<usize>,id:usize,out:Option<T>)->bool {
    let g=before[id as int].generation;
    &&& out==before[id as int].value
    &&& if g==u64::MAX {
        &&& remaining==head
        &&& cells==before.update(id as int,Cell{generation:g,next:None,value:None})
    } else {
        &&& remaining==Some(id)
        &&& cells==before.update(id as int,Cell{generation:(g+1) as u64,next:head,value:None})
    }
}

proof fn retirement_refines<T>(before:Seq<Cell<T>>,cells:Seq<Cell<T>>,
    head:Option<usize>,remaining:Option<usize>,id:usize,out:Option<T>,chain:Seq<usize>,live:Set<usize>)
    requires state(before,head,chain,live),live.contains(id),
        retirement_effect(before,cells,head,remaining,id,out),
    ensures
        state(cells,remaining,recycle(chain,id,before[id as int].generation),live.remove(id)),
        live.remove(id).len()+1==live.len(),
        forall|i:usize,g:u64| #[trigger] expired(before,chain,i,g) ==>
            expired(cells,recycle(chain,id,before[id as int].generation),i,g),
        out==before[id as int].value,out.is_some(),
        expired(cells,recycle(chain,id,before[id as int].generation),
            id,before[id as int].generation),
        before.len()==cells.len(),
        forall|i:int| 0<=i<before.len() && i!=id ==> #[trigger] cells[i]==before[i],
{
    let g=before[id as int].generation;
    if chain.contains(id) {in_chain(before,head,chain,live,id);}
    let after=recycle(chain,id,g);
    assert(after.no_duplicates());
    assert forall|i:usize,t:u64| #[trigger] expired(before,chain,i,t) implies
        expired(cells,after,i,t) by {
        if i!=id && after.contains(i) && g<u64::MAX {
            let j=choose|j:int| 0<=j<after.len() && after[j]==i;
            assert(j>0 && chain[j-1]==i);
        }
    }
    assert forall|j:int| 0<=j<after.len() implies #[trigger] linked_cell(cells,after,j) by {
        if g==u64::MAX || j>0 {
            let a=if g==u64::MAX {j} else {j-1};
            assert(linked_cell(before,chain,a));
            assert(chain[a]==after[j] && chain[a]!=id);
        }
    }
    assert forall|i:usize| #[trigger] live.remove(id).contains(i) ==
        (i<cells.len() && cells[i as int].value.is_some()) by {
        assert(live.contains(i)==(i<before.len() && before[i as int].value.is_some()));
    }
    assert forall|i:usize| i<cells.len() && !after.contains(i) implies (
        #[trigger] cells[i as int].next.is_none()
        && (cells[i as int].value.is_none() ==> cells[i as int].generation==u64::MAX)) by {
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
    proof {
        if chain.contains(id) {in_chain(before,*free,chain,live,id);}
        assert(before[id as int].next.is_none());
    }
    let result=retire_cell(&mut v[id],id,free);
    proof {
        retirement_refines(before,v@,*old(free),*free,id,result,chain,live);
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
