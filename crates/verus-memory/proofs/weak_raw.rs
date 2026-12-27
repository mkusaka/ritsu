// Reuse the same fractional storage and raw finalizer on both allocations.
include!("strong_borrow.rs");
include!("support/weak_steps.rs");
include!("../src/upgrade_steps.rs");
use vstd::cell::pcell::PCell;

verus! {
fn fast<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    h:Tracked<Share<T>>,seen:usize)->(out:Option<Tracked<Share<T>>>)
    requires linked(p,old(s)),owns(old(s),&h@),
    ensures linked(p,final(s)),final(s).credit.id()==old(s).credit.id(),
        final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
        out.is_none()==(seen==old(s).count.value() && seen>2),
        match out {
            None=>final(s).count.value()+1==old(s).count.value() && final(s).count.value()>=2,
            Some(original)=>original==h && final(s).count.value()==old(s).count.value(),
        },
{
    proof {h.borrow().agree(&s.credit);}
    let handle=Counted{ptr:owner_pointer!(new p),ownership:h};
    let owner=wrap_owner(owner_pointer!(raw handle.ptr));
    let header=owner.allocation(Tracked(handle.ownership.borrow().borrow()));
    let permission=Tracked(&mut s.count);
    let result=release_handle!(handle,seen,next,owner_cas!(release header.owners,seen,next,[permission]),
        spent=>verus_exec_expr!({
            let Tracked(credit)=spent.ownership;
            proof {s.credit.combine(credit);}
        }));
    release_or_lock!(
        result,
        verus_exec_expr!({
            assert(s.count.value()+1==old(s).count.value());
            assert(s.count.value()>=2);
            assert(s.credit.frac()==old(s).credit.frac()+unit());
            assert((s.count.value() as real)*unit()+unit()==(old(s).count.value() as real)*unit());
            assert(s.credit.resource()==old(s).credit.resource());
            assert(linked(p,s));
            None
        }),
        original=>verus_exec_expr!({
            assert(s.count.value()==old(s).count.value());
            assert(linked(p,s));
            assert(original.ptr.as_ptr()==p);
            Some(original.ownership)
        })
    )
}

fn nonfinal<T>(p:*mut Allocation<T>,s:Tracked<Pool<T>>,h:Tracked<Share<T>>)
    ->(out:Tracked<Pool<T>>)
    requires linked(p,&s@),owns(&s@,&h@),s@.count.value()>1,
    ensures linked(p,&out@),out@.credit.id()==s@.credit.id(),
        out@.credit.resource()==s@.credit.resource(),out@.free==s@.free,
        out@.count.value()+1==s@.count.value(),
{
    release_share(p,s,h,|_:T| ()).unwrap_err()
}

type Slot<T>=PCell<Option<Counted<T>>>;
fn saved_count<T>(source:&Counted<T>,Tracked(s):Tracked<&Pool<T>>)->(out:usize)
    requires linked(source.ptr.as_ptr(),s),owns(s,&source.ownership@),
    ensures out==s.count.value(),
{
    let tracked loan=source.ownership.borrow();
    proof {loan.agree(&s.credit);}
    let owner=wrap_owner(owner_pointer!(raw source.ptr));
    let permission=Tracked(&s.count);
    owner_count!(owner,[verus_exec_expr!(Tracked(loan.borrow()))],[sc permission])
}

fn anchor_lifetime<T>(value:T)->(out:T)
    requires size_of::<Allocation<T>>()>0,
        size_of::<Allocation<Slot<T>>>()>0,
    ensures out==value,
{
    let (p,Tracked(mut owners),handle)=first(value);
    let active=Counted{ptr:owner_pointer!(new p),ownership:handle};
    let ((anchor,Tracked(mut roots),root),Tracked(mut permission))=anchor_start!(
        verus_exec_expr!(counted_clone(&active,Tracked(&mut owners),1).unwrap().unwrap()),
        entry,PCell::new(entry),protected,(first(protected.0),protected.1),
    );
    let weak=clone_share(anchor,Tracked(&mut roots),Tracked(root.borrow()),1).unwrap().unwrap();
    proof {weak.borrow().agree(&roots.credit);}
    let observer=independent(anchor,Tracked(weak.borrow()));

    // Upgrade takes its anchor credit before retaining the payload.
    let slot=observer.borrow(Tracked(&permission));
    let (upgraded,promoted)=upgrade_pair!(slot,stored,
        verus_exec_expr!(clone_share(anchor,Tracked(&mut roots),Tracked(weak.borrow()),2).unwrap().unwrap()),
        verus_exec_expr!(counted_clone(stored,Tracked(&mut owners),2).unwrap().unwrap())
    ).unwrap();
    let owner=promoted.ownership;
    proof {owner.borrow().agree(&owners.credit);}
    let live=independent(p,Tracked(owner.borrow()));
    let dropped=fast(p,Tracked(&mut owners),active.ownership,3);
    assert(dropped.is_none());
    let Tracked(roots)=nonfinal(anchor,Tracked(roots),root);
    let borrowed=use_ref(live);
    assert(*borrowed==value);

    // A stale fast attempt must preserve this exact handle into the
    // locked decrement. Only the anchor's own payload share survives.
    let held=fast(p,Tracked(&mut owners),owner,3).unwrap();
    let Tracked(owners)=nonfinal(p,Tracked(owners),held);
    let stored=observer.borrow(Tracked(&permission)).as_ref().unwrap();
    let count=saved_count(stored,Tracked(&owners));
    let tracked unlocked;
    let last=detach_then_unlock!(
        count,verus_exec_expr!(observer.borrow_mut(Tracked(&mut permission))),
        verus_exec_expr!({proof {unlocked=permission;}}),
        detached=>verus_exec_expr!({
            let closed=observer.borrow(Tracked(&unlocked));
            assert(closed.is_none());
            detached
        })
    );
    let tracked permission=unlocked;
    let saved=last.unwrap();
    let payload=owner_pointer!(raw saved.ptr);
    let credit=saved.ownership;
    let result=release_share(payload,Tracked(owners),credit,|v:T| -> (x:T) ensures x==v, {
        let visible=observer.borrow(Tracked(&permission));
        assert(visible.is_none());
        v
    }).unwrap();
    let Tracked(roots)=nonfinal(anchor,Tracked(roots),upgraded);
    let denied=observer.borrow(Tracked(&permission));
    assert(denied.is_none());
    let retry=upgrade_pair!(denied,stored,
        verus_exec_expr!({assert(false);anchor}),
        verus_exec_expr!({assert(false);owner_pointer!(raw stored.ptr)})
    );
    assert(retry.is_none());
    release_share(anchor,Tracked(roots),weak,|v:Slot<T>| requires v==*observer, {
        let remaining=v.into_inner(Tracked(permission));
        assert(remaining.is_none());
    }).unwrap();
    result
}
}
