"""Run the public Arena wrappers against the checked slot transitions."""
from pathlib import Path
import re
import runpy
import subprocess

HERE = Path(__file__).resolve().parent
mutate = runpy.run_path(str(HERE.parents[1] / "scripts/mutate.py"))["mutate"]


HELPERS = runpy.run_path(str(HERE.parents[1] / "scripts/future-cuts.py"))
compact, body = HELPERS["compact"], HELPERS["body"]


def method(text, name):
    """Keep the original tokens, including keyword boundaries."""
    signature = f"fn {name}("
    clean = re.sub(r"//[^\n]*", "", text)
    expected = body(compact(clean), signature)
    start = clean.index("{", clean.index(signature)) + 1
    depth = 1
    for end in range(start, len(clean)):
        depth += (clean[end] == "{") - (clean[end] == "}")
        if depth == 0:
            result = clean[start:end].strip()
            if compact(result) == expected:
                return result
            break
    raise ValueError(f"review owner method {name} extraction")


def exact(text, name, wanted):
    actual = method(text, name)
    if compact(actual) != compact(wanted):
        raise ValueError(f"review method {name} projection")
    return actual


def project(text, exact):
    # Project only the identifier counter and iterator adapters. All access,
    # insertion and retirement paths use the public method bodies directly.
    new = exact(text, "new", """
        let id = claim_identifier(&NEXT_ARENA).expect("arena identifiers exhausted");
        empty_arena(id)
    """)
    values = exact(text, "values", "self.slots.iter().filter_map(borrow_value)")
    if text.count('include!("arena_layout.rs");') != 1:
        raise ValueError("review native Arena declaration and lookup")

    def substitute(source, before, after):
        if source.count(before) != 1:
            raise ValueError(f"review Arena binding {before}")
        return source.replace(before, after)

    # Expose the native exhaustion panic as an explicit no-constructor exit.
    new = substitute(new, 'let id = claim_identifier(&NEXT_ARENA).expect("arena identifiers exhausted");',
                     'let Some(id)=claim_identifier(counter,Tracked(&mut *permit),cuts) else {return None;};')
    new = substitute(new, 'empty_arena(id)', 'Some(empty_arena(id))')
    values = substitute(values, "self.slots.iter()", "source")
    values = substitute(values, "borrow_value", """|slot:&'a Cell<T>|->(out:Option<&'a T>)
            ensures out.is_some()==slot.value.is_some(),
                out.is_some() ==> Some(*out.unwrap())==slot.value,
        { borrow_value(slot) }""")
    # Register this transitive input with the CI script dependency tracer.
    root = HERE / "proofs/arena_key.rs"
    root.read_text()
    return (f'include!("{root}");\n' + CONTRACTS
            .replace("VALUES_BODY", values)
            .replace("NEW_BODY", new))


