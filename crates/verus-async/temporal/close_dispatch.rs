include!("../../ritsu/proofs/support/failure.rs");

// An ordered consuming BTreeMap iterator is projected as repeated minimum
// removal. The standard iterator and the Waker vtable remain trusted.
verus! {
type Callbacks<W> = BTreeMap<u128,Option<PPtr<W>>>;
type WakeRights<W> = Map<u128,PointsTo<W>>;

spec fn witnesses<W>(m:Map<u128,Option<PPtr<W>>>,r:WakeRights<W>)->bool {
    &&& r.dom()==m.dom().filter(|k:u128|m[k].is_some())
    &&& forall|k:u128| #[trigger] r.contains_key(k) ==>
        r[k].is_init() && Some(r[k].pptr())==m[k]
}

fn open_batch<T,W>(pair:&mut Pair<T,Option<PPtr<W>>>,kind:CloseKind)
    ->(out:(Callbacks<W>,Callbacks<W>,Option<Vec<T>>,bool))
    requires old(pair).valid(),
    ensures final(pair).valid(),final(pair).channel.closed,
        btree_map_wf(&out.0),btree_map_wf(&out.1),
        out.0@==old(pair).channel.readers@,out.1@==old(pair).channel.writers@,
        out.3==(kind!=CloseKind::Explicit),out.2.is_some() ==> out.3,
        out.2.is_some()==(kind==CloseKind::ConsumersGone),
        out.2.is_some() ==> out.2.unwrap()@==view_values(old(pair).session@.rights.fifo),
{
    let (batch,values,guarded)=pair.close(kind);
    match batch {
        Some((r,w))=>(r,w,values,guarded),
        None=>(BTreeMap::new(),BTreeMap::new(),values,guarded),
    }
}

fn next_slot<W>(q:&mut Callbacks<W>,Tracked(r):Tracked<&mut WakeRights<W>>)
    ->(out:(u128,Option<W>))
    requires btree_map_wf(old(q)),!old(q)@.is_empty(),witnesses(old(q)@,*old(r)),
    ensures btree_map_wf(final(q)),witnesses(final(q)@,*final(r)),
        final(q)@==old(q)@.remove(out.0),old(q)@.contains_key(out.0),
        final(q)@.dom().len()+1==old(q)@.dom().len(),
        forall|k:u128| #[trigger] old(q)@.contains_key(k) ==> out.0<=k,
        *final(r)==old(r).remove(out.0),
        out.1.is_some()==old(r).contains_key(out.0),
        out.1.is_some() ==> out.1.unwrap()==old(r)[out.0].value(),
{
    let (k,entry)=extract(q).unwrap();
    assert(old(r).remove(k).dom() =~= q@.dom().filter(|j:u128|q@[j].is_some()));
    if let Some(p)=entry {
        assert(old(r).contains_key(k));
        let tracked owner=r.tracked_remove(k);
        (k,Some(p.into_inner(Tracked(owner))))
    } else {
        assert(!old(r).contains_key(k));
        assert(*r =~= old(r).remove(k));
        (k,None)
    }
}

struct Dispatch {
    reads:nat,
    writes:nat,
    calling:bool,
    failed:bool,
    guarded:bool,
}
spec fn work(s:Dispatch)->nat {
    2*(s.reads+s.writes)+if s.calling {1nat} else {0nat}
}
spec fn advance_dispatch(s:Dispatch,panic:bool,call:bool)->Dispatch {
    if s.calling {
        Dispatch{calling:false,failed:s.failed || (panic && !s.guarded),..s}
    } else if s.reads>0 {
        Dispatch{reads:(s.reads-1) as nat,calling:call,..s}
    } else if s.writes>0 {
        Dispatch{writes:(s.writes-1) as nat,calling:call,..s}
    } else {s}
}

spec fn dispatch_view<W>(r:&Callbacks<W>,w:&Callbacks<W>,calling:bool,failed:bool,guarded:bool)->Dispatch {
    Dispatch{reads:r@.dom().len(),writes:w@.dom().len(),calling,failed,guarded}
}

spec fn smallest<W>(slots:Map<u128,W>,id:u128)->bool {
    forall|k:u128| #[trigger] slots.contains_key(k) ==> id<=k
}

fn pull<W>(r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    Ghost(failed):Ghost<bool>,Ghost(guarded):Ghost<bool>)->(out:(u128,Option<W>))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),
        witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        !old(r)@.is_empty() || !old(w)@.is_empty(),
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),
        witnesses(final(r)@,*final(rr)),witnesses(final(w)@,*final(wr)),
        dispatch_view(final(r),final(w),out.1.is_some(),failed,guarded)
            ==advance_dispatch(dispatch_view(old(r),old(w),false,failed,guarded),false,out.1.is_some()),
        ({
            let read=!old(r)@.is_empty();
            let slots=if read {old(r)@}else{old(w)@};
            let source=if read {*old(rr)}else{*old(wr)};
            &&& slots.contains_key(out.0)
            &&& smallest(slots,out.0)
            &&& out.1.is_some()==source.contains_key(out.0)
            &&& out.1.is_some() ==> out.1.unwrap()==source[out.0].value()
            &&& if read {
                final(r)@==old(r)@.remove(out.0) && final(w)@==old(w)@ &&
                *final(rr)==old(rr).remove(out.0) && *final(wr)==*old(wr)
            } else {
                final(w)@==old(w)@.remove(out.0) && final(r)@==old(r)@ &&
                *final(wr)==old(wr).remove(out.0) && *final(rr)==*old(rr)
            }
        }),
{
    if r.is_empty() {
        next_slot(w,Tracked(wr))
    } else {
        next_slot(r,Tracked(rr))
    }
}

