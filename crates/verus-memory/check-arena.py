"""Run the public Arena wrappers against the checked slot transitions."""
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent


def project(text, exact):
    # Keep the production bodies. The two proof adapters add the ghost
    # free chain and live set and verify the original slot operations.
    new = exact(text, "new", """
        let id = claim_identifier(&NEXT_ARENA).expect("arena identifiers exhausted");
        Self { id, slots: Vec::new(), free: None, len: 0, }
    """)
    values = exact(text, "values", "self.slots.iter().filter_map(|slot| slot.value.as_ref())")
    length = exact(text, "len", "self.len")
    empty = exact(text, "is_empty", "self.len == 0")
    index = exact(text, "index", """
        locate(&self.slots, self.id, key.arena, key.index, key.generation)
    """)
    lookup = exact(text, "get", "self.slots[self.index(key)?].value.as_ref()")
    mutable = exact(text, "get_mut", """
        let index = self.index(key)?;
        self.slots[index].value.as_mut()
    """)
    add = exact(text, "insert", """
        let (index, generation) = allocate_cell(&mut self.slots, &mut self.free, value);
        self.len += 1;
        Key { arena: self.id, index, generation, }
    """)
    take = exact(text, "remove", """
        let index = self.index(key)?;
        let old = retire_cell(&mut self.slots[index], index, &mut self.free);
        self.len -= 1;
        old
    """)

    def substitute(source, before, after):
        if source.count(before) != 1:
            raise ValueError(f"review Arena binding {before}")
        return source.replace(before, after)

    # Expose the native exhaustion panic as an explicit no-constructor exit.
    new = substitute(new, 'let id = claim_identifier(&NEXT_ARENA).expect("arena identifiers exhausted");',
                     'let Some(id)=claim_identifier(counter,Tracked(&mut *permit),cuts) else {return None;};')
    new = substitute(new, 'Self {', 'Some(Self {') + ')'
    values = substitute(values, "self.slots.iter()", "source")
    values = substitute(values, "|slot| slot.value.as_ref()", """|slot:&'a Cell<T>|->(out:Option<&'a T>)
            ensures out.is_some()==slot.value.is_some(),
                out.is_some() ==> Some(*out.unwrap())==slot.value,
        { slot.value.as_ref() }""")
    index = substitute(index, "&self.slots", "self.slots.as_slice()")
    lookup = substitute(lookup, "self.index(key)?", "index")
    guard = "let Some(index)=self.index(key) else { return None; };"
    mutable = substitute(mutable, "let index = self.index(key)?;", guard)
    mutable = substitute(mutable, "self.slots[index]",
                         "vstd::std_specs::vec::vec_index_mut(&mut self.slots,index)")
    take = substitute(take, "let index = self.index(key)?;", guard)
    take = substitute(take, "retire_cell(&mut self.slots[index], index, &mut self.free)",
                      "retire(self.slots.as_mut_slice(),index,&mut self.free,Ghost(chain),Ghost(live))")
    add = substitute(add, "allocate_cell(&mut self.slots, &mut self.free, value)",
                     "insert(&mut self.slots,&mut self.free,value,Ghost(chain),Ghost(live))")
    # Register this transitive input with the CI script dependency tracer.
    root = HERE / "proofs/arena_key.rs"
    root.read_text()
    return (f'include!("{root}");\n' + CONTRACTS
            .replace("VALUES_BODY", values)
            .replace("NEW_BODY", new).replace("MUTABLE_BODY", mutable)
            .replace("LENGTH_BODY", length).replace("EMPTY_BODY", empty)
            .replace("INDEX_BODY", index).replace("GET_BODY", guard + "\n" + lookup)
            .replace("INSERT_BODY", add).replace("REMOVE_BODY", take))


