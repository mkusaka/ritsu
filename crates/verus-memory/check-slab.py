"""Use projected Strong bodies in the slab's existing retirement proof."""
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
    exact(native, "with<R>", """
        let claim=self.claim(key,|arena|arena)?;
        Some(f(&claim.node.value))
    """)
    exact(native, "acquire", """
        self.claim(key,Strong::clone).map(|group|Lease(Strong::new(group)))
    """)
    exact(native, "clone", "Self(self.0.clone())")
    exact(native, "deref", "&self.0.node.value")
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
    # Move the physical arena handle into the group, then release it
    # between removal of the retired entry and Drop of Claim.node.
    for old, new in (
        ("""let once=retire_once(&mut closed);
    assert(once);
    let n=body.0.load(Tracked(&groups.count));
    let result=release_group(&body.0,Tracked(&mut groups),n,Tracked(admission),key).unwrap();
    assert(result.is_none());""", """
            let Tracked(node)=scoped_retire(entry,key,&mut closed,Tracked(node),
                Tracked(&mut groups),Tracked(admission));"""),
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
            let stored=(receipt,hold_table(slots));
            let (result,Ghost(visits),Ghost(spent))=until_last(stored,trace,|r:StoredClaim<T>|"""),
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
    history = f'include!("{HERE}/proofs/support/owner_history.rs");'
    return source.replace(history, history + f'\ninclude!("{HERE}/proofs/support/owner_arena.rs");')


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
    print("Slab projection matched. Four missing debits, reopened claim, two stale retries and incorrect cost rejected.")