fn callback_return<F>(saved:&mut Option<F>,fault:Option<F>,guarded:bool,Ghost(s):Ghost<Dispatch>)
    ->(discard:Option<F>)
    requires s.calling,s.failed==old(saved).is_some(),s.guarded==guarded,
    ensures advance_dispatch(s,fault.is_some(),false)==(Dispatch{calling:false,failed:final(saved).is_some(),..s}),
        if guarded || old(saved).is_some() {
            *final(saved)==*old(saved) && discard==fault
        } else {
            *final(saved)==fault && discard.is_none()
        },
{
    match fault {
        Some(f)=>retain_failure(saved,f,guarded),
        None=>None,
    }
}

proof fn no_wake_rights<W>(r:&Callbacks<W>,w:&Callbacks<W>,rr:WakeRights<W>,wr:WakeRights<W>,
    calling:bool,failed:bool,guarded:bool)
    requires witnesses(r@,rr),witnesses(w@,wr),work(dispatch_view(r,w,calling,failed,guarded))==0,
    ensures rr.is_empty(),wr.is_empty(),!calling,r@.is_empty(),w@.is_empty(),
{
    assert(rr.dom() =~= Set::<u128>::empty());
    assert(wr.dom() =~= Set::<u128>::empty());
}
}

// A scheduled turn either visits one slot or returns from the in-flight
// callback. Its outcome is unconstrained. A failed callback does not
// need to succeed on any later attempt.
verus! {
struct DispatchTurn { state:Dispatch,scheduled:bool,panic:bool,call:bool }
spec fn scheduled_turn()->ActionPred<DispatchTurn> {
    |s:DispatchTurn,t:DispatchTurn|t.scheduled
}
spec fn turn_rule()->ActionPred<DispatchTurn> {
    |s:DispatchTurn,t:DispatchTurn|t.state==if t.scheduled {
        advance_dispatch(s.state,t.panic,t.call)
    } else {s.state}
}
spec fn remaining_turns(n:nat)->StatePred<DispatchTurn> {
    |s:DispatchTurn|work(s.state)<=n
}

proof fn detached_drains(model:TempPred<DispatchTurn>,n:nat)
    requires model.entails(always(lift_action(turn_rule()))),
        model.entails(weak_fairness(scheduled_turn())),
    ensures model.entails(lift_state(remaining_turns(n)).leads_to(lift_state(remaining_turns(0)))),
{
    assert forall|s:DispatchTurn,t:DispatchTurn| #[trigger] turn_rule()(s,t) implies
        work(t.state)<=work(s.state)
        && (scheduled_turn()(s,t) && work(s.state)>0 ==> work(t.state)<work(s.state)) by {
        if s.state.calling {} else if s.state.reads>0 {} else if s.state.writes>0 {}
    }
    let p=|k:nat|lift_state(remaining_turns(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:DispatchTurn| #[trigger] remaining_turns(k)(s) implies enabled(scheduled_turn())(s) by {
            let t=DispatchTurn{state:advance_dispatch(s.state,false,false),scheduled:true,panic:false,call:false};
            assert(scheduled_turn()(s,t) && turn_rule()(s,t));
        }
        wf1(model,turn_rule(),scheduled_turn(),remaining_turns(k),remaining_turns((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(n).leads_to(p(0))));
}
}
include!("observer_rights.rs");
