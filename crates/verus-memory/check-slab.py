"""Use projected Strong bodies in the slab's existing retirement proof."""
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent


def project(owner, exact):
    native = (HERE / "src/slab.rs").read_text()
    steps = (HERE / "src/group_steps.rs").read_text()
    # The proof clients supply the @steps operands. Match each native
    # adapter separately, including the lazy table expression on removal.
    def adapter(name, expected, mutations):
        def matches(text):
            return "".join(text.split()).count("".join(expected.split())) == 1

        if not matches(steps):
            raise ValueError(f"review slab {name} adapter")
        for before, after in mutations:
            if steps.count(before) != 1 or matches(steps.replace(before, after)):
                raise ValueError(f"review slab {name} control {before}")

    adapter("group_claim", """
        macro_rules! group_claim {
            ($entry:ident, $hold:expr, $key:ident) => {
                group_claim!(
                    @steps $entry.retired,
                    arena = $hold,
                    node = $entry.node.clone(),
                    () = node.retain(),
                    Claim { $key, node, arena },
                )
            };
    """, (
        ("@steps $entry.retired", "@steps false"),
        ("arena = $hold,", "arena = (),"),
        ("node = $entry.node.clone()", "node = $entry.node"),
        ("() = node.retain()", "() = ()"),
    ))
    adapter("group_remove", """
        macro_rules! group_remove {
            ($right:expr, $arena:expr) => {
                group_remove!(@steps $right, key, $arena.remove(key))
            };
    """, (
        ("$arena.remove(key)", "$arena.get(key)"),
        ("@steps $right, key", "@steps None, key"),
    ))
    adapter("group_insert", """
        macro_rules! group_insert {
            ($arena:expr, $value:expr) => {
                group_insert!(
                    @steps initial,
                    node = Strong::new(Node {
                        count: AtomicUsize::new(initial),
                        value: $value,
                    }),
                    retired,
                    $arena.lock().unwrap().insert(Entry { node, retired }),
                )
            };
    """, (
        ("AtomicUsize::new(initial)", "AtomicUsize::new(0)"),
        ("Entry { node, retired }", "Entry { node, retired: true }"),
        ("value: $value", "value: other"),
    ))

    # Rust drops fields in declaration order after Claim::drop returns.
    # Preserve the modeled order of arena and node releases.
    shape = "structClaim<T,A:Borrow<Shared<T>>=Shared<T>>{key:Key,arena:A,node:Strong<Node<T>>,}"
    if "".join(native.split()).count(shape) != 1:
        raise ValueError("review Claim field drop order")
    exact(native, "new", "Self(Strong::new(Mutex::new(Arena::new())))")
    exact(native, "insert", "group_insert!(self.0,value)")
    exact(native, "occupied", "self.0.lock().unwrap().len()")
    exact(native, "update", """
        let mut n=self.count.load(READ);
        loop {
            let attempt=group_update!(n,f,next,self.count.compare_exchange(n,next,order,READ));
            if let Some(previous)=refresh_word!(n,attempt.expect("invalid reference count")) {
                return previous;
            }
        }
    """)
    exact(native, "claim<'a, A: Borrow<Shared<T>>>", """
        let arena=self.0.lock().unwrap();
        let entry=arena.get(key)?;
        group_claim!(entry,hold(&self.0),key)
    """)
    scoped = exact(native, "with<R>", """
        let claim=self.claim(key,|arena|arena)?;
        Some(f(&claim.node.value))
    """)
    callback = "".join(scoped.split()).split("Some(f(", 1)[1][:-2]
    callback = callback.replace("claim.node.value", "share.deref().1")
    acquire = exact(native, "acquire", """
        self.claim(key,Strong::clone).map(|group|Lease(Strong::new(group)))
    """)
    clone = exact(native, "clone", "Self(self.0.clone())")
    deref = exact(native, "deref", "&self.0.node.value")
    constructor = "".join(acquire.split()).split("|group|", 1)[1][:-1]
    constructor = constructor.replace("Lease(Strong::new(group))", "PublicLease(root)")
    copy = "".join(clone.split()).replace("Self(", "PublicLease(").replace(
        "self.0.clone()", "first.0.clone_once(Tracked(&mut pool)).unwrap()")
    # StoredClaim holds (lease, table) and its lease holds (key, group, node).
    # The projected Node is a (counter, value) pair. Expand both derefs.
    borrow = "".join(deref.split()).replace("self.0", "copy.0.deref()").replace(
        ".node.value", ".0.2.deref().1")
    exact(native, "drop", """
        let right=self.node.release(self.key);
        let retired=group_remove!(right,self.arena.borrow().lock().unwrap());
        if let Some(removed)=retired {
            debug_assert!(removed.is_some());
            drop(removed);
        }
    """)
    exact(native, "retire", """
        let mut arena=self.0.lock().unwrap();
        let Some(entry)=arena.get_mut(key) else {return false;};
        if !retire_once(&mut entry.retired) {return false;}
        if let Some(removed)=group_remove!(entry.node.release(key),arena) {
            drop(arena);
            drop(removed);
        }
        true
    """)
    exact(native, "release", "release_right(self.update(decrement,DEBIT),key)")
    exact(native, "retain", "self.update(increment,CLAIM);")

    # Retain the original arena, ghost identities, group protocol and
    # generation checks. Replace the split pointer/credit at each site
    # with one Counted handle and its projected native methods.
    source = (HERE / "proofs/slab_node.rs").read_text()
    for old, new in (
        ('include!("slab_raw.rs");', f'include!("{HERE}/proofs/slab_raw.rs");'),
        ("type Entry<T>=(Ptr<T>,Tracked<Share<Node<T>>>);", "type Entry<T>=Counted<Node<T>>;"),
        ("r.2.0", "r.2.ptr.as_ptr()"),
        ("r.2.1@", "r.2.ownership@"),
        ("stored.0==p && owns(s,&stored.1@)", "stored.ptr.as_ptr()==p && owns(s,&stored.ownership@)"),
        ("let (key,Tracked(ticket),(p,share))=r;", "let (key,Tracked(ticket),lease)=r; let p=lease.as_ptr();"),
        ("share.borrow().agree(&s.credit)", "lease.ownership.borrow().agree(&s.credit)"),
        ("independent(p,Tracked(share.borrow()))", "lease.deref()"),
        ("let (address,slot)=removed.unwrap().unwrap();", "let slot=removed.unwrap().unwrap();"),
        ("assert(address==p);", "assert(slot.ptr.as_ptr()==p);"),
        ("release_share(address,Tracked(s),slot,", "slot.release(Tracked(s),"),
        ("let result=release_share(p,Tracked(rest),share,", """
            assert(rest.count.value()==1);
            let result=lease.release(Tracked(rest),"""),
        ("let (p,Tracked(mut node),slot)=first((counter,v));",
         "let (slot,Tracked(mut node))=Counted::start((counter,v));"),
        ("(p,slot),Ghost(chain)", "slot,Ghost(chain)"),
        ("entry.1.borrow().agree", "entry.ownership.borrow().agree"),
        ("independent(p,Tracked(entry.1.borrow()))", "entry.deref()"),
        ("clone_share(p,Tracked(&mut node),Tracked(entry.1.borrow()),1).unwrap().unwrap()",
         "entry.clone_once(Tracked(&mut node)).unwrap()"),
        ("(key,ticket,(p,share)),trace", "(key,ticket,share),trace"),
        ("owner::retain_until_last(receipt,trace,", "until_last(receipt,trace,"),
        ('include!("strong_borrow.rs");', owner.split("fn release_locked<T>", 1)[0]
         + f'}}\ninclude!("{HERE}/proofs/support/owner_history.rs");\n'),
    ):
        if source.count(old) != 1:
            raise ValueError(f"review slab substitution: {old}")
        source = source.replace(old, new)
    if source.count("owner::sized::<Lease<T>>()") != 2:
        raise ValueError("review slab lease layout obligations")
    source = source.replace("owner::sized::<Lease<T>>()",
                            "size_of::<Allocation<StoredClaim<T>>>()>0,size_of::<Allocation<Table<T>>>()>0")
    # A final scoped Claim borrows the arena. It never owns the release
    # of its table and needs no Lease allocation. Keep this finalizer
    # before substituting the owned-table accessors for escaping leases.
    begin = source.index("fn final_drop<T>(")
    end = source.index("fn handoff<T>(", begin)
    final_scoped = source[begin:end].replace("fn final_drop", "fn final_scoped")
    final_scoped = re.sub(r"\bslot\b", "resident", final_scoped)

    # Move the physical arena handle into the group, then release it
    # between removal of the retired entry and Drop of Claim.node.
    for old, new in (
        ("""let once=retire_once(&mut closed);
    assert(once);
    let n=body.0.load(Tracked(&groups.count));
    let result=release_group(&body.0,Tracked(&mut groups),n,Tracked(admission),key).unwrap();
    assert(result.is_none());""", """
            proof {share.ownership.borrow().agree(&node.credit);}
            let outer=CALLBACK;
            let Tracked(node)=scoped_retire(entry,key,&mut closed,Tracked(node),
                Tracked(&mut groups),Tracked(admission));
            let held=use_ref(outer);
            assert(*held==node.credit.resource().value().value.1);""".replace("CALLBACK", callback)),
        ("fn retire<T>(arena:usize,", "fn retire<T>(scoped:bool,arena:usize,"),
        ("let out=handoff(slots,", "let out=handoff(scoped,slots,"),
        ("fn handoff<T>(slots:", "fn handoff<T>(scoped:bool,slots:"),
        ("fn final_drop<T>(slots:Arena<T>,", "fn final_drop<T>(keep:HeldTable<T>,"),
        ("requires valid(&slots,free,groups,node,r,",
         "requires holds_table(&keep),valid(keep.2@.value(),free,groups,node,r,"),
        ("let mut slots=slots;\n    let mut free=free;\n    let Tracked(mut g)=groups;", """
            let (table,Tracked(roots),Tracked(mut guard))=keep;
            proof {table.ownership.borrow().agree(&roots.credit);}
            let cell=table.deref();
            let ghost expected=*cell;
            let slots=cell.borrow_mut(Tracked(&mut guard));
            let mut free=free;
            let Tracked(mut g)=groups;"""),
        ("reclaim(&body.0,Tracked(g),&mut slots,", "reclaim(&body.0,Tracked(g),&mut *slots,"),
        ("reject_stale(&slots,", "reject_stale(&*slots,"),
        ("let remaining=use_ref(body);", """
            let ghost after=*guard.value();
            let slots=table.release(Tracked(roots),|t:Table<T>|->(v:Arena<T>)
                requires t==expected,
                ensures v==after,
            {t.into_inner(Tracked(guard))}).unwrap();
            let remaining=use_ref(body);"""),
        ("until_last(receipt,trace,|r:Lease<T>|", """
            if scoped {
                return final_scoped(slots,free,groups,node,receipt,chain,active);
            }
            let stored=(receipt,hold_table(slots));
            let (root,pool)=lease_copy(stored,Tracked(node.borrow()));
            let (result,Ghost(visits),Ghost(spent))=drain_existing(root,pool,trace,|r:StoredClaim<T>|"""),
        ("requires r==receipt,", "requires r==stored,"),
        ("ensures returned(v,node@.credit.resource().value().value.1,r.0,",
         "ensures returned(v,node@.credit.resource().value().value.1,r.0.0,"),
        ("final_drop(slots,free,groups,node,r,chain,active)\n    })", """
            final_drop(r.1,free,groups,node,r.0,chain,active)
        });
        assert(visits<=2*trace.len() && spent<=3*trace.len()+1);
        result"""),
    ):
        if source.count(old) != 1:
            raise ValueError(f"review arena substitution: {old}")
        source = source.replace(old, new)
    source = source.replace("fn handoff<T>(", final_scoped + "fn handoff<T>(")
    history = f'include!("{HERE}/proofs/support/owner_history.rs");'
    lease = LEASE.replace("CONSTRUCTOR", constructor).replace("COPY", copy).replace("BORROW", borrow)
    return source.replace(history, history + f'\ninclude!("{HERE}/proofs/support/owner_arena.rs");' + lease)


