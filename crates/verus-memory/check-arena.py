"""Run the public Arena wrappers against the checked slot transitions."""
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent


def project(text, exact):
    # Keep the production bodies. The two proof adapters add the ghost
    # free chain and live set and verify the original slot operations.
    length = exact(text, "len", "self.len")
    empty = exact(text, "is_empty", "self.len == 0")
    index = exact(text, "index", """
        locate(&self.slots, self.id, key.arena, key.index, key.generation)
    """)
    lookup = exact(text, "get", "self.slots[self.index(key)?].value.as_ref()")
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

    index = substitute(index, "&self.slots", "self.slots.as_slice()")
    lookup = substitute(lookup, "self.index(key)?", "index")
    guard = "let Some(index)=self.index(key) else { return None; };"
    take = substitute(take, "let index = self.index(key)?;", guard)
    take = substitute(take, "retire_cell(&mut self.slots[index], index, &mut self.free)",
                      "retire(self.slots.as_mut_slice(),index,&mut self.free,Ghost(chain),Ghost(live))")
    add = substitute(add, "allocate_cell(&mut self.slots, &mut self.free, value)",
                     "insert(&mut self.slots,&mut self.free,value,Ghost(chain),Ghost(live))")
    # Register this transitive input with the CI script dependency tracer.
    root = HERE / "proofs/arena_key.rs"
    root.read_text()
    return (f'include!("{root}");\n' + CONTRACTS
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

impl<T> Arena<T> {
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
    fn insert(&mut self,value:T,Ghost(chain):Ghost<Seq<usize>>,Ghost(live):Ghost<Set<usize>>)
        ->(out:Key)
        requires consistent(old(self),chain,live),old(self).free.is_none() ==> old(self).slots.len()<usize::MAX,
        ensures consistent(final(self),tail(chain),live.insert(out.index)),final(self).id==old(self).id,
            final(self).len==old(self).len+1,valid_key(final(self),out),
            final(self).slots@[out.index as int].value==Some(value),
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
            } else {out.is_none() && *final(self)==*old(self)},
    {
        proof {
            if valid_key(self,key) {assert(live.contains(key.index));}
        }
        REMOVE_BODY
    }
}
}
"""


def verify(directory, verifier, exact):
    text = (HERE / "src/storage.rs").read_text()
    source = project(text, exact)
    target = Path(directory) / "arena_projection.rs"
    command = [verifier, str(target)]
    target.write_text(source)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    cases = (
        ("arena: self.id,", "arena: 0,"),
        ("key.arena, key.index,", "self.id, key.index,"),
        ("self.slots[index].value.as_ref()", "self.slots[0].value.as_ref()"),
        ("self.len -= 1;", "self.len -= 0;"),
    )
    for before, after in cases:
        if source.count(before) != 1:
            raise ValueError(f"review Arena mutation {before}")
        target.write_text(source.replace(before, after))
        result = subprocess.run(command, cwd=HERE.parents[1], text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (not result.returncode or "postcondition not satisfied" not in result.stdout or
                "arena_projection.rs" not in result.stdout or "verification results::" not in result.stdout):
            raise RuntimeError(f"unexpected Arena result for {before}: {result.stdout}")
    print(f"Arena projection matched. {len(cases)} routing and length mutations rejected.")
