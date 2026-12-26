// The anchor stores its own physical payload share. After detachment,
// weak rights can outlive the payload, but cannot re-open the slot.
include!("strong_detach.rs");
use vstd::cell::pcell::{PCell,PointsTo as Permission};

verus! {
type Slot<T>=PCell<Option<(*mut Allocation<T>,Tracked<Share<T>>)>>;
type Permit<T>=Permission<Option<(*mut Allocation<T>,Tracked<Share<T>>)>>;

fn collect<T>(p:*mut Allocation<T>,a:*mut Allocation<Slot<T>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(active):Tracked<Share<T>>,
    Tracked(anchor):Tracked<Pool<Slot<T>>>,Tracked(root):Tracked<Share<Slot<T>>>,
    Tracked(permission):Tracked<Permit<T>>,Tracked(caller):Tracked<ViewSeen>,
    Tracked(weak):Tracked<Map<nat,Share<Slot<T>>>>,Tracked(remote):Tracked<Map<nat,ViewSeen>>,
    count:usize,Ghost(schedule):Ghost<Suffix>)
    ->(out:(T,Tracked<ViewSeen>))
    requires linked(p,&payload),owns(&payload,&active),payload.n==2,
        linked(a,&anchor),owns(&anchor,&root),anchor.n==count+1,count>0,
        permission.id()==anchor.credit.resource().value().value.id(),
        permission.value().is_some(),permission.value().unwrap().0==p,
        owns(&payload,&permission.value().unwrap().1@),
        service(schedule),weak.dom()==(schedule.state)(0).live,weak.dom()==remote.dom(),
        weak.dom().len()==count,
        forall|i:nat| #[trigger] weak.dom().contains(i) ==> owns(&anchor,&weak[i]),
    ensures out.0==payload.credit.resource().value().value,out.1@@.contains(caller@),
        forall|i:nat| #[trigger] remote.dom().contains(i) ==> out.1@@.contains(remote[i]@),
        forall|v:ThreadView| #[trigger] payload.seen.contains(v) ==> out.1@@.contains(v),
        forall|v:ThreadView| #[trigger] anchor.seen.contains(v) ==> out.1@@.contains(v),
{
    let tracked mut permission=permission;
    let tracked mut view=caller;
    proof {root.agree(&anchor.credit);}
    let slot=&ptr_ref(a as *const Allocation<Slot<T>>,Tracked(root.borrow())).value;
    let Tracked(rest)=release(p,Tracked(payload),Tracked(active),Tracked(&mut view),|_ignored:T| ()).unwrap_err();
    let held=slot.borrow(Tracked(&permission)).as_ref().unwrap();
    let n=locked_count(p,Tracked(&rest),Tracked(held.1.borrow()),Tracked(&mut view));
    let (raw,last)=detach_last(slot.borrow_mut(Tracked(&mut permission)),n).unwrap();
    let result=release(raw,Tracked(rest),last,Tracked(&mut view),|v:T| -> (x:T) ensures x==v, {
        let observed=slot.borrow(Tracked(&permission));
        assert(observed.is_none());
        v
    }).unwrap();
    let ghost detached=view@;
    let Tracked(roots)=release(a,Tracked(anchor),Tracked(root),Tracked(&mut view),
        |_ignored:Slot<T>| ()).unwrap_err();
    let ghost cell=roots.credit.resource().value().value;
    let (_,Tracked(last_view))=drain(a,Tracked(roots),Tracked(weak),Tracked(remote),count,Ghost(schedule),
        |s:Slot<T>| requires s==cell, {
            let retired=s.into_inner(Tracked(permission));
            assert(retired.is_none());
        });
    proof {
        assert(roots.seen.contains(detached));
        assert forall|v:ThreadView| #[trigger] anchor.seen.contains(v) implies last_view@.contains(v) by {
            assert(roots.seen.contains(v));
        }
        assert(last_view@.contains(detached));
        assert(rest.seen.contains(caller@));
        assert(detached.contains(caller@));
        ThreadView::contains_trans(last_view@,detached,caller@);
        assert forall|v:ThreadView| #[trigger] payload.seen.contains(v) implies last_view@.contains(v) by {
            assert(rest.seen.contains(v));
            ThreadView::contains_trans(last_view@,detached,v);
        }
    }
    (result,Tracked(last_view))
}
}