LEASE = r"""
verus! {
struct PublicLease<T>(Counted<StoredClaim<T>>);

fn lease_copy<T>(group:StoredClaim<T>,Tracked(node):Tracked<&Pool<Node<T>>>)
    ->(out:(Counted<StoredClaim<T>>,Tracked<Pool<StoredClaim<T>>>))
    requires size_of::<Allocation<StoredClaim<T>>>()>0,
        linked(group.0.2.ptr.as_ptr(),node),owns(node,&group.0.2.ownership@),
    ensures linked(out.0.ptr.as_ptr(),&out.1@),owns(&out.1@,&out.0.ownership@),
        out.1@.count.value()==1,out.1@.credit.resource().value().value==group,
{
    let (root,Tracked(mut pool))=Counted::start(group);
    let first=CONSTRUCTOR;
    let copy=COPY;
    proof {copy.0.ownership.borrow().agree(&pool.credit);}
    let claim=copy.0.deref();
    proof {claim.0.2.ownership.borrow().agree(&node.credit);}
    let loan=BORROW;
    let rest=first.0.release(Tracked(pool),|_:StoredClaim<T>| ()).unwrap_err();
    assert(rest@.count.value()==1);
    let held=use_ref(loan);
    assert(*held==node.credit.resource().value().value.1);
    (copy.0,rest)
}
}
"""


