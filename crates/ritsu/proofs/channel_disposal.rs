include!("fifo_rights.rs");
include!("support/failure.rs");
include!("shared/visits.rs");

verus! {

// Detach both observer maps and consume exactly the tracked FIFO values.
// Each destructor runs behind run_batch's catch boundary. External
// unwinding and the result of each callback are inputs to the visit loop.
fn final_receiver<T,W,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,run:R,dispose:D,
) -> (out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<F>,Ghost<Seq<Outcome<F>>>))
    requires safe(old(q),old(r)),
        forall|item:T| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures
        safe(final(q),final(r)),final(q).closed,
        final(r).fifo.len()==0,final(r).private==old(r).private,
        detached_maps(old(q).readers@,old(q).writers@,out.0),
        out.0.is_some()==!old(q).closed,
        out.2@.len()==old(r).fifo.len(),
        traversed(run,view_values(old(r).fifo),out.2@),
        first_failure(out.2@,out.1),disposed(dispose,out.2@),
{
    let (observers,detached)=seal(q,Tracked(&mut *r),true);
    let values=detached.unwrap();
    let (reported,Ghost(log))=visit_all(values,run,dispose);
    proof {earliest(log);}
    (observers,reported,Ghost(log))
}
}

include!("shared/withdraw_input.rs");

verus! {

// Neither callback remains executable after the visit. Their ghost
// identities connect the completed visits to the old ticket map.
fn cancel_and_retire<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:Suspended<PPtr<T>,true>,Ghost(f):Ghost<nat>,run:R,dispose:D,
)->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Option<W>>,Ghost<Option<(u128,W)>>))
    requires safe(old(q),old(r)),old(q).owns(f,state),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures
        safe(final(q),final(r)),final(r).private==old(r).private.remove(f),
        final(r).fifo==old(r).fifo,final(q).fifo@==old(q).fifo@,
        final(q).log@.accepted==old(q).log@.accepted,
        final(q).log@.private==old(q).log@.private.remove(f),
        advances(old(q).log@.wl,f,state.role.ticket,None),
        watch_change(old(q).writers@,final(q).writers@,state.role.ticket,None,out.2@,out.3@),
        out.2@.is_some() ==> out.3@.is_none(),
        state.role.ticket.is_none() ==> out.2@.is_none() && out.3@.is_none(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==if out.2@.is_some() || out.3@.is_some() {2int} else {1int},
        out.2@.is_some() ==> run.ensures((Withdrawal::Retire(out.2@.unwrap()),),out.1@[0]),
        out.3@.is_some() ==> run.ensures((Withdrawal::Wake(out.3@.unwrap().1),),out.1@[0]),
        run.ensures((Withdrawal::Discard(Some(old(r).private[f].value())),),out.1@.last()),
{
    let (input,observer,selected)=cancel_offer(q,Tracked(&mut *r),state,Ghost(f));
    let ghost retired=observer;
    let ghost forwarded=selected;
    let mut private=Some(input);
    let next=match selected {Some((_,w))=>Some(w),None=>None};
    let (first,log)=withdraw_input(observer,next,&mut private,run,dispose);
    assert(private.is_none());
    (first,log,Ghost(retired),Ghost(forwarded))
}
}

verus! {

spec fn live_offers<W,T>(writers:Map<u128,W>,offers:Map<u128,PPtr<T>>,
        rights:Map<u128,PointsTo<T>>)->bool {
    &&& writers.dom().subset_of(offers.dom())
    &&& offers.dom()==rights.dom()
    &&& forall|k:u128| #[trigger] rights.contains_key(k) ==>
        rights[k].is_init() && rights[k].pptr()==offers[k]
}

spec fn private_value<T>(rights:Map<u128,PointsTo<T>>,id:u128)->Option<T> {
    if rights.contains_key(id) {Some(rights[id].value())} else {None}
}

// After matching there is no private value. After close there may
// still be one even though notification already detached the waker.
fn abandon_offer<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,PPtr<T>>,
    Tracked(rights):Tracked<&mut Map<u128,PointsTo<T>>>,id:u128,run:R,dispose:D,
)->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),
        live_offers(old(writers)@,old(offers)@,*old(rights)),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
        live_offers(final(writers)@,final(offers)@,*final(rights)),
        final(writers)@==old(writers)@.remove(id),final(offers)@==old(offers)@.remove(id),
        *final(rights)==old(rights).remove(id),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==if old(writers)@.contains_key(id) {2int} else {1int},
        old(writers)@.contains_key(id) ==>
            run.ensures((Withdrawal::Retire(old(writers)@[id]),),out.1@[0]),
        run.ensures((Withdrawal::Discard(private_value(*old(rights),id)),),out.1@.last()),
{
    let observer=withdraw(writers,id);
    let mut value=match withdraw(offers,id) {
        Some(pointer)=>{
            assert(rights.contains_key(id));
            let tracked own=rights.tracked_remove(id);
            Some(pointer.into_inner(Tracked(own)))
        }
        None=>{
            assert(!rights.contains_key(id));
            assert(*rights =~= old(rights).remove(id));
            None
        }
    };
    assert(offers@.dom() =~= rights.dom());
    assert(writers@.dom().subset_of(offers@.dom()));
    assert forall|k:u128| #[trigger] rights.contains_key(k) implies
        rights[k].is_init() && rights[k].pptr()==offers@[k] by {
        assert(old(rights).contains_key(k));
    }
    assert(value==private_value(*old(rights),id));
    withdraw_input(observer,None,&mut value,run,dispose)
}
}

