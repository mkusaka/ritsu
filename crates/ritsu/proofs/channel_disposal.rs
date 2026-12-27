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

verus! {
enum Withdrawal<W,T> { Retire(W), Wake(W), Discard(Option<T>) }

// The shared cancellation cut returns the registration or a successor,
// never both. The final visit owns the private value on every path.
fn withdraw_input<W,T,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    retired:Option<W>,next:Option<W>,value:&mut Option<T>,run:R,dispose:D,
) -> (out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires retired.is_none() || next.is_none(),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(value).is_none(),first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==if retired.is_some() || next.is_some() {2int} else {1int},
        retired.is_some() ==> run.ensures((Withdrawal::Retire(retired.unwrap()),),out.1@[0]),
        next.is_some() ==> run.ensures((Withdrawal::Wake(next.unwrap()),),out.1@[0]),
        run.ensures((Withdrawal::Discard(*old(value)),),out.1@.last()),
{
    let mut actions=Vec::new();
    if let Some(w)=retired {actions.push(Withdrawal::Retire(w));}
    if let Some(w)=next {actions.push(Withdrawal::Wake(w));}
    actions.push(Withdrawal::Discard(value.take()));
    let (first,log)=visit_all(actions,run,dispose);
    proof {
        earliest(log@);
        assert(run.ensures((actions@[0],),log@[0]));
        let last=log@.len()-1;
        assert(run.ensures((actions@[last],),log@[last]));
    }
    (first,log)
}
}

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
