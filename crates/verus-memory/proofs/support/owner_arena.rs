// Project the outer Mutex as an exclusively borrowed cell. Free-list
// metadata remains an argument of the existing arena refinement.
verus! {
type Table<T>=PCell<Arena<T>>;
type HeldTable<T>=(Counted<Table<T>>,Tracked<Pool<Table<T>>>,
    Tracked<vstd::cell::pcell::PointsTo<Arena<T>>>);
type StoredClaim<T>=(Lease<T>,HeldTable<T>);

spec fn holds_table<T>(h:&HeldTable<T>)->bool {
    &&& linked(h.0.ptr.as_ptr(),&h.1@) && owns(&h.1@,&h.0.ownership@)
    &&& h.1@.count.value()==1
    &&& h.2@.id()==h.1@.credit.resource().value().value.id()
}

fn hold_table<T>(slots:Arena<T>)->(out:HeldTable<T>)
    requires size_of::<Allocation<Table<T>>>()>0,
    ensures holds_table(&out),*out.2@.value()==slots,
{
    let (table,permit)=PCell::new(slots);
    let (p,Tracked(mut roots),credit)=first(table);
    let root=Counted{ptr:owner_pointer!(new p),ownership:credit};
    let owner=root.clone_once(Tracked(&mut roots)).unwrap();
    // The external slab handle can disappear before the group drains.
    let rest=root.release(Tracked(roots),|_:Table<T>| ()).unwrap_err();
    assert(rest@.count.value()==1);
    (owner,rest,permit)
}
}

// A scoped group borrows the public arena and clones just the node.
// Its callback retires the key while one earlier owned lease survives.
verus! {
fn scoped_retire<T>(entry:&Counted<Node<T>>,key:Identity,closed:&mut bool,
    Tracked(pool):Tracked<Pool<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    admission:Tracked<Group>)->(rest:Tracked<Pool<Node<T>>>)
    requires linked(entry.ptr.as_ptr(),&pool),owns(&pool,&entry.ownership@),
        pool.count.value()==2,!*old(closed),
        live(&pool.credit.resource().value().value.0,old(g)),old(g).count.value()==2,
        admitted(old(g)),held(old(g),&admission@),admission@.key()==0,old(g).key==key,
    ensures linked(entry.ptr.as_ptr(),&rest@),rest@.credit.id()==pool.credit.id(),
        rest@.credit.resource()==pool.credit.resource(),rest@.free==pool.free,
        rest@.count.value()==2,*final(closed),
        live(&rest@.credit.resource().value().value.0,final(g)),
        final(g).auth.id()==old(g).auth.id(),final(g).key==key,
        final(g).count.value()==1,!admitted(final(g)),
{
    let tracked mut current=pool;
    proof {entry.ownership.borrow().agree(&current.credit);}
    let (active,ticket)=group_claim!(
        @steps *closed,
        loan=verus_exec_expr!(entry.deref()),
        copy=verus_exec_expr!(entry.clone_once(Tracked(&mut current)).unwrap()),
        group=verus_exec_expr!({
            let n=loan.0.load(Tracked(&g.count));
            claim_quiet(&loan.0,Tracked(&mut *g),n)
        }),
        (copy,group),
    ).unwrap();
    proof {active.ownership.borrow().agree(&current.credit);}
    let body=active.deref();
    let callback=&body.1;
    let changed=retire_once(closed);
    assert(changed);
    let n=body.0.load(Tracked(&g.count));
    let removal=release_quiet(&body.0,Tracked(&mut *g),n,admission,key);
    assert(removal.is_none() && !admitted(g));
    // The callback can try to reacquire the key before reading again.
    let ghost original=current;
    let ghost original_groups=*g;
    let rejected=group_claim!(
        @steps *closed,
        other=verus_exec_expr!({
            assert(!*closed);
            entry.deref()
        }),
        clone=verus_exec_expr!(entry.clone_once(Tracked(&mut current)).unwrap()),
        extra=verus_exec_expr!({
            let n=other.0.load(Tracked(&g.count));
            claim_quiet(&other.0,Tracked(&mut *g),n)
        }),
        (clone,extra),
    );
    assert(rejected.is_none() && current==original && *g==original_groups);
    let observed=use_ref(callback);
    assert(*observed==pool.credit.resource().value().value.1);
    let after=body.0.load(Tracked(&g.count));
    let last=release_quiet(&body.0,Tracked(&mut *g),after,ticket,key);
    assert(last.is_none());
    let result=active.release(Tracked(current),|_:Node<T>| ()).unwrap_err();
    assert(result@.count.value()==2);
    result
}
}

verus! {
#[verifier::spinoff_prover]
fn release_quiet(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,seen:usize,
    ticket:Tracked<Group>,key:Identity)->(out:Option<Identity>)
    requires live(counter,old(g)),held(old(g),&ticket@),key==old(g).key,seen>0,
    ensures live(counter,final(g)),final(g).key==key,
        final(g).auth.id()==old(g).auth.id(),
        final(g).auth@==old(g).auth@.remove(ticket@.key()),
        final(g).count.value()+1==old(g).count.value(),
        admitted(final(g))==(admitted(old(g)) && ticket@.key()!=0),
        out==if final(g).count.value()==0 {Some(key)} else {None},
{
    let mut candidate=seen;
    let mut retained=ticket;
    loop
        invariant live(counter,g),held(g,&retained@),retained@==ticket@,
            g.key==key,g.auth.id()==old(g).auth.id(),g.auth@==old(g).auth@,
            g.count.value()==old(g).count.value(),candidate>0,
        decreases if candidate==old(g).count.value() {0nat} else {1nat},
    {
        match release_group(counter,Tracked(&mut *g),candidate,retained,key) {
            Ok(result)=>return result,
            Err((actual,right))=>{
                retained=right;
                let loss:Result<usize,usize>=Err(actual);
                let answer=refresh_word!(candidate,loss);
                assert(answer.is_none() && candidate==actual);
            },
        }
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn claim_quiet(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,seen:usize)
    ->(out:Tracked<Group>)
    requires live(counter,old(g)),admitted(old(g)),0<seen<usize::MAX,
        0<old(g).count.value()<usize::MAX,
    ensures live(counter,final(g)),admitted(final(g)),
        final(g).auth.id()==old(g).auth.id(),final(g).key==old(g).key,
        final(g).count.value()==old(g).count.value()+1,
        held(final(g),&out@),out@.key()!=0,
        final(g).auth@==old(g).auth@.insert(out@.key(),old(g).key),
{
    let mut candidate=seen;
    loop
        invariant live(counter,g),admitted(g),
            g.key==old(g).key,g.auth.id()==old(g).auth.id(),g.auth@==old(g).auth@,
            g.count.value()==old(g).count.value(),0<g.count.value()<usize::MAX,
            0<candidate<usize::MAX,
        decreases if candidate==old(g).count.value() {0nat} else {1nat},
    {
        let attempt=claim_group(counter,Tracked(&mut *g),candidate);
        let ghost before=candidate;
        let next=refresh_word!(candidate,attempt);
        if let Some(grant)=next {
            return grant.unwrap();
        }
        assert(candidate!=before && candidate==g.count.value());
    }
}
}