def verify(directory, verifier, owner, exact):
    source = project(owner, exact)
    target = Path(directory) / "slab_projection.rs"
    command = [verifier, str(target), "--verify-only-module", "node"]
    target.write_text(source)
    subprocess.run(command, cwd=HERE.parents[1], check=True)
    history = HERE / "proofs/support/owner_history.rs"
    arena = HERE / "proofs/support/owner_arena.rs"
    expanded = source.replace(f'include!("{history}");', history.read_text())
    expanded = expanded.replace(f'include!("{arena}");', arena.read_text())
    for function, binding, annotated, assertion in (
        ("lease_copy", "let rest=first.0.release(Tracked(pool),|_:StoredClaim<T>| ()).unwrap_err()",
         "let rest:Tracked<Pool<StoredClaim<T>>> = Tracked(pool)", "assert(rest@.count.value()==1)"),
        ("final_scoped", "let Tracked(rest)=resident.release(Tracked(s),|_:Node<T>| ()).unwrap_err()",
         "let Tracked(rest):Tracked<Pool<Node<T>>> = Tracked(s)", "assert(rest.count.value()==1)"),
        ("final_drop", "let Tracked(rest)=slot.release(Tracked(s),|_:Node<T>| ()).unwrap_err()",
         "let Tracked(rest):Tracked<Pool<Node<T>>> = Tracked(s)", "assert(rest.count.value()==1)"),
        ("scoped_retire", "let result=active.release(Tracked(current),|_:Node<T>| ()).unwrap_err()",
         "let result:Tracked<Pool<Node<T>>> = Tracked(current)", "assert(result@.count.value()==2)"),
        ("scoped_retire", "let rejected=group_claim!(\n        @steps *closed,",
         "let rejected=group_claim!(\n        @steps false,", "assert(!*closed)"),
        ("release_quiet", "let loss:Result<usize,usize>=Err(actual);",
         "let loss:Result<usize,usize>=Err(candidate);", "assert(answer.is_none() && candidate==actual)"),
        ("claim_quiet", "let next=refresh_word!(candidate,attempt);",
         "let mut stale=candidate; let next=refresh_word!(stale,attempt);",
         "assert(candidate!=before && candidate==g.count.value())"),
        ("hold_table", "let rest=root.release(Tracked(roots),|_:Table<T>| ()).unwrap_err()",
         "let rest:Tracked<Pool<Table<T>>> = Tracked(roots)", "assert(rest@.count.value()==1)"),
        ("drain_existing", "spent=spent+attempts;", "spent=spent+attempts+1;", "assert(spent+handles.len()<=3*i+1)"),
        ("drain_existing", "let Tracked(rest)=removed.release(Tracked(pool),|_:T| ()).unwrap_err()",
         "let Tracked(rest):Tracked<Pool<T>> = Tracked(pool)", "assert(pool.count.value()==handles.len())"),
    ):
        if expanded.count(binding) != 1:
            raise ValueError(f"review debit binding in {function}")
        target.write_text(expanded.replace(binding, annotated))
        mutant = subprocess.run([*command, "--verify-function", function], cwd=HERE.parents[1],
                                text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if (not mutant.returncode or "assertion failed" not in mutant.stdout or assertion not in mutant.stdout):
            raise RuntimeError(f"unexpected ownership mutation for {function}: {mutant.stdout}")
    print("Slab projection matched. Six missing debits, reopened claim, two stale retries and incorrect cost rejected.")