CONTRACTS = """
verus! {
#[derive(Clone,Copy)]
struct Key { arena:usize,index:usize,generation:u64 }
struct Arena<T> { id:usize,slots:Vec<Cell<T>>,free:Option<usize>,len:usize }

spec fn consistent<T>(a:&Arena<T>,chain:Seq<usize>,live:Set<usize>)->bool {
    state(a.slots@,a.free,chain,live) && a.len==live.len()
}

spec fn valid_key<T>(a:&Arena<T>,key:Key)->bool {
    &&& key.arena==a.id && key.index<a.slots.len()
    &&& a.slots@[key.index as int].generation==key.generation
    &&& a.slots@[key.index as int].value.is_some()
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


spec fn occupied_before<T>(cells:Seq<Cell<T>>,n:int)->nat
    decreases n,
{
    if n<=0 || n>cells.len() {0} else {
        occupied_before(cells,n-1)+if cells[n-1].value.is_some() {1nat} else {0nat}
    }
}

proof fn kept_position<X>(s:Seq<X>,keep:Seq<bool>,j:int)
    requires 0<=j<s.len()<=keep.len(),keep[j],
    ensures s[..j].filter_index(|i:int|keep[i]).len()<s.filter_index(|i:int|keep[i]).len(),
    decreases s.len(),
{
    reveal(Seq::filter_index);
    if j==s.len()-1 {
        assert(s.drop_last()==s[..j]);
    } else {
        kept_position(s.drop_last(),keep,j);
        assert(s.drop_last()[..j] =~= s[..j]);
    }
}

proof fn live_position<X,T>(s:Seq<X>,cells:Seq<Cell<T>>,keep:Seq<bool>,n:int)
    requires 0<=n<=s.len(),s.len()==cells.len(),keep.len()==s.len(),
        forall|i:int| 0<=i<n ==> #[trigger] keep[i]==cells[i].value.is_some(),
    ensures s[..n].filter_index(|i:int|keep[i]).len()==occupied_before(cells,n),
    decreases n,
{
    reveal(Seq::filter_index);
    if n>0 {
        live_position(s,cells,keep,n-1);
        assert(keep[n-1]==cells[n-1].value.is_some());
        assert(s[..n].drop_last() =~= s[..n-1]);
    }
}

proof fn count_live<T>(cells:Seq<Cell<T>>,n:int,live:Set<usize>)
    requires 0<=n<=cells.len()<=usize::MAX,
        forall|i:usize| #[trigger] live.contains(i)==(i<n && cells[i as int].value.is_some()),
    ensures live.len()==occupied_before(cells,n),
    decreases n,
{
    if n==0 {
        assert(live =~= Set::<usize>::empty());
    } else {
        let last=(n-1) as usize;
        assert forall|i:usize| #[trigger] live.remove(last).contains(i)==
            (i<n-1 && cells[i as int].value.is_some()) by {
            assert(live.contains(i)==(i<n && cells[i as int].value.is_some()));
        }
        count_live(cells,n-1,live.remove(last));
        assert(live.contains(last)==cells[n-1].value.is_some());
        if !live.contains(last) {assert(live.remove(last) =~= live);}
    }
}

impl<T> Arena<T> {
    fn create(counter:&PAtomicUsize,Tracked(permit):Tracked<&mut PermissionUsize>,
        cuts:&Vec<usize>)->(out:Option<Self>)
        requires counter.id()==old(permit).id(),
        ensures counter.id()==final(permit).id(),
            match out {
                None=>final(permit).value()==usize::MAX,
                Some(a)=>consistent(&a,Seq::empty(),Set::empty()) && a.free.is_none() &&
                    a.slots.len()==0 && a.len==0 && old(permit).value()<=a.id<usize::MAX &&
                    final(permit).value()==a.id+1,
            },
    {
        proof {empty::<T>();}
        NEW_BODY
    }
    #[verifier::spinoff_prover]
    fn collect_values<'a>(&'a self)->(out:Vec<&'a T>)
        ensures out.len()<=self.slots.len(),
            out.len()==occupied_before(self.slots@,self.slots.len() as int),
            forall|j:int| 0<=j<self.slots.len() && (#[trigger] self.slots@[j]).value.is_some() ==>
                occupied_before(self.slots@,j)<out.len() &&
                Some(*out@[occupied_before(self.slots@,j) as int])==self.slots@[j].value,
            forall|k:int| #![trigger out@[k]] 0<=k<out.len() ==> exists|j:int| #![trigger self.slots@[j]] 0<=j<self.slots.len() &&
                self.slots@[j].value==Some(*out@[k]),
    {
        use vstd::std_specs::iter::{IteratorSpec,filter_map_keep};
        broadcast use vstd::std_specs::iter::group_iter_axioms;
        let source=self.slots.as_slice().iter();
        let selected=VALUES_BODY;
        let result:Vec<&'a T>=selected.collect();
        proof {
            let keep=filter_map_keep(selected);
            assert(keep.len()==self.slots.len());
            assert forall|j:int| #![trigger keep[j]] 0<=j<self.slots.len() && !keep[j] implies
                self.slots@[j].value.is_none() by {
                assert(!keep[j]);
            }
            let input=IteratorSpec::remaining(&source);
            assert(input.len()==self.slots.len());
            assert(result.len()==input.filter_index(|i:int|keep[i]).len());
            assert forall|j:int| 0<=j<input.len() && (#[trigger] keep[j]) implies {
                let k=input[..j].filter_index(|i:int|keep[i]).len() as int;
                k<result.len() && self.slots@[j].value==Some(*result@[k])
            } by {
                kept_position(input,keep,j);
                let k=input[..j].filter_index(|i:int|keep[i]).len() as int;
                assert(IteratorSpec::produces(&selected)[k]);
                assert(IteratorSpec::remaining(&selected)[k]==result@[k]);
                assert(*input[j]==self.slots@[j]);
            }
            assert forall|j:int| 0<=j<input.len() implies
                #[trigger] keep[j]==self.slots@[j].value.is_some() by {}
            live_position(input,self.slots@,keep,input.len() as int);
            assert(input[..input.len() as int] =~= input);
            assert forall|j:int| 0<=j<self.slots.len() && (#[trigger] self.slots@[j]).value.is_some() implies
                occupied_before(self.slots@,j)<result.len() &&
                Some(*result@[occupied_before(self.slots@,j) as int])==self.slots@[j].value by {
                assert(keep[j]);
                live_position(input,self.slots@,keep,j);
            }
            assert forall|k:int| #![trigger result@[k]] 0<=k<result.len() implies exists|j:int| #![trigger self.slots@[j]] 0<=j<self.slots.len() &&
                self.slots@[j].value==Some(*result@[k]) by {
                assert(IteratorSpec::produces(&selected)[k]);
                assert(IteratorSpec::remaining(&selected)[k]==result@[k]);
            }
        }
        result
    }
    fn listed(&self,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)->(out:Vec<&T>)
        requires consistent(self,chain,live),
        ensures out.len()==self.len,
    {
        proof {count_live(self.slots@,self.slots.len() as int,live);}
        self.collect_values()
    }
    fn len(&self)->(out:usize) ensures out==self.len,
    {LENGTH_BODY}
    fn is_empty(&self)->(out:bool) ensures out==(self.len==0),
    {EMPTY_BODY}
    fn index(&self,key:Key)->(out:Option<usize>)
        ensures out==if valid_key(self,key) {Some(key.index)} else {None},
    {INDEX_BODY}
    fn get(&self,key:Key)->(out:Option<&T>)
        ensures out.is_some()==valid_key(self,key),
            out.is_some() ==> Some(*out.unwrap())==self.slots@[key.index as int].value,
    {GET_BODY}
    fn get_mut(&mut self,key:Key)->(out:Option<&mut T>)
        ensures out.is_some()==valid_key(old(self),key),
            final(self).id==old(self).id,final(self).len==old(self).len,final(self).free==old(self).free,
            if out.is_some() {
                &&& Some(*out.unwrap())==old(self).slots@[key.index as int].value
                &&& final(self).slots@==old(self).slots@.update(key.index as int,Cell{
                    generation:key.generation,next:old(self).slots@[key.index as int].next,
                    value:Some(*final(out.unwrap()))})
            } else {*final(self)==*old(self)},
    {MUTABLE_BODY}
    fn insert(&mut self,value:T,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
        ->(out:Key)
        requires consistent(old(self),chain,live),old(self).free.is_none() ==> old(self).slots.len()<usize::MAX,
        ensures consistent(final(self),tail(chain),live.insert(out.index)),final(self).id==old(self).id,
            final(self).len==old(self).len+1,valid_key(final(self),out),!live.contains(out.index),
            final(self).slots@[out.index as int].value==Some(value),
            old(self).free.is_none() ==> out.index==old(self).slots.len() && out.generation==0,
            old(self).free.is_some() ==> out.index==old(self).free.unwrap() &&
                out.generation==old(self).slots@[out.index as int].generation,
            forall|i:usize,g:u64| #[trigger] expired(old(self).slots@,chain,i,g) ==>
                expired(final(self).slots@,tail(chain),i,g),
    {
        proof {has_space(self,chain,live);}
        INSERT_BODY
    }
    fn remove(&mut self,key:Key,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
        ->(out:Option<T>)
        requires consistent(old(self),chain,live),
        ensures final(self).id==old(self).id,
            if valid_key(old(self),key) {
                &&& out.is_some() && out==old(self).slots@[key.index as int].value
                &&& consistent(final(self),recycle(chain,key.index,key.generation),live.remove(key.index))
                &&& expired(final(self).slots@,recycle(chain,key.index,key.generation),key.index,key.generation)
                &&& final(self).len+1==old(self).len
                &&& forall|i:usize,g:u64| #[trigger] expired(old(self).slots@,chain,i,g) ==>
                    expired(final(self).slots@,recycle(chain,key.index,key.generation),i,g)
            } else {out.is_none() && *final(self)==*old(self)},
    {
        proof {
            if valid_key(self,key) {assert(live.contains(key.index));}
        }
        REMOVE_BODY
    }
}


}
include!("SLOT_FRAME");
verus! {
#[verifier::spinoff_prover]
fn replace_in_place<T>(a:&mut Arena<T>,key:Key,new:T,Ghost(chain):Ghost<Seq<usize>>,
    Ghost(live):Ghost<Set<usize>>)->(out:Result<T,T>)
    requires consistent(old(a),chain,live),
    ensures consistent(final(a),chain,live),final(a).id==old(a).id,
        forall|i:usize,g:u64| #[trigger] expired(old(a).slots@,chain,i,g) ==>
            expired(final(a).slots@,chain,i,g),
        if valid_key(old(a),key) {
            &&& valid_key(final(a),key) && out.is_ok()
            &&& out==Ok(old(a).slots@[key.index as int].value.unwrap())
            &&& final(a).slots@[key.index as int].value==Some(new)
        } else {out==Err(new) && *final(a)==*old(a)},
{
    let Some(cell)=a.get_mut(key) else {return Err(new);};
    let mut prior=new;
    std::mem::swap(cell,&mut prior);
    proof {
        assert(live.contains(key.index));
        value_frame(old(a).slots@,a.slots@,a.free,chain,live,key.index);
    }
    Ok(prior)
}

#[verifier::spinoff_prover]
fn recycle_first<T>(a:&mut Arena<T>,foreign:usize,x:T,y:T)->(out:(T,Key))
    requires consistent(old(a),Seq::empty(),Set::empty()),old(a).slots.len()==0,
        old(a).id!=foreign,
    ensures out.0==x,valid_key(final(a),out.1),out.1.index==0,out.1.generation>0,
        final(a).slots@[0].value==Some(y),final(a).len==1,final(a).id==old(a).id,
        consistent(final(a),Seq::empty(),Set::<usize>::empty().insert(0usize)),
        expired(final(a).slots@,Seq::empty(),0,0),
{
    let ghost empty=Seq::<usize>::empty();
    let ghost vacant=Set::<usize>::empty();
    let first=a.insert(x,Ghost(empty),Ghost(vacant));
    let ghost full=vacant.insert(first.index);
    let wrong=Key{arena:foreign,index:first.index,generation:first.generation};
    assert(first.index==0 && first.generation==0);
    let denied=a.remove(wrong,Ghost(empty),Ghost(full));
    assert(denied.is_none());
    let removed=a.remove(first,Ghost(empty),Ghost(full)).unwrap();
    let ghost after=recycle(empty,first.index,first.generation);
    assert(after.len()==1 && after[0]==0);
    assert(a.free==Some(0usize));
    assert(full.remove(first.index) =~= vacant);
    let next=a.insert(y,Ghost(after),Ghost(vacant));
    assert(expired(a.slots@,tail(after),first.index,first.generation));
    assert(tail(after) =~= empty);
    assert(!valid_key(a,first));
    let stale=a.get(first);
    assert(stale.is_none());
    let current=a.get(next).unwrap();
    assert(*current==y);
    (removed,next)
}

#[verifier::spinoff_prover]
fn paired_arenas<T>(counter:&PAtomicUsize,Tracked(p):Tracked<&mut PermissionUsize>,
    left:&Vec<usize>,right:&Vec<usize>,x:T,y:T,z:T)->(out:(T,T,T))
    requires old(p).id()==counter.id(),
    ensures out==(x,y,z),final(p).id()==counter.id(),old(p).value()<=final(p).value(),
{
    let Some(mut a)=Arena::<T>::create(counter,Tracked(&mut *p),left) else {return (x,y,z);};
    let Some(mut b)=Arena::<T>::create(counter,Tracked(&mut *p),right) else {return (x,y,z);};
    assert(a.id<b.id);
    let ghost empty=Seq::<usize>::empty();
    let ghost vacant=Set::<usize>::empty();
    let ghost live=vacant.insert(0usize);
    let (removed,current)=recycle_first(&mut a,b.id,x,y);
    let other=b.insert(z,Ghost(empty),Ghost(vacant));
    assert(other.index==0);
    let payload=b.remove(other,Ghost(empty),Ghost(live)).unwrap();
    let Err(refused)=replace_in_place(&mut a,other,payload,Ghost(empty),Ghost(live)) else {
        assert(false);unreachable!()
    };
    let Ok(displaced)=replace_in_place(&mut a,current,refused,Ghost(empty),Ghost(live)) else {
        assert(false);unreachable!()
    };
    assert(expired(a.slots@,empty,0,0));
    let stale=Key{arena:a.id,index:0,generation:0};
    let denied=a.get(stale);
    assert(denied.is_none());
    let entries=a.collect_values();
    assert(occupied_before(a.slots@,0)==0);
    assert(a.slots@[0].value.is_some());
    assert(entries.len()>0);
    let listed=entries[0];
    assert(*listed==z);
    let last=a.remove(current,Ghost(empty),Ghost(live)).unwrap();
    let clear_a=a.is_empty();
    let clear_b=b.is_empty();
    assert(clear_a && clear_b);
    (removed,displaced,last)
}
}
"""