#[path = "../src/channel/wait_input.rs"]
mod wait_input;

verus! {

// Pending retains both slots through all listener refreshes. The
// successful take disarms the batch and returns the same private right.
fn resume_wait<W,T>(listener:&mut Option<W>,input:&mut Option<PPtr<T>>,
    Tracked(own):Tracked<PointsTo<T>>)->(out:(PPtr<T>,Tracked<PointsTo<T>>))
    requires old(listener).is_some(),own.is_init(),*old(input)==Some(own.pptr()),
    ensures *final(listener)==*old(listener),final(input).is_none(),
        out.0==own.pptr(),out.1@==own,
{
    (input.take().unwrap(),Tracked(own))
}

// run_batch invokes one closure per selector. Each callback sees only
// the detached resource. In particular, a listener destructor cannot
// reach the private slot between the two transfers.
fn cancel_wait<W,T,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    listener:&mut Option<W>,input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,
    run:R,dispose:D,
)->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires old(listener).is_some(),own.is_init(),*old(input)==Some(own.pptr()),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures final(listener).is_none(),final(input).is_none(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),out.1@.len()==2,
        run.ensures((Withdrawal::Retire(old(listener).unwrap()),),out.1@[0]),
        run.ensures((Withdrawal::Discard(Some(own.value())),),out.1@[1]),
{
    let first=wait_input::visit(listener,input,true);
    assert(first.1.is_none() && *input==Some(own.pptr()));
    let second=wait_input::visit(listener,input,false);
    assert(second.0.is_none());
    let mut actions=Vec::new();
    actions.push(Withdrawal::Retire(first.0.unwrap()));
    let value=second.1.unwrap().into_inner(Tracked(own));
    actions.push(Withdrawal::Discard(Some(value)));
    let (saved,log)=visit_all(actions,run,dispose);
    proof {
        earliest(log@);
        assert(run.ensures((actions@[0],),log@[0]));
        assert(run.ensures((actions@[1],),log@[1]));
    }
    (saved,log)
}
}

verus! {
// A fresh send may be dropped immediately, or deferred before
// registration. Neither case can have an observer to retire or wake.
fn ticketless_drop<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    mut state:Suspended<PPtr<T>,true>,deferred:bool,Ghost(f):Ghost<nat>,run:R,dispose:D,
)->(out:(Option<F>,Ghost<Outcome<F>>))
    requires safe(old(q),old(r)),old(q).owns(f,state),state.role.ticket.is_none(),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures safe(final(q),final(r)),final(r).private==old(r).private.remove(f),
        final(r).fifo==old(r).fifo,final(q).fifo@==old(q).fifo@,
        final(q).writers@==old(q).writers@,final(q).log@.accepted==old(q).log@.accepted,
        run.ensures((Withdrawal::Discard(Some(old(r).private[f].value())),),out.1@),
        match out.1@ {
            Some((failure,true))=>out.0.is_none() && dispose.ensures((failure,),()),
            Some((failure,false))=>out.0==Some(failure),
            None=>out.0.is_none(),
        },
{
    if deferred {
        let denied=first_attempt(&mut state,true,q.fifo.len(),q.limit,q.closed);
        assert(denied.is_none());
    }
    let (saved,log,retired,forwarded)=cancel_and_retire(q,Tracked(&mut *r),state,Ghost(f),run,dispose);
    proof {
        assert(retired@.is_none() && forwarded@.is_none());
        assert(log@.len()==1 && log@.last()==log@[0]);
        if saved.is_some() {
            let e=saved.unwrap();
            let i=choose|i:int| #![trigger log@[i]] 0<=i<log@.len() && log@[i]==Some((e,false))
                && forall|j:int| #![trigger log@[j]] 0<=j<i ==> !eligible(log@[j]);
            assert(i==0);
        } else {assert(!eligible(log@[0]));}
        if let Some((e,true))=log@[0] {
            assert(secondary(retained(log@.take(0)),log@[0])==Some(e));
            assert(dispose.ensures((e,),()));
        }
    }
    (saved,Ghost(log@[0]))
}
}