CONTRACTS = """
verus! {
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
    let first=a.insert_live(x,Ghost(empty),Ghost(vacant));
    let ghost full=vacant.insert(first.index);
    let wrong=Key{arena:foreign,index:first.index,generation:first.generation};
    assert(first.index==0 && first.generation==0);
    let denied=a.remove_live(wrong,Ghost(empty),Ghost(full));
    assert(denied.is_none());
    let removed=a.remove_live(first,Ghost(empty),Ghost(full)).unwrap();
    let ghost after=recycle(empty,first.index,first.generation);
    assert(after.len()==1 && after[0]==0);
    assert(a.free==Some(0usize));
    assert(full.remove(first.index) =~= vacant);
    let next=a.insert_live(y,Ghost(after),Ghost(vacant));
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
    let other=b.insert_live(z,Ghost(empty),Ghost(vacant));
    assert(other.index==0);
    let payload=b.remove_live(other,Ghost(empty),Ghost(live)).unwrap();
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
    let last=a.remove_live(current,Ghost(empty),Ghost(live)).unwrap();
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
            arena.remove_live(Key{arena:winner.0,index:winner.1,generation:winner.2},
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
                let entry=arena.remove_live(Key{arena:winner.0,index:winner.1,generation:winner.2},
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



def without_ghosts(text):
    """Remove what only the verifier sees. The compiler removes the same."""
    text = re.sub(r"(?ms)^#\[cfg\(verus_only\)\]\nverus! \{\n.*?^\}\n", "", text)
    ghost = re.compile(r"[ \t]*(?:#\[cfg_attr\(verus_only|#\[cfg\(verus_only\)\]\s*(?:proof(?:_decl|_with)?!|use\b)\s*)")
    while match := ghost.search(text):
        end = text.index(";", match.end()) + 1 if match[0].rstrip().endswith("use") else None
        depth = match[0].count("[") - match[0].count("]") + match[0].count("(") - match[0].count(")")
        at = match.end()
        while end is None:
            depth += (text[at] in "([{") - (text[at] in ")]}")
            at += 1
            if depth == 0 and text[at - 1] in ")]}":
                end = at
        text = text[:match.start()] + text[end:].removeprefix("\n")
    if "verus" in re.sub(r"\buse verus_\w+|//[^\n]*", "", text):
        raise ValueError("review what the verifier alone sees of a JoinSet")
    return text


def with_queue(exact, children, ready):
    """The text of children.rs with the short functions of ready.rs in their places."""
    exact(ready, "take", "take_ready(&mut self.0.lock().unwrap().queue)")
    exact(ready, "next", "Next{ready:self,registered:false,}")
    exact(ready, "completion", "move||Completion{key,ready:this.clone(),}")
    for site, body in (
        ("self.ready.take()", "take_ready(&mut self.ready.0.lock().unwrap().queue)"),
        ("""let next = self.ready.next();
                    next.await""", """Next {
                        ready: &self.ready,
                        registered: false,
                    }
                    .await"""),
        ("Ready::completion(&self.ready, key)", """|| Completion {
                key,
                ready: self.ready.clone(),
            }"""),
    ):
        if children.count(site) != 1:
            raise ValueError(f"review the use of the ready queue: {site}")
        children = children.replace(site, body)
    # Only insert signals from here.
    if len(re.findall(r"\bready\b\s*\.\s*push|\bReady\b\s*::\s*push", children)) != 1:
        raise ValueError("review who adds to the ready queue")
    return children + ready


def set_steps(exact, join_set, children, ready, others):
    """The statements of a JoinSet, after a check of all the text between them."""
    # The queue has one owner.
    for name, text in {"join_set.rs": join_set, **others}.items():
        wanted = ["mod ready;"] if name == "runtime.rs" else []
        if re.findall(r"\bready\s*::\s*[A-Z{*]|\bready\s+as\b|(?:pub[^;{]*)?\bmod ready\b;?", text) != wanted:
            raise ValueError(f"the arena proof does not cover the ready queue in {name}")
    children = with_queue(exact, children, ready)
    # The set itself works with any handle. JoinSet passes each call on, and these wrappers
    # are fixed as well, so that the statements below are what a JoinSet runs.
    #
    # The proof covers this combined text for the handle of the present core, whose
    # poll_member it reads from reply.rs. For any other handle, crates/ritsu/proofs/children.rs
    # proves the set from a contract of poll_member.
    for name, wanted in (("get", "self.tasks.get(key)"), ("get_mut", "self.tasks.get_mut(key)"),
                         ("values", "self.tasks.values()")):
        exact(children, name, wanted)
    exact(join_set, "join_next", "self.tasks.join_next()")
    exact(join_set, "poll_member", "reply::Handle::poll_member(self, make)")
    exact(join_set, "signal", "Completion::signal(self);")
    for text, field in ((join_set, "tasks: ReadySet<reply::Handle<T, Completion>>,"),
                        (children, "tasks: Arena<H>,")):
        if text.count(field) != 1:
            raise ValueError(f"review the storage of a JoinSet: {field}")
    withdraw = exact(children, "drop", """
        if self.registered {
            let observer=claim(&mut self.ready.0.lock().unwrap().waiter);
            discard(observer);
        }
    """)
    register = exact(children, "poll", """
        let next=cx.waker().clone();
        let (key,retired)={
            let mut guard=self.ready.0.lock().unwrap();
            let State{queue,waiter}=&mut *guard;
            select(queue,waiter,next)
        };
        self.registered=key.is_none();
        discard(retired);
        match key {
            Some(key)=>Poll::Ready(key),
            None=>Poll::Pending,
        }
    """)
    exact(join_set, "abort_handle", "self.tasks.get(key).map(reply::Handle::abort_handle)")
    exact(join_set, "compact_abort_handle",
          "self.tasks.get_mut(key).map(reply::Handle::compact_abort_handle)")
    push = exact(children, "push", """
        let waiter={
            let mut guard=self.0.lock().unwrap();
            let State{queue,waiter}=&mut *guard;
            publish(queue,waiter,key)
        };
        if let Some(waiter)=waiter {
            waiter.wake();
        }
    """)
    exact(children, "signal", "self.ready.push(self.key);")
    insert = exact(children, "insert", """
        let key=self.tasks.insert(task);
        self.ready.push(key);
        key
    """)
    exact(join_set, "spawn<F>", "Ok(self.tasks.insert(self.spawner.spawn_observed(future)?))")
    # The same synchronous suffix after the worker accepts or rejects
    # the child. The wait and the cancellation of a waiting submission are
    # verified separately by the worker admission client.
    exact(join_set, "spawn_wait<F>", """
        let admission=self.spawner.spawn_observed_wait(future);
        crate::future::map(admission, |task| Ok(self.tasks.insert(task?)))
    """)
    # The proof knows insert only as a part of these two spawns.
    if join_set.count("self.tasks.insert(") != 2 or children.count("fn insert(") != 1:
        raise ValueError("review every caller of ReadySet::insert")
    # The module, its one user and the export for the prototype.
    for name, text in others.items():
        if text.count("ReadySet") != (name == "internal.rs"):
            raise ValueError(f"the arena proof does not cover the ReadySet in {name}")
    # A rejection returns before the call of insert, because the argument comes first. So the
    # body of a spawn is that of insert with the argument in its place and the result in Ok.
    if not insert.endswith("key") or insert.count("(task)") != 1:
        raise ValueError("review the composition of spawn and insert")
    immediate = insert.replace("(task)", "(self.spawner.spawn_observed(future)?)")
    immediate = immediate[:-len("key")] + "Ok(key)"
    exact(join_set, "abort_all", """
        for task in self.tasks.values() {
            task.abort();
        }
    """)
    join_next = exact(children, "join_next", """
        while !self.tasks.is_empty() {
            crate::coop::checkpoint().await;
            let available=take_ready(&mut self.ready.0.lock().unwrap().queue);
            let key=match available {
                Some(key)=>key,
                None=>{Next{ready:&self.ready,registered:false,}.await}
            };
            let task=self.tasks.get_mut(key).expect("live join key");
            let result=task.poll_member(||Completion{key,ready:self.ready.clone(),});
            if let Poll::Ready(result)=result {
                self.tasks.remove(key);
                return Some((key,result));
            }
        }
        None
    """)
    return withdraw, register, push, immediate, join_next


# Changes that set_steps has to refuse: the file, the text and what replaces it.
SPAWN = "Ok(self.tasks.insert(self.spawner.spawn_observed(future)?))"
WAITED = "Ok(self.tasks.insert(task?))"
PUBLISH = "        self.ready.push(key);\n        key\n"
SET_CHANGES = (
    ("set", SPAWN, "self.tasks.insert(self.spawner.spawn_observed(future)?);\n" + SPAWN),
    ("set", SPAWN, "let task = self.spawner.spawn_observed(future)?;\nself.abort_all();\n"
                   "Ok(self.tasks.insert(task))"),
    ("set", SPAWN, "if self.is_empty() { return Err(full(future)); }\n" + SPAWN),
    ("set", SPAWN, SPAWN.replace("future", "other")),
    ("set", SPAWN, SPAWN.replace("?", ".unwrap()")),
    ("set", WAITED, WAITED.replace("?", ".unwrap()")),
    ("set", "impl<T: Send + 'static> JoinSet<T> {",
     "impl<T: Send + 'static> JoinSet<T> {\nfn adopt(&mut self, task: Task<T>) { self.tasks.insert(task); }"),
    ("set", "self.tasks.join_next()", "self.tasks.join_other()"),
    ("set", "reply::Handle::poll_member(self, make)", "Poll::Pending"),
    ("set", "Completion::signal(self);", "drop(self);"),
    ("set", "task.abort();", ""),
    ("set", "tasks: ReadySet<", "tasks: OtherSet<"),
    ("children", PUBLISH, "        key\n"),
    ("children", PUBLISH, "        self.ready.push(key);\n" + PUBLISH),
    ("children", PUBLISH, "        if self.is_empty() { return key; }\n" + PUBLISH),
    ("children", PUBLISH, "        drop(self.values().count());\n" + PUBLISH),
    ("children", "self.tasks.get(key)", "None"),
    ("children", "self.tasks.get_mut(key)\n", "None\n"),
    ("children", "self.tasks.values()", "self.tasks.values().skip(1)"),
    ("ready", "claim(&mut self.ready.0.lock().unwrap().waiter)", "None"),
    ("ready", "publish(queue, waiter, key)", "waiter.take()"),
    ("ready", "take_ready(&mut self.0.lock().unwrap().queue)", "None"),
    ("ready", "ready: this.clone(),", "ready: Arc::default(),"),
    ("children", "Ready::completion(&self.ready, key)", "Ready::completion(&self.ready, other)"),
    ("children", "self.ready.take()", "None"),
    ("runtime.rs", "mod join_set;", "mod join_set; type Other = children::ReadySet<()>;"),
    ("runtime.rs", "mod ready;", "mod ready; type Other = ready::Ready;"),
    ("runtime.rs", "mod ready;", "pub(crate) mod ready;"),
    ("set", "use verus_memory::Key;", "use verus_memory::Key; use super::ready::Ready;"),
    ("internal.rs", "ReadySet", "ReadySet, ReadySet as Other"),
)


def refuse_set_changes(exact, join_set, children, ready, others):
    for place, site, replacement in SET_CHANGES:
        texts = {"set": join_set, "children": children, "ready": ready, **others}
        if texts[place].count(site) != 1:
            raise ValueError(f"no place for the control {site!r} in {place}")
        texts[place] = texts[place].replace(site, replacement)
        try:
            set_steps(exact, texts.pop("set"), texts.pop("children"), texts.pop("ready"), texts)
        except ValueError:
            continue
        raise ValueError(f"accepted {replacement!r} for {site!r} in {place}")


def join_client(exact):
    # Use the real queue implementation, its established contracts and
    # the direct-verification Slot. Trace all generated include paths.
    base = HERE.parent / "verus-async"
    completion = base / "src/completion_queue.rs"
    completion.read_text()
    slot = base / "src/join.rs"
    slot.read_text()
    waiter = base / "src/waiter.rs"
    waiter.read_text()
    receipt = base / "proofs/shared/receipt.rs"
    receipt.read_text()
    queue = (f'use std::collections::VecDeque;\n#[path="{completion}"] mod completion_queue;\n'
             'use completion_queue::{publish,select,take_ready};\n')
    # Reuse the checked remote macro, including its worker and receipt
    # contracts, with the very same Slot as the JoinSet client.
    rights = (base / "proofs/rights.rs").read_text()
    dispatch = base / "src/remote.rs"
    dispatch.read_text()
    start = "spec fn finished<"
    end = "spec fn unregistered<"
    if rights.count(start) != 1 or rights.count(end) != 1:
        raise ValueError("review remote publication relation")
    finished = rights[rights.index(start):rights.index(end)]
    remote = f'#[path="{dispatch}"] mod remote;\nuse remote::{{arm,disarm,resolve_pair,withdraw,withdraw_pair}};\n'
    runtime = HERE.parent / "ritsu/src/runtime"
    control = HERE.parent / "ritsu/proofs/control.rs"
    control.read_text()
    (HERE / "proofs/strong.rs").read_text()
    (HERE / "src/strong_steps.rs").read_text()
    join_set = (runtime / "join_set.rs").read_text()
    reply = (runtime / "reply.rs").read_text()
    children = without_ghosts((runtime / "children.rs").read_text())
    ready = (runtime / "ready.rs").read_text()
    # Every other source, because the proof knows one user of the set only.
    source_root = runtime.parent
    others = {path.relative_to(source_root).as_posix(): path.read_text()
              for path in sorted(source_root.rglob("*.rs"))
              if path not in (runtime / "children.rs", runtime / "ready.rs", runtime / "join_set.rs")}
    withdraw, register, push, immediate, join_next = set_steps(exact, join_set, children, ready, others)
    refuse_set_changes(exact, join_set, children, ready, others)
    poll = exact(reply, "poll_member", """
        let Some(handle)=self.0.as_ref() else {return Poll::Ready(Err(JoinError::cancelled()));};
        let mut pair=handle.state().lock().unwrap();
        let observer=matches!(pair.result,Slot::Waiting(_)).then(make);
        let (previous,unused)=observe(&mut pair.result,observer);
        drop(pair);
        drop(release_receipt(&mut self.0,&previous));
        drop(unused);
        match previous {
            Slot::Waiting(_)=>Poll::Pending,
            Slot::Finished(value)=>Poll::Ready(value),
            Slot::Taken=>unreachable!("one join consumer"),
        }
    """)
    # Project the handle's stored result as the exclusively borrowed
    # Slot. Preserve the production receipt and observer sequencing.
    for site, implementation in (
        ("let Some(handle) = self.0.as_ref() else", "let Some(_handle)=task.0.as_ref() else"),
        ("return Poll::Ready(Err(JoinError::cancelled()));", "assert(false); return None;"),
        ("let mut pair = handle.state().lock().unwrap();",
         "let ghost mut guarded=true; let pair=&mut task.1;"),
        ("matches!(pair.result, Slot::Waiting(_)).then(make)",
         "match &*pair {Slot::Waiting(_)=>Some(key),_=>None}"),
        ("&mut pair.result", "pair"),
        ("drop(pair);", "proof {guarded=false;}"),
        ("drop(release_receipt(&mut self.0, &previous));",
         "assert(!guarded); let handle=release_receipt(&mut task.0,&previous);"),
        ("drop(unused);", "assert(unused.is_none());"),
        ("Poll::Pending", "None"),
        ("Poll::Ready(value)", "Some((handle.unwrap(),value))"),
        ('unreachable!("one join consumer")', "{assert(false);None}"),
    ):
        if poll.count(site) != 1:
            raise ValueError(f"review poll_member transition {site}")
        poll = poll.replace(site, implementation)
    client = (HERE / "proofs/support/join_arena.rs").read_text()
    if client.count("NATIVE_POLL_MEMBER") != 1:
        raise ValueError("review poll_member projection")
    client = client.replace("NATIVE_POLL_MEMBER", poll)

    def project_next(marker, body, substitutions):
        if client.count(marker) != 1:
            raise ValueError(f"review JoinSet marker {marker}")
        for site, replacement in substitutions:
            if body.count(site) != 1:
                raise ValueError(f"review {marker} transition {site}")
            body = body.replace(site, replacement)
        return client.replace(marker, body)

    client = project_next("NATIVE_ADMIT_BODY", immediate, (
        ("let key = self.tasks.insert(self.spawner.spawn_observed(future)?);", """
            let handle=match submission {
                Ok(handle)=>handle,
                Err(error)=>{
                    assert(*waiter==*old(waiter));
                    return Err(error);
                },
            };
            let key=tasks.insert_live((Some(handle),Slot::Waiting(None)),Ghost(chain),Ghost(active));
        """),
        ("self.ready.push(key);", """
            proof {
                if queue_ok(old(tasks),old(queue)@) {
                    assert forall|j:int| #![trigger old(queue)@[j]] 0<=j<old(queue)@.len()
                        implies old(queue)@[j].index!=key.index by {
                        let other=old(queue)@[j];
                        assert(probeable(old(tasks),other));
                        assert(active.contains(other.index));
                    }
                    preserve_others(old(tasks),tasks,old(queue)@,key.index);
                    add_probe(tasks,old(queue)@,key);
                }
            }
            let notified=push_key(queue,waiter,key);
        """),
        ("Ok(key)", "Ok((key,notified))"),
    ))

    decomposition = "let State { queue, waiter } = &mut *guard;"
    client = project_next("NATIVE_NEXT_POLL", register, (
        ("cx.waker().clone()", "waker"),
        ("let mut guard = self.ready.0.lock().unwrap();", ""),
        (decomposition, ""),
        ("self.registered", "*registered"),
        ("discard(retired);", ""),
        ("Poll::Ready(key)", "(Some(key),retired)"),
        ("Poll::Pending", "(None,retired)"),
    ))
    client = project_next("NATIVE_NEXT_DROP", withdraw, (
        ("self.registered", "registered"),
        ("&mut self.ready.0.lock().unwrap().waiter", "waiter"),
        ("discard(observer);", "assert(waiter.is_none()); return observer;"),
    ))
    client = project_next("NATIVE_READY_PUSH", push, (
        ("let mut guard = self.0.lock().unwrap();", ""),
        (decomposition, "let waiter=&mut *observer;"),
        ("waiter.wake();", "return Some(waiter);"),
    ))
    member_impl = reply.split("impl<T, O> Handle<T, O> {", 1)[1]
    abort = exact(member_impl, "abort", """
        if let Some(handle)=self.0.as_ref() {
            handle.request();
        }
    """)
    client = project_next("NATIVE_ABORT_MEMBER", abort, (
        ("self.0.as_ref()", "member.0.as_ref()"),
        ("handle.request();", """
            let mut field=handle.replace(Tracked(permission),None);
            assert(permission.value().is_none());
            let result=request_worker(&mut field);
            assert(field.is_none());
            return result;
        """),
    ))
    native = reply.split("impl<T, O> Cancel for Mutex<Pair<T, O>> {", 1)[1]
    request = exact(native, "request", """
        let waiter=disarm(&mut self.lock().unwrap().worker);
        if let Some(waker)=waiter {
            waker.wake();
        }
    """)
    client = project_next("NATIVE_REQUEST", request, (
        ("let waiter = disarm(&mut self.lock().unwrap().worker);",
         "let waiter = disarm(worker); assert(worker.is_none());"),
        ("waker.wake();", "return Some(waker);"),
    ))
    resolution = exact(reply, "resolve<T, O: Observer>", """
        let mut pair=shared.lock().unwrap();
        let Pair{worker,result}=&mut *pair;
        let (old,outcome)=resolve_pair(worker,result,value);
        drop(pair);
        drop(old);
        match outcome {
            Ok(Some(waiter))=>{let _=isolated(||waiter.signal());}
            Ok(None)=>{}
            Err(value)=>discard(value),
        }
    """)
    # Return the worker and callback separately for delivery by the
    # caller. The native suffix above pins their post-unlock order.
    prefix = resolution[:resolution.index("drop(old);")]
    client = project_next("NATIVE_RESOLVE", prefix, (
        ("let mut pair = shared.lock().unwrap();", "let ghost mut paired=true;"),
        ("let Pair { worker, result } = &mut *pair;", ""),
        ("let (old, outcome)", "let (retired, outcome)"),
        ("drop(pair);", "proof {paired=false;}"),
    ))
    dispatch_outcome = resolution[resolution.index("match outcome"):]
    client = project_next("NATIVE_POST_UNLOCK", dispatch_outcome, (
        ("match outcome", "match notification"),
        ("Ok(Some(waiter))", "Ok(Some(callback))"),
        ("let _ = isolated(|| waiter.signal());", """
            assert(callback==key && !old(queue)@.contains(key));
            proof {
                assert forall|i:int| #![trigger old(queue)@[i]] 0<=i<old(queue)@.len()
                    implies old(queue)@[i].index!=key.index by {
                    let other=old(queue)@[i];
                    assert(probeable(old(tasks),other));
                    if other.index==key.index {assert(other==key);assert(false);}
                }
                add_probe(tasks,old(queue)@,key);
            }
            let notified=push_key(queue,waiter,callback);
            assert(queue@.len()==old(queue)@.len()+1);
            assert(queue@[queue@.len()-1]==key);
            notified
        """),
        ("Ok(None) => {}", "Ok(None) => None,"),
        ("Err(value) => discard(value),", "Err(_)=>{assert(false);None},"),
    ))
    withdraw_member = exact(reply, "take_withdrawal", """
        let mut pair=self.0.as_ref()?.state().lock().unwrap();
        let Pair{worker,result}=&mut *pair;
        Some(withdraw_pair(worker,result))
    """)
    handle_drop = reply.split("impl<T, O> Drop for Handle<T, O> {", 1)[1]
    handle_drop = handle_drop.split("impl<T> Future for Handle<T, Waker>", 1)[0]
    exact(handle_drop, "drop", """
        let Some((waiter,previous))=self.take_withdrawal() else {return;};
        if let Some(waker)=waiter {
            waker.wake();
        }
        discard(previous);
    """)
    client = project_next("NATIVE_WITHDRAW_MEMBER", withdraw_member, (
        ("let mut pair = self.0.as_ref()?.state().lock().unwrap();", """
            let Some(held)=member.0.as_mut() else {return None;};
        """),
        ("let Pair { worker, result } = &mut *pair;",
         "let worker=&mut held.1; let result=&mut member.1;"),
    ))
    # One iteration after checkpoint. Rechecking starts just after
    # publication won a race with an initially empty fast-path pop.
    start = join_next.index("let available =")
    stop = join_next.index("}", join_next.index("return Some((key, result));")) + 1
    probe = join_next[start:stop]
    client = project_next("NATIVE_JOIN_PROBE", probe, (
        ("take_ready(&mut self.ready.0.lock().unwrap().queue)",
         "if recheck {None} else {take_ready(&mut *queue)}"),
        ("""Next {
                        ready: &self.ready,
                        registered: false,
                    }
                    .await""", """
                    let mut waiting=false;
                    let mut observer=None::<u8>;
                    let (selected,unused)=next_poll(&mut *queue,&mut observer,&mut waiting,1u8);
                    assert(!waiting && unused==Some(1u8));
                    selected.unwrap()
        """),
        ('let task = self.tasks.get_mut(key).expect("live join key");', """
            assert(key==old(queue)@[0]);
            assert(queue@==old(queue)@.subrange(1,old(queue)@.len() as int));
            proof {
                assert(active.contains(key.index));
                assert forall|i:int| #![trigger queue@[i]] 0<=i<queue@.len() implies
                    queue@[i].index!=key.index by {
                    assert(queue@[i]==old(queue)@[i+1]);
                }
            }
            let task=tasks.get_mut(key).unwrap();
        """),
        ("""task.poll_member(|| Completion {
                key,
                ready: self.ready.clone(),
            });""", """
            poll_member(task,key);
            proof {value_frame(old(tasks).slots@,tasks.slots@,tasks.free,chain,active,key.index);}
        """),
        ("Poll::Ready(result)", "Some(result)"),
        ("self.tasks.remove(key);", """
            let removed=tasks.remove_live(key,Ghost(chain),Ghost(active)).unwrap();
            assert(removed.0.is_none() && removed.1==Slot::<T,Key>::Taken);
            proof {preserve_others(old(tasks),tasks,queue@,key.index);}
        """),
        ("return Some((key, result));", "return (key,Some(result));"),
    ))
    return ('\nmod join_arena {\nuse vstd::prelude::*;\n'
            'use super::{Arena,Key,consistent,expired,value_frame,tail,recycle};\n'
            f'#[path="{control}"] mod physical_control;\n'
            f'#[path="{waiter}"] mod waiter;\nuse waiter::claim;\n'
            f'#[path="{slot}"] mod join;\nuse join::{{Slot,finish,observe}};\n'
            f'include!("{receipt}");\n' + queue
            + f'\nverus! {{\n{finished}\n}}\n'
            + remote + client + '}\n')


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
    combined += join_client(exact)
    return source, combined


def verify(directory, verifier, owner, exact):
    source, combined = projection(owner, exact)
    target = Path(directory) / "arena_projection.rs"
    command = [verifier, str(target)]
    target.write_text(combined)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    cases = (
        ("Some(empty_arena(id))", "Some(empty_arena(0usize))"),
        ("{ borrow_value(slot) }", "{ None }"),
    )
    for before, after in cases:
        target.write_text(mutate(source, before, after))
        result = subprocess.run(command, cwd=HERE.parents[1], text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        expected = ("unable to prove post-condition of closure" if before == "{ borrow_value(slot) }"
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
    callback = "let notified=push_key(&mut queue,&mut waiter,callback);"
    for function, before, after, expected in (
        ("complete", callback, callback + "\n        let _=push_key(&mut queue,&mut waiter,callback);",
         "assert(queue@.len()==0 && waiter.is_none())"),
        ("withdraw_parent", "let observer = claim(waiter);", "let observer=*waiter;",
         "assert(waiter.is_none())"),
        ("submit", "assert(*waiter==*old(waiter));",
         "*waiter=None; assert(*waiter==*old(waiter));", "assert(*waiter==*old(waiter))"),
        ("poll_member", "proof {guarded=false;}", "proof {guarded=true;}", "assert(!guarded)"),
        ("settle_worker", "proof {paired=false;}", "proof {paired=true;}", "assert(!paired)"),
        ("request_worker", "let waiter = disarm(worker);", "let waiter=None::<B>;",
         "assert(worker.is_none())"),
        ("finish_during_scan", "if position<limit {count-limit} else {position-limit}",
         "if position<limit {0usize} else {position-limit}", "assert(offset<queue@.len() && queue@[offset as int]==target)"),
        ("arm_prefix", "while i<limit", "while i<limit && limit!=1", "assert(i==limit)"),
        ("resume_exhausted", "if cancel_first {\n        discarded=withdraw_parent(registered,&mut waiter);",
         "if cancel_first {\n        discarded=withdraw_parent(false,&mut waiter);", "assert(waiter.is_none()==cancel_first)"),
        ("refill_after_prefix", "let compacted=tasks.get_mut(retired);",
         "let compacted=tasks.get_mut(fresh);", "assert(compacted.is_none())"),
        ("resume_after_finish", "let offset=position-1;", "let offset=position;",
         "assert(queue@[offset as int]==target)"),
        ("first_finished", "let selected=i==position;", "let selected=true;", "assert(result.is_some())"),
        ("consume_front", "selected.unwrap()", "{let _=take_ready(queue); selected.unwrap()}",
         "assert(queue@==old(queue)@.subrange(1,old(queue)@.len() as int))"),
        ("worker_complete", "let notified=push_key(queue,waiter,callback);",
         "let notified=None::<u8>;", "assert(queue@.len()==old(queue)@.len()+1)"),
        ("cancel_pair", "let target=tasks.get(left).unwrap();", "let target=tasks.get(right).unwrap();",
         "assert(target.1==Slot::<Result<T,E>,Key>::Waiting(Some(left)))"),
        ("reused_abort", "let member=tasks.get(key).unwrap();",
         "let _=request_worker(&mut tasks.get_mut(key).unwrap().0.as_mut().unwrap().1); "
         "let member=tasks.get(key).unwrap();", "assert(member.0.unwrap().1==Some(Some(third)))"),
        ("abort_member", "let mut field=handle.replace(Tracked(permission),None);",
         "let mut field=None::<Option<B>>;", "assert(permission.value().is_none())"),
        ("abort_snapshot", "wakes.push(signal);", "wakes.push(None::<B>);",
         "assert(delivered(*old(perms),*perms,wakes@,i as int))"),
        ("take_withdrawal", "Some(withdraw_pair(worker, result))",
         "let mut wrong=Slot::<T,Key>::Taken; Some(withdraw_pair(worker,&mut wrong))",
         "assert(member.1==Slot::<T,Key>::Taken)"),
        ("withdrawal_race", "let (duplicate,rejected)=settle_worker",
         "member.1=Slot::Waiting(Some(key)); let (duplicate,rejected)=settle_worker",
         "assert(rejected==Err(value))"),
        ("after_join", "let direct=tasks.get(old_key);", "let direct=tasks.get(current);",
         "assert(direct.is_none())"),
    ):
        target.write_text(mutate(combined, before, after))
        mutant = subprocess.run([*command, "--verify-only-module", "join_arena",
                                 "--verify-function", function], cwd=HERE.parents[1], text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (not mutant.returncode or "assertion failed" not in mutant.stdout or
                expected not in mutant.stdout):
            raise RuntimeError(f"unexpected JoinSet result for {before}: {mutant.stdout}")
    controls = (
        ("retire_node", "if key.index!=0 && arena.slots.len()>0 {", """
            if key.index!=0 && arena.slots.len()>0 {
                let peer=Key{arena:arena.id,index:0,generation:arena.slots[0].generation};
                if let Some(entry)=arena.get_mut(peer) {entry.retired=!entry.retired;}""",
         "assert(arena.slots@[0]==old(arena).slots@[0])"),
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
    print(f"Arena projection matched. {len(cases)} wrapper mutations, retained locks, twenty-one JoinSet regressions, reopened claim "
          f"and {len(controls)} physical owner mutations rejected.")