def project_retire(exact):
    native = (HERE / "src/slab.rs").read_text()
    body = exact(native, "retire", """
        let mut arena=self.0.lock().unwrap();
        let Some(entry)=arena.get_mut(key) else {return false;};
        if !retire_once(&mut entry.retired) {return false;}
        if let Some(removed)=group_remove!(entry.node.release(key),arena) {
            drop(arena);
            drop(removed);
        }
        true
    """)

    def bind(site, projected):
        nonlocal body
        if body.count(site) != 1:
            raise ValueError(f"review ConcurrentSlab::retire binding {site}")
        body = body.replace(site, projected)

    bind("let mut arena = self.0.lock().unwrap();", """
        let arena=&mut *table;
        let ghost mut unlocked=false;
    """)
    bind("if !retire_once(&mut entry.retired) {", """
        if !retire_once(&mut entry.retired) {
            proof {assert(arena.slots@ =~= old(table).slots@);}
    """)
    bind("group_remove!(entry.node.release(key), arena)", """
        group_remove!(@steps verus_exec_expr!({
            let counter=&entry.node;
            let right=admission.take().unwrap();
            let seen=counter.load(Tracked(&g.count));
            assert(seen>0);
            let answer=release_group(counter,Tracked(&mut *g),seen,right,
                (key.arena,key.index,key.generation)).unwrap();
            proof {
                assert(active.contains(key.index));
                value_frame(old(table).slots@,arena.slots@,arena.free,chain,active,key.index);
            }
            answer
        }),winner,verus_exec_expr!({
            assert(winner==(key.arena,key.index,key.generation));
            arena.remove(Key{arena:winner.0,index:winner.1,generation:winner.2},
                Ghost(chain),Ghost(active))
        }))
    """)
    bind("drop(arena);", "proof {unlocked=true;}")
    bind("drop(removed);", "proof {assert(unlocked);} *sink=removed;")
    spec = (HERE / "proofs/support/retire_method.rs").read_text()
    if spec.count("NATIVE_RETIRE_BODY") != 1:
        raise ValueError("review ConcurrentSlab::retire projection")
    return spec.replace("NATIVE_RETIRE_BODY", body)