verus! {
// Full returns exactly the same private pointer. A retry can install
// a listener or go straight back to the budget check. A listener that
// has finished cannot keep the input across the guard reconstruction.
fn retry_private<T,W>(mut input:wait_input::SendInput<PPtr<T>>,
    listener:&mut Option<W>,Tracked(own):Tracked<PointsTo<T>>)
    ->(out:(wait_input::SendInput<PPtr<T>>,Tracked<PointsTo<T>>))
    requires own.is_init(),input.0==Some(own.pptr()),
    ensures *final(listener)==*old(listener),out.0.0==input.0,out.1@==own,
{
    let raw=input.take();
    assert(input.0.is_none());
    if listener.is_some() {
        let mut waiting=Some(raw);
        let (returned,right)=resume_wait(listener,&mut waiting,Tracked(own));
        assert(waiting.is_none());
        (wait_input::SendInput(Some(returned)),right)
    } else {
        (wait_input::SendInput(Some(raw)),Tracked(own))
    }
}

// Grant no admission between the last retry and cancellation. There
// is no second listener or observer in the private guard's destructor.
fn cancel_private<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    value:T,listener:&mut Option<W>,rechecked:bool,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures *final(listener)==*old(listener),out.1@.len()==1,
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        run.ensures((Withdrawal::Discard(Some(value)),),out.1@[0]),
{
    let (ptr,own)=PPtr::new(value);
    let input=wait_input::SendInput(Some(ptr));
    let (mut held,Tracked(right))=if rechecked {
        retry_private(input,listener,own)
    } else {(input,own)};
    let mut raw=Some(held.take().into_inner(Tracked(right)));
    let (failure,log)=withdraw_input(None::<W>,None,&mut raw,run,dispose);
    assert(raw.is_none() && held.0.is_none());
    assert(log@.last()==log@[0]);
    (failure,log)
}
}

#[path = "../src/sync/init_steps.rs"]
mod init_steps;

verus! {
// OnceCell::set starts with the same private guard as cancel_private.
// While waiting, the mutex queue owns the observer, never the value.
// Once the permit arrives, recheck publication with that permit held.
// An occupied slot belongs to the winner and remains untouched. The
// empty case commits before detaching observers for notification.
fn settle_set<T,W>(slot:&mut Option<T>, observers:&mut Option<W>,
    candidate:wait_input::SendInput<PPtr<T>>, Tracked(own):Tracked<PointsTo<T>>,
    acquired:bool)
    ->(out:(Option<T>,Option<W>))
    requires own.is_init(), candidate.0==Some(own.pptr()),
        acquired || old(slot).is_some(),
    ensures if old(slot).is_some() {
        *final(slot)==*old(slot) && *final(observers)==*old(observers)
            && out==(Some(own.value()),None)
    } else {
        *final(slot)==Some(own.value()) && final(observers).is_none()
            && out==(None,*old(observers))
    },
{
    let mut input=candidate;
    let action=init_steps::init_step(slot.is_some(),acquired);
    let value=input.take().into_inner(Tracked(own));
    assert(input.0.is_none());
    if let init_steps::Init::Read=action {
        (Some(value),None)
    } else {
        assert(action==init_steps::Init::Run && acquired && slot.is_none());
        *slot=Some(value);
        (None,init_steps::publish_observers(observers))
    }
}
}

verus! {
// The decision and the transfer of the factory occur before the next
// suspension. Only one side of that suspension owns the user's input.
fn start_under_turn<T,W,F:FnOnce()->W>(slot:&Option<T>,
    input:&mut wait_input::SendInput<F>,acquired:bool) -> (work:Option<W>)
    requires old(input).0.is_some(), old(input).0.unwrap().requires(()),
    ensures if slot.is_none() && acquired {
        final(input).0.is_none() && work.is_some()
            && old(input).0.unwrap().ensures((),work.unwrap())
    } else {
        final(input).0==old(input).0 && work.is_none()
    },
{
    if let init_steps::Init::Run=init_steps::init_step(slot.is_some(),acquired) {
        init_steps::start_work(input.take())
    } else {
        None
    }
}
}

use wait_input::SendInput;
#[path = "../src/sync/completion_steps.rs"]
mod completion_steps;

verus! {
// A completed fallible initializer either publishes exactly its value
// and detaches the observer token, or leaves both slots unchanged.
// The exclusive turn covers the callback. This is its returning path.
fn publish_after_retirement<T,E,W,F:FnOnce()>(slot:&mut Option<T>,
    observers:&mut Option<W>,output:Result<T,E>,clear:F)
    ->(out:Result<Option<W>,E>)
    requires old(slot).is_none(), clear.requires(()),
    ensures clear.ensures((),()),
        match output {
            Ok(v)=>*final(slot)==Some(v) && final(observers).is_none()
                && out==Ok(*old(observers)),
            Err(e)=>final(slot).is_none() && *final(observers)==*old(observers) && out==Err(e),
        },
{
    match completion_steps::retire_ready(output,clear) {
        Err(error)=>Err(error),
        Ok(value)=>{
            *slot=Some(value);
            Ok(init_steps::publish_observers(observers))
        },
    }
}
}
