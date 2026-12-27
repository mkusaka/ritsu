// Pool and Signals both enroll the observer on first poll. Unlike an
// event listener, a queued grant can never have a vacant callback slot.
use vstd::simple_pptr::{PointsTo,PPtr};
include!("../../ritsu/proofs/shared/observer_cut.rs");
include!("registered_observers.rs");

macro_rules! grant_poll {
    ($name:ident,$pool:ident,$link:ident,$armed:ident,$charged:ident) => {
        verus! {
            fn $name<P,W>(s:&mut $pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
                source:&mut Option<P>,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<Waiting<P>>>,wake:W)
                ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(s).inv(),witnesses(old(s).queue@,*old(r)),old(source).is_some(),
                    pending_handle(&old(s).live@,h,*old(ticket),old(source).unwrap()),
                    old(ticket).is_some() || old(s).free>0 || old(s).next<u128::MAX,
                ensures final(s).inv(),$link(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
                    pending_handle(&final(s).live@,out.1@,*final(ticket),old(source).unwrap()),
                    old(ticket).is_some() ==> out.0.is_some()==!old(r).contains_key(old(ticket).unwrap()),
                    old(ticket).is_none() ==> out.0.is_some()==(old(s).free>0),
                    out.0.is_none() ==> *final(ticket)==if old(ticket).is_some(){*old(ticket)}else{Some(old(s).next)},
                    final(s).live@@.dom()==advance(old(s).live@@.dom(),*old(ticket),*final(ticket)),
                    final(s).next==old(s).next+if old(ticket).is_none() && out.0.is_none() {1int}else{0int},
                    final(s).$charged@@.dom().len()==old(s).$charged@@.dom().len()
                        +if out.0.is_some() {1nat}else{0nat},
                    if let Some(d)=out.0 {
                        &&& final(s).$armed(&d) && d.pool==*old(source)
                        &&& final(ticket).is_none() && final(source).is_none()
                        &&& out.2==Some(wake) && *final(r)==*old(r)
                    } else {
                        let k=final(ticket).unwrap();
                        &&& *final(source)==*old(source) && final(ticket).is_some()
                        &&& final(r).contains_key(k) && final(r)[k].value()==wake
                        &&& out.2==value_of(right_at(*old(r),k))
                        &&& final(r).remove(k)==old(r).remove(k)
                    },
                    old(ticket).is_some() ==> status(final(s).queue@,out.0,*final(ticket))==
                        transition(position(old(s).queue@,old(ticket).unwrap()),Input::Poll),
                    old(ticket).is_none() && out.0.is_none() ==>
                        status(final(s).queue@,out.0,*final(ticket))==Phase::Queued(old(r).dom().len()),
            {
                let (ptr,Tracked(owner))=PPtr::new(wake);
                let (grant,h,retired)=s.poll(source,ticket,Tracked(h),ptr);
                proof {
                    if old(ticket).is_some() {
                        let k=old(ticket).unwrap();
                        assert(ahead(old(s).queue@,k) =~= ahead(s.queue@,k));
                    } else if grant.is_none() {
                        assert(!old(s).queue@.contains_key(old(s).next));
                        assert(ahead(s.queue@,old(s).next) =~= old(s).queue@.dom());
                    }
                }
                let (previous,_)=apply_change(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),
                    Ghost(*ticket),Ghost(Some(ptr)),Tracked(Some(owner)),retired,None);
                (grant,h,previous)
            }
        }
    };
}
grant_poll!(poll_permit,Pool,same_pool,staged,held);
grant_poll!(poll_signal,Signals,linked,armed,staged);

verus! {
spec fn dispatches<W>(before:WakeRights<W>,after:WakeRights<W>,notice:Option<W>)->bool {
    &&& notice.is_some()==!before.is_empty()
    &&& after.dom().subset_of(before.dom())
    &&& forall|i:u128| #[trigger] after.contains_key(i) ==> after[i]==before[i]
    &&& forall|k:u128| #[trigger] before.contains_key(k) ==> {
        &&& position(after,k)==transition(position(before,k),Input::Offer)
        &&& !after.contains_key(k) ==> notice==Some(before[k].value()) && after==before.remove(k)
    }
}

fn grant_notice<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(r):Tracked<&mut WakeRights<W>>,wake:Option<(u128,PPtr<W>)>,
    Ghost(free):Ghost<usize>,Ghost(current):Ghost<usize>,Ghost(merge):Ghost<bool>)
    ->(out:Option<W>)
    requires witnesses(before,*old(r)),given(before,free,after,current,wake,merge),
        merge ==> notified(before,free),
    ensures witnesses(after,*final(r)),dispatches(*old(r),*final(r),out),
{
    let (_,out)=apply_change(Ghost(before),Ghost(after),Tracked(r),
        Ghost(None),Ghost(None),Tracked(None),None,wake);
    proof {
        assert forall|k:u128| #[trigger] old(r).contains_key(k) implies {
            &&& position(*r,k)==transition(position(*old(r),k),Input::Offer)
            &&& !r.contains_key(k) ==> out==Some(old(r)[k].value()) && *r==old(r).remove(k)
        } by {
            if merge {merge_offer(before,after,free,current,wake,k);}
            else {offer(before,after,free,current,wake,k);}
            assert(ahead(before,k) =~= ahead(*old(r),k));
            assert(ahead(after,k) =~= ahead(*r,k));
        }
    }
    out
}
}