def project_claim_drop(exact):
    native = (HERE / "src/slab.rs").read_text()
    body = exact(native, "drop", """
        let right=self.node.release(self.key);
        let retired=group_remove!(right,self.arena.borrow().lock().unwrap());
        if let Some(removed)=retired {
            debug_assert!(removed.is_some());
            drop(removed);
        }
    """)
    for site, implementation in (
        ("self.node.release(self.key)", """
            lease_group(counter,Tracked(&mut *g),ticket,(key.arena,key.index,key.generation),None)
        """),
        ("group_remove!(right, self.arena.borrow().lock().unwrap())", """
            group_remove!(@steps right,winner,verus_exec_expr!({
                assert(winner==(key.arena,key.index,key.generation));
                proof {locked=true;}
                let entry=arena.remove(Key{arena:winner.0,index:winner.1,generation:winner.2},
                    Ghost(chain),Ghost(active));
                proof {locked=false;}
                entry
            }))
        """),
        ("debug_assert!(removed.is_some());", "assert(removed.is_some());"),
        ("drop(removed);", """
            assert(!locked);
            let detached=removed.unwrap();
            assert(detached.retired);
            return Some(detached.node);
        """),
    ):
        if body.count(site) != 1:
            raise ValueError(f"review Claim::drop binding {site}")
        body = body.replace(site, implementation)
    spec = (HERE / "proofs/support/claim_drop.rs").read_text()
    if spec.count("NATIVE_CLAIM_DROP") != 1:
        raise ValueError("review Claim::drop projection")
    return spec.replace("NATIVE_CLAIM_DROP", body)



