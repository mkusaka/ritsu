// Under one anchor permit, reserve a secondary strong share before
// retaining the payload. A lost payload attempt releases that exact
// reservation, leaving the weak observer's credit intact.
include!("strong_collect.rs");
include!("../proofs/support/clone_prefix.rs");
include!("../src/upgrade_steps.rs");
verus! {
fn try_clone<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(h):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Option<Tracked<Share<T>>>)
    requires linked(p,old(s)),owns(old(s),h),
    ensures linked(p,final(s)),owns(final(s),h),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        final(vs)@.contains(old(vs)@),
        final(s).last==old(s).last+if out.is_some() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        match out {
            None=>final(s).n==old(s).n && final(s).count==old(s).count,
            Some(new)=>final(s).n==old(s).n+1 && owns(final(s),&new@),
        },
{
    proof {h.agree(&s.credit);}
    let header=ptr_ref(p as *const Allocation<T>,Tracked(h.borrow()));
    let seen=snapshot(header,Tracked(&*s),Tracked(&mut *vs));
    let ghost observed=vs@;
    let next=retain(p,Tracked(s),Tracked(h),Tracked(&mut *vs),seen);
    proof {ThreadView::contains_trans(vs@,observed,old(vs)@);}
    next
}

type Pair<T>=(Tracked<Share<Slot<T>>>,*mut Allocation<T>,Tracked<Share<T>>);
spec fn protects<T>(roots:&Pool<Slot<T>>,guard:&Permit<T>)->bool {
    guard.id()==roots.credit.resource().value().value.id()
}
spec fn anchor_link<T>(payload:&Pool<T>,guard:&Permit<T>)->bool {
    &&& guard.value().is_some()
    &&& linked(guard.value().unwrap().0,payload)
    &&& owns(payload,&guard.value().unwrap().1@)
}

fn clone_saved<T>(stored:&(*mut Allocation<T>,Tracked<Share<T>>),
    Tracked(current):Tracked<&Pool<Slot<T>>>,Ghost(before):Ghost<usize>,
    Tracked(payload):Tracked<&mut Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(origin):Ghost<ThreadView>,budget:usize)
    ->(out:(*mut Allocation<T>,Option<Tracked<Share<T>>>))
    requires current.n==before+1,linked(stored.0,old(payload)),owns(old(payload),&stored.1@),
        old(vs)@.contains(origin),
    ensures out.0==stored.0,linked(stored.0,final(payload)),owns(final(payload),&stored.1@),
        final(payload).credit.resource()==old(payload).credit.resource(),
        final(payload).seen==old(payload).seen,final(payload).free==old(payload).free,
        final(vs)@.contains(origin),
        match out.1 {
            None=>final(payload).n==old(payload).n,
            Some(t)=>final(payload).n==old(payload).n+1 && owns(final(payload),&t@),
        },
{
    let result=match clone_prefix(stored.0,Tracked(payload),Tracked(stored.1.borrow()),Tracked(&mut *vs),budget) {
        Ok(copy)=>copy,Err(_)=>None,
    };
    proof {ThreadView::contains_trans(vs@,old(vs)@,origin);}
    (stored.0,result)
}

// A rejected first retain performs no write. After a failed second
// retain the rollback RMW must remember the caller's initial view.
spec fn rollback_recorded<T>(before:&Pool<T>,after:&Pool<T>,origin:ThreadView)->bool {
    after.count==before.count ||
        exists|v:ThreadView| #[trigger] after.seen.contains(v) && v.contains(origin)
}

fn upgrade<T>(a:*mut Allocation<Slot<T>>,Tracked(roots):Tracked<Pool<Slot<T>>>,
    Tracked(weak):Tracked<&Share<Slot<T>>>,Tracked(guard):Tracked<&Permit<T>>,
    Tracked(payload):Tracked<&mut Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>,budgets:(usize,usize))
    ->(out:(Tracked<Pool<Slot<T>>>,Option<Pair<T>>))
    requires linked(a,&roots),owns(&roots,weak),protects(&roots,guard),anchor_link(old(payload),guard),
    ensures linked(a,&out.0@),owns(&out.0@,weak),protects(&out.0@,guard),
        out.0@.credit.resource()==roots.credit.resource(),out.0@.free==roots.free,
        roots.seen.subset_of(out.0@.seen),anchor_link(final(payload),guard),
        final(payload).credit.resource()==old(payload).credit.resource(),
        final(payload).seen==old(payload).seen,final(payload).free==old(payload).free,
        final(vs)@.contains(old(vs)@),
        match out.1 {
            None=>out.0@.n==roots.n && final(payload).n==old(payload).n
                && rollback_recorded(&roots,&out.0@,old(vs)@),
            Some((r,p,t))=>out.0@.n==roots.n+1 && final(payload).n==old(payload).n+1
                && owns(&out.0@,&r@) && owns(final(payload),&t@) && p==guard.value().unwrap().0,
        },
{
    let tracked mut current=roots;
    proof {weak.agree(&current.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(weak.borrow())).value;
    let ghost before=roots.n;
    let ghost origin=vs@;
    let (root,(p,claimed))=upgrade_pair!(verus_exec_expr!(slot.borrow(Tracked(guard))),stored,verus_exec_expr!({
        let Ok(Some(root))=clone_prefix(a,Tracked(&mut current),Tracked(weak),Tracked(&mut *vs),budgets.0)
            else {return (Tracked(current),None);};
        root
    }),verus_exec_expr!(clone_saved(stored,Tracked(&current),Ghost(before),Tracked(payload),Tracked(&mut *vs),Ghost(origin),budgets.1))).unwrap();
    if let Some(owner)=claimed {
        return (Tracked(current),Some((root,p,owner)));
    }
    let ghost before=vs@;
    let rest=release(a,Tracked(current),root,Tracked(&mut *vs),|_ignored:Slot<T>| ()).unwrap_err();
    assert(rest@.n==roots.n);
    assert(rest@.seen.contains(before));
    proof {ThreadView::contains_trans(vs@,before,old(vs)@);}
    (rest,None)
}

fn denied<T>(a:*mut Allocation<Slot<T>>,Tracked(roots):Tracked<&Pool<Slot<T>>>,
    Tracked(weak):Tracked<&Share<Slot<T>>>,Tracked(guard):Tracked<&Permit<T>>)->(out:bool)
    requires linked(a,roots),owns(roots,weak),protects(roots,guard),guard.value().is_none(),
    ensures out,
{
    proof {weak.agree(&roots.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(weak.borrow())).value;
    let result=upgrade_pair!(verus_exec_expr!(slot.borrow(Tracked(guard))),_payload,(),());
    result.is_none()
}
}