verus! {
// Applies both to ordinary permit drop and to unwinding an uncommitted
// delivery. The same charge can be returned only once.
fn return_registered<P,W>(s:&mut Pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
        pool:P,Tracked(h):Tracked<Charged<P>>)->(out:(P,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),h.id()==old(s).held@.id(),h.value()==pool,
    ensures final(s).inv(),same_pool(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).held@@==old(s).held@@.remove(h.key()),final(s).live==old(s).live,
        final(s).held@@.dom().len()+1==old(s).held@@.dom().len(),
        out.0==pool,dispatches(*old(r),*final(r),out.1),
{
    let (pool,wake)=s.return_charge(pool,Tracked(h));
    let observer=grant_notice(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),wake,
        Ghost(old(s).free),Ghost(s.free),Ghost(false));
    (pool,observer)
}

fn publish_registered<P,W>(s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>)
    ->(out:Option<W>)
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live==old(s).live,final(s).staged==old(s).staged,
        final(s).published@==old(s).published@+1,
        old(r).is_empty() ==> final(s).free==1,
        final(s).merged@==old(s).merged@+if old(s).free>0 {1nat}else{0nat},
        dispatches(*old(r),*final(r),out),
{
    let wake=s.set();
    grant_notice(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),wake,
        Ghost(old(s).free),Ghost(s.free),Ghost(true))
}

fn resolve_registered<P,W>(s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
        d:Staged<P>,ok:bool)->(out:(P,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),old(s).armed(&d),
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).staged@@==old(s).staged@@.remove(d.grant@.key()),Some(out.0)==d.pool,
        final(s).published==old(s).published,final(s).live==old(s).live,
        transition(Phase::Delivering,Input::Return(ok))==Phase::Complete(final(s).consumed@>old(s).consumed@),
        old(s).free>0 ==> final(s).free==old(s).free,
        final(s).merged@==old(s).merged@+if !ok && old(s).free>0 {1nat}else{0nat},
        if ok {*final(r)==*old(r) && out.1.is_none()} else {dispatches(*old(r),*final(r),out.1)},
{
    let (pool,wake)=s.resolve(d,ok);
    if ok {return (pool,None);}
    let observer=grant_notice(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),wake,
        Ghost(old(s).free),Ghost(s.free),Ghost(true));
    (pool,observer)
}

spec fn cancelled_observer<W>(before:WakeRights<W>,after:WakeRights<W>,id:u128,
        retired:Option<W>,wake:Option<W>)->bool {
    if before.contains_key(id) {
        retired==Some(before[id].value()) && after==before.remove(id) && wake.is_none()
    } else {retired.is_none() && dispatches(before,after,wake)}
}

fn withdraw_notice<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(r):Tracked<&mut WakeRights<W>>,id:u128,retired:Option<PPtr<W>>,wake:Option<(u128,PPtr<W>)>,
    Ghost(free):Ghost<usize>,Ghost(current):Ghost<usize>,Ghost(merge):Ghost<bool>)
    ->(out:(Option<W>,Option<W>))
    requires witnesses(before,*old(r)),merge ==> notified(before,free),
        if before.contains_key(id) {
            retired==Some(before[id]) && after==before.remove(id) && wake.is_none()
        } else {retired.is_none() && given(before,free,after,current,wake,merge)},
    ensures witnesses(after,*final(r)),cancelled_observer(*old(r),*final(r),id,out.0,out.1),
{
    if retired.is_some() {
        let tracked token=take_right(before,r,id);
        (resolve_observer(retired,Tracked(token)),None)
    } else {
        (None,grant_notice(Ghost(before),Ghost(after),Tracked(r),wake,Ghost(free),Ghost(current),Ghost(merge)))
    }
}

fn cancel_permit<P,W>(s:&mut Pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    pool:P,id:u128,Tracked(h):Tracked<Waiting<P>>)->(out:(P,Option<W>,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),
        h.id()==old(s).live@.id(),h.key()==id,h.value()==pool,
    ensures final(s).inv(),same_pool(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live@@==old(s).live@@.remove(id),final(s).held==old(s).held,
        out.0==pool,cancelled_observer(*old(r),*final(r),id,out.1,out.2),
        !old(r).contains_key(id) ==> final(s).free==old(s).free+(if out.2.is_none() {1int} else {0int}),
{
    let (pool,retired,wake)=s.withdraw_waiter(pool,id,Tracked(h));
    proof {
        if !old(r).contains_key(id) {
            assert(retired.is_none());
            assert(wake.is_none()==old(s).queue@.is_empty());
            assert(old(s).queue@.is_empty()==old(r).is_empty());
        }
    }
    let (unused,next)=withdraw_notice(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),id,retired,wake,
        Ghost(old(s).free),Ghost(s.free),Ghost(false));
    (pool,unused,next)
}

fn cancel_signal_observer<P,W>(s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    id:u128,Tracked(h):Tracked<Waiting<P>>)->(out:(Option<W>,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),h.id()==old(s).live@.id(),h.key()==id,
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live@@==old(s).live@@.remove(id),final(s).consumed==old(s).consumed,
        cancelled_observer(*old(r),*final(r),id,out.0,out.1),
        final(s).published==old(s).published,
        final(s).merged@==old(s).merged@+(if out.0.is_none() && old(s).free>0 {1nat} else {0nat}),
        !old(r).contains_key(id) ==> final(s).free==old(s).free+
            (if out.1.is_none() && old(s).free==0 {1int} else {0int}),
{
    let (retired,wake)=s.cancel(id,Tracked(h));
    proof {
        if !old(r).contains_key(id) {
            assert(retired.is_none());
            if old(s).free==0 {assert(wake.is_none()==old(s).queue@.is_empty());}
            assert(old(s).queue@.is_empty()==old(r).is_empty());
        }
    }
    withdraw_notice(Ghost(old(s).queue@),Ghost(s.queue@),Tracked(r),id,retired,wake,
        Ghost(old(s).free),Ghost(s.free),Ghost(true))
}
}