def project_claim(exact):
    native = (HERE / "src/slab.rs").read_text()
    body = exact(native, "claim<'a, A: Borrow<Shared<T>>>", """
        let arena=self.0.lock().unwrap();
        let entry=arena.get(key)?;
        group_claim!(entry,hold(&self.0),key)
    """)
    for site, implementation in (
        ("self.0.lock().unwrap()", "table"),
        ("let entry = arena.get(key)?;", "let Some(entry)=arena.get(key) else {return None;};"),
        ("group_claim!(entry, hold(&self.0), key)", """
            group_claim!(@steps entry.retired,
                header=verus_exec_expr!({
                    proof {entry.node.ownership.borrow().agree(&pool.credit);}
                    entry.node.deref()
                }),
                peer=verus_exec_expr!(entry.node.clone_once(Tracked(&mut *pool)).unwrap()),
                right=verus_exec_expr!({
                    let n=header.0.load(Tracked(&g.count));
                    claim_group(&header.0,Tracked(&mut *g),n).unwrap().unwrap()
                }),
                (peer,right)
            )
        """),
    ):
        if body.count(site) != 1:
            raise ValueError(f"review claim binding {site}")
        body = body.replace(site, implementation)
    return body


def projection(owner, exact):
    text = (HERE / "src/storage.rs").read_text()
    frame = HERE / "proofs/support/slot_frame.rs"
    frame.read_text()  # Track this generated include in the proof cache.
    source = project(text, exact).replace("SLOT_FRAME", str(frame))
    slab = HERE / "proofs/slab.rs"
    slab.read_text()
    resident = (HERE / "proofs/support/arena_retire.rs").read_text()
    combined = source.replace("arena_key.rs", "slab.rs", 1) + resident + project_retire(exact) + project_claim_drop(exact)
    # Keep the actual counted method projection in its own lexical scope.
    cut = "fn release_locked<T>"
    if owner.count(cut) != 1:
        raise ValueError("review projected Counted method boundary")
    physical = (HERE / "proofs/support/arena_owner.rs").read_text()
    if physical.count("NATIVE_SCOPED_CLAIM") != 1:
        raise ValueError("review scoped claim projection")
    physical = physical.replace("NATIVE_SCOPED_CLAIM", project_claim(exact))
    history = f'include!("{HERE}/proofs/support/owner_history.rs");\n'
    combined += "\nmod resident_owner {\n" + owner.split(cut, 1)[0] + "}\n" + history + physical + "}\n"
    return source, combined


def verify(directory, verifier, owner, exact):
    source, combined = projection(owner, exact)
    target = Path(directory) / "arena_projection.rs"
    command = [verifier, str(target)]
    target.write_text(combined)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    cases = (
        ("free: None,", "free: Some(0usize),"),
        ("arena: self.id,", "arena: 0,"),
        ("key.arena, key.index,", "self.id, key.index,"),
        ("self.slots[index].value.as_ref()", "self.slots[0].value.as_ref()"),
        ("vec_index_mut(&mut self.slots,index)", "vec_index_mut(&mut self.slots,0usize)"),
        ("{ slot.value.as_ref() }", "{ None }"),
        ("self.len -= 1;", "self.len -= 0;"),
    )
    for before, after in cases:
        if source.count(before) != 1:
            raise ValueError(f"review Arena mutation {before}")
        target.write_text(source.replace(before, after))
        result = subprocess.run(command, cwd=HERE.parents[1], text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        expected = ("unable to prove post-condition of closure" if before == "{ slot.value.as_ref() }"
                    else "postcondition not satisfied")
        if (not result.returncode or expected not in result.stdout or
                "arena_projection.rs" not in result.stdout or "verification results::" not in result.stdout):
            raise RuntimeError(f"unexpected Arena result for {before}: {result.stdout}")
    admission = "group_claim!(@steps item.retired,"
    if combined.count(admission) != 1:
        raise ValueError("review retired resident claim")
    target.write_text(combined.replace(admission, "group_claim!(@steps false,"))
    mutant = subprocess.run([*command, "--verify-root", "--verify-function", "through_public_arena"],
                            cwd=HERE.parents[1], text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT)
    if (not mutant.returncode or "assertion failed" not in mutant.stdout or
            "assert(denied.is_none())" not in mutant.stdout):
        raise RuntimeError(f"unexpected retired resident claim: {mutant.stdout}")
    unlock = "proof {unlocked=true;}"
    if combined.count(unlock) != 1:
        raise ValueError("review public retirement unlock")
    target.write_text(combined.replace(unlock, "proof {unlocked=false;}"))
    mutant = subprocess.run([*command, "--verify-root", "--verify-function", "retire_method"],
                            cwd=HERE.parents[1], text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT)
    if (not mutant.returncode or "assertion failed" not in mutant.stdout or
            "assert(unlocked)" not in mutant.stdout):
        raise RuntimeError(f"unexpected retirement under lock: {mutant.stdout}")
    release_guard = "proof {locked=false;}"
    if combined.count(release_guard) != 1:
        raise ValueError("review last-claim guard release")
    target.write_text(combined.replace(release_guard, "proof {locked=true;}"))
    mutant = subprocess.run([*command, "--verify-root", "--verify-function", "drop_claim"],
                            cwd=HERE.parents[1], text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT)
    if (not mutant.returncode or "assertion failed" not in mutant.stdout or
            "assert(!locked)" not in mutant.stdout):
        raise RuntimeError(f"unexpected claim guard result: {mutant.stdout}")
    controls = (
        ("retire_node",
         "let Tracked(rest)=detached.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();",
         "let tracked rest=pool;", "assert(rest.count.value()==1)"),
        ("retire_node",
         "let Tracked(slot_only)=lease.release(Tracked(pool),|_:ResidentNode<T>| ()).unwrap_err();",
         "let tracked slot_only=pool;", "assert(slot_only.count.value()==1)"),
        ("retire_node",
         "let miss:Result<usize,usize>=Err(actual);",
         "let miss:Result<usize,usize>=Err(seen);", "assert(pending.is_none() && seen==2)"),
        ("competing_claim",
         "let trial=refresh_word!(seen,miss);",
         "let mut stale=seen; let trial=refresh_word!(stale,miss);", "assert(trial.is_none() && seen==1)"),
        ("carry_table",
         "let rest=root.release(Tracked(roots),|_:Table<T>| ()).unwrap_err();",
         "let rest:Tracked<Pool<Table<T>>> = Tracked(roots);", "assert(rest@.count.value()==1)"),
        ("retire_node",
         "carry_table(state,(key,lease,ticket),trace)",
         "carry_table(state,(Key{arena:key.arena,index:key.index,generation:!key.generation},lease,ticket),trace)",
         "assert(held==key)"),
    )
    for function, before, after, expected in controls:
        if combined.count(before) != 1:
            raise ValueError(f"review {function} mutation {before}")
        target.write_text(combined.replace(before, after))
        mutant = subprocess.run([*command, "--verify-only-module", "resident_owner",
                                 "--verify-function", function], cwd=HERE.parents[1], text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (not mutant.returncode or "assertion failed" not in mutant.stdout or
                expected not in mutant.stdout or "verification results::" not in mutant.stdout):
            raise RuntimeError(f"unexpected {function} result for {before}: {mutant.stdout}")
    print(f"Arena projection matched. {len(cases)} wrapper mutations, retained locks, reopened claim "
          f"and {len(controls)} physical owner mutations rejected.")
