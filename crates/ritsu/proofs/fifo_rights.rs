// PPtr is an ownership witness, never an allocation policy for the Rust
// channel. A pointer is usable exactly while its tracked right is held.
include!("fifo_history.rs");
use vstd::simple_pptr::PointsTo;

verus! {
tracked struct Rights<T> {
    tracked private:Map<nat,PointsTo<T>>,
    tracked fifo:Seq<PointsTo<T>>,
}

spec fn matches_fifo<T>(q:Seq<PPtr<T>>,r:Seq<PointsTo<T>>)->bool {
    &&& q.len()==r.len()
    &&& forall|i:int| #![trigger r[i]] 0<=i<r.len() ==> r[i].pptr()==q[i] && r[i].is_init()
}
spec fn view_values<T>(r:Seq<PointsTo<T>>)->Seq<T>{
    Seq::new(r.len(),|i:int|r[i].value())
}
spec fn safe<T,W>(q:&Channel<PPtr<T>,W>,r:&Rights<T>)->bool {
    &&& q.inv()
    &&& matches_fifo(q.fifo@,r.fifo)
    &&& q.log@.private.dom()==r.private.dom()
    &&& forall|f:nat| #[trigger] r.private.contains_key(f) ==>
        r.private[f].is_init() && r.private[f].pptr()==q.log@.private[f]
}

fn start<T,W>(limit:usize)->(out:(Channel<PPtr<T>,W>,Tracked<Rights<T>>))
    requires limit>0,
    ensures safe(&out.0,&out.1@),!out.0.closed,out.0.fifo@.len()==0,
        out.0.log@.rl==Map::<u128,nat>::empty(),out.0.log@.wl==Map::<u128,nat>::empty(),
        out.0.log@.private==Map::<nat,PPtr<T>>::empty(),
{
    let q=Channel::empty(limit);
    let tracked rights=Rights{private:Map::tracked_empty(),fifo:Seq::tracked_empty()};
    assert(q.log@.private.dom() =~= rights.private.dom());
    (q,Tracked(rights))
}

fn new_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    value:T,Ghost(f):Ghost<nat>)->(out:Suspended<PPtr<T>,true>)
    requires safe(old(q),old(r)),!old(r).private.contains_key(f),assigned(old(q).log@.wl,f,None),
    ensures old(q).readers@==final(q).readers@,old(q).writers@==final(q).writers@,
        final(q).closed==old(q).closed,
        out.role.ticket.is_none(),out.payload.is_some(),
        final(q).log@.private==old(q).log@.private.insert(f,out.payload.unwrap()),
        final(q).log@.rl==old(q).log@.rl,final(q).log@.wl==old(q).log@.wl,
        safe(final(q),final(r)),final(q).owns(f,out),
        final(r).private.contains_key(f),final(r).private[f].value()==value,
        final(r).fifo==old(r).fifo,
{
    let (ptr,Tracked(right))=PPtr::new(value);
    let state=q.begin_offer(ptr,Ghost(f));
    proof {
        r.private.tracked_insert(f,right);
        assert(q.log@.private.dom() =~= r.private.dom());
    }
    state
}

fn poll_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:&mut Suspended<PPtr<T>,true>,wake:W,waited:bool,Ghost(f):Ghost<nat>)
    ->(out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires safe(old(q),old(r)),old(q).owns(f,*old(state)),
            may_poll(old(q).writers@,old(state).role.ticket,old(q).wn,old(q).closed,old(q).fifo@.len(),old(q).limit,true),
        !waited ==> old(state).role.ticket.is_none() &&
            (old(q).closed || old(q).fifo@.len()<old(q).limit),
    ensures watch_change(old(q).writers@,final(q).writers@,final(state).role.ticket,Some(wake),out.1,out.3),
        removal(old(q).readers@,final(q).readers@,out.2),out.0.is_none() ==> out.2.is_none(),
        final(q).closed==old(q).closed,
        advances(old(q).log@.wl,f,old(state).role.ticket,final(state).role.ticket),
        final(q).log@.wl==update(old(q).log@.wl,f,old(state).role.ticket,final(state).role.ticket),
        final(q).log@.rl==old(q).log@.rl,
        final(q).log@.private==if out.0.is_some(){old(q).log@.private.remove(f)}else{old(q).log@.private},
        safe(final(q),final(r)),
        out.0.is_some() && out.0.unwrap().is_err() ==> old(q).closed,
        old(q).closed ==> out.0==Some(Err::<(),T>(old(r).private[f].value())),
        out.0.is_some()==final(state).role.ticket.is_none(),
        out.0.is_some()==(!queued(old(q).writers@,old(state).role.ticket)
            && (old(q).closed || old(q).fifo@.len()<old(q).limit)),
        out.0.is_none() ==> queued(final(q).writers@,final(state).role.ticket),
        match out.0 {
            None=>final(q).owns(f,*final(state)) && *final(r)==*old(r),
            Some(Ok(()))=>final(r).fifo==old(r).fifo.push(old(r).private[f]) &&
                final(r).private==old(r).private.remove(f),
            Some(Err(v))=>old(r).private[f].value()==v && final(r).fifo==old(r).fifo &&
                final(r).private==old(r).private.remove(f),
        },
{
    assert(r.private.contains_key(f));
    let (reply,old_wake,reader,writer)=q.send_turn(state,wake,waited,Ghost(f));
    let result=match reply {
        None=>None,
        Some(result)=>{
            let tracked right=r.private.tracked_remove(f);
            proof {assert(q.log@.private.dom() =~= r.private.dom());}
            match result {
                Ok(())=>{
                    proof {
                        r.fifo.tracked_push(right);
                        assert forall|i:int| #![trigger r.fifo[i]] 0<=i<r.fifo.len() implies
                            r.fifo[i].pptr()==q.fifo@[i] && r.fifo[i].is_init() by {
                            if i<old(r).fifo.len() {assert(old(r).fifo[i].pptr()==old(q).fifo@[i]);}
                        }
                    }
                    Some(Ok(()))
                }
                Err(ptr)=>Some(Err(ptr.into_inner(Tracked(right)))),
            }
        }
    };
    (result,old_wake,reader,writer)
}

fn cancel_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:Suspended<PPtr<T>,true>,Ghost(f):Ghost<nat>)->(out:(T,Option<W>,Option<(u128,W)>))
    requires safe(old(q),old(r)),old(q).owns(f,state),
    ensures watch_change(old(q).writers@,final(q).writers@,state.role.ticket,None,out.1,out.2),
        old(q).readers@==final(q).readers@,
        final(q).closed==old(q).closed,
        advances(old(q).log@.wl,f,state.role.ticket,None),
        final(q).log@.wl==update(old(q).log@.wl,f,state.role.ticket,None),
        final(q).log@.rl==old(q).log@.rl,
        final(q).log@.private==old(q).log@.private.remove(f),
        safe(final(q),final(r)),out.0==old(r).private[f].value(),
        final(r).fifo==old(r).fifo,final(r).private==old(r).private.remove(f),
{
    assert(r.private.contains_key(f));
    let (ptr,old_wake,forward)=q.cancel_offer(state,Ghost(f));
    let tracked right=r.private.tracked_remove(f);
    assert(q.log@.private.dom() =~= r.private.dom());
    (ptr.into_inner(Tracked(right)),old_wake,forward)
}

fn poll_receive<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:&mut Suspended<(),false>,wake:W,Ghost(f):Ghost<nat>)
    ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
    requires safe(old(q),old(r)),old(state).payload.is_some(),
            may_poll(old(q).readers@,old(state).role.ticket,old(q).rn,old(q).closed,old(q).fifo@.len(),old(q).limit,false),
        assigned(old(q).log@.rl,f,old(state).role.ticket),
    ensures watch_change(old(q).readers@,final(q).readers@,final(state).role.ticket,Some(wake),out.1,None),
        removal(old(q).writers@,final(q).writers@,out.2),out.0.is_none() ==> out.2.is_none(),
        final(q).closed==old(q).closed,
        advances(old(q).log@.rl,f,old(state).role.ticket,final(state).role.ticket),
        final(q).log@.rl==update(old(q).log@.rl,f,old(state).role.ticket,final(state).role.ticket),
        final(q).log@.wl==old(q).log@.wl,
        final(q).log@.private==old(q).log@.private,
        safe(final(q),final(r)),final(r).private==old(r).private,
        out.0.is_some()==final(state).role.ticket.is_none(),
        out.0.is_some()==(!queued(old(q).readers@,old(state).role.ticket)
            && (old(q).closed || old(q).fifo@.len()>0)),
        out.0.is_none() ==> queued(final(q).readers@,final(state).role.ticket),
        match out.0 {
            None=>final(r).fifo==old(r).fifo && final(state).payload.is_some(),
            Some(None)=>final(r).fifo==old(r).fifo && old(r).fifo.len()==0,
            Some(Some(v))=>old(r).fifo.len()>0 && old(r).fifo[0].value()==v &&
                final(r).fifo==old(r).fifo.drop_first(),
        },
{
    let (reply,old_wake,writer)=q.receive_turn(state,wake,Ghost(f));
    let result=match reply {
        None=>None,
        Some(None)=>Some(None),
        Some(Some(ptr))=>{
            let tracked right=r.fifo.tracked_pop_front();
            proof {
                assert forall|i:int| #![trigger r.fifo[i]] 0<=i<r.fifo.len() implies
                    r.fifo[i].pptr()==q.fifo@[i] && r.fifo[i].is_init() by {
                    assert(old(r).fifo[i+1].pptr()==old(q).fifo@[i+1]);
                }
            }
            Some(Some(ptr.into_inner(Tracked(right))))
        }
    };
    (result,old_wake,writer)
}

// Caller owns the detached batch. Reclaim every initialized witness in
// FIFO order after releasing the collection lock.
fn release_values<T>(mut detached:VecDeque<PPtr<T>>,Tracked(r):Tracked<&mut Seq<PointsTo<T>>>)
    ->(out:Vec<T>)
    requires matches_fifo(detached@,*old(r)),
    ensures final(r).len()==0,out@==view_values(*old(r)),
{
    let mut values=Vec::new();
    while detached.len()>0
        invariant matches_fifo(detached@,*r),
            values@+view_values(*r)==view_values(*old(r)),
        decreases detached.len(),
    {
        let ghost prior=*r;
        let ghost before=detached@;
        let ptr=detached.pop_front().unwrap();
        let tracked right=r.tracked_pop_front();
        values.push(ptr.into_inner(Tracked(right)));
        proof {
            assert forall|i:int| #![trigger r[i]] 0<=i<r.len() implies
                r[i].pptr()==detached@[i] && r[i].is_init() by {
                assert(prior[i+1].pptr()==before[i+1]);
            }
            assert(view_values(prior) =~= seq![right.value()]+view_values(*r));
            assert(values@+view_values(*r) =~= view_values(*old(r)));
        }
    }
    assert(values@ =~= view_values(*old(r)));
    values
}

fn take_batch<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>)
    ->(out:(Vec<T>,Option<(u128,W)>))
    requires safe(old(q),old(r)),
    ensures removal(old(q).writers@,final(q).writers@,out.1),old(q).readers@==final(q).readers@,
        final(q).closed==old(q).closed,
        final(q).log@.rl==old(q).log@.rl,final(q).log@.wl==old(q).log@.wl,
        final(q).log@.private==old(q).log@.private,
        safe(final(q),final(r)),final(r).private==old(r).private,
        final(r).fifo.len()==0,out.0@==view_values(old(r).fifo),
{
    let mut detached=VecDeque::new();
    let (_,writer)=q.batch_turn(&mut detached);
    let values=release_values(detached,Tracked(&mut r.fifo));
    (values,writer)
}

fn seal<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,discard:bool)
    ->(out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<Vec<T>>))
    requires safe(old(q),old(r)),
    ensures detached_maps(old(q).readers@,old(q).writers@,out.0),
        out.0.is_some()==!old(q).closed,
        final(q).log@.rl==old(q).log@.rl,final(q).log@.wl==old(q).log@.wl,
        final(q).log@.private==old(q).log@.private,
        safe(final(q),final(r)),final(q).closed,final(r).private==old(r).private,
        if discard {
            final(r).fifo.len()==0 && out.1.is_some() && out.1.unwrap()@==view_values(old(r).fifo)
        } else {final(r).fifo==old(r).fifo && out.1.is_none()},
{
    let (observers,detached)=q.seal_turn(discard);
    let values=match detached {
        Some(batch)=>Some(release_values(batch,Tracked(&mut r.fifo))),
        None=>None,
    };
    (observers,values)
}

fn cancel_receive<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&Rights<T>>,
    state:Suspended<(),false>,Ghost(f):Ghost<nat>)->(out:(Option<W>,Option<(u128,W)>))
    requires safe(old(q),r),assigned(old(q).log@.rl,f,state.role.ticket),
    ensures watch_change(old(q).readers@,final(q).readers@,state.role.ticket,None,out.0,out.1),
        old(q).writers@==final(q).writers@,
        final(q).closed==old(q).closed,
        advances(old(q).log@.rl,f,state.role.ticket,None),
        final(q).log@.rl==update(old(q).log@.rl,f,state.role.ticket,None),
        final(q).log@.wl==old(q).log@.wl,
        final(q).log@.private==old(q).log@.private,
        safe(final(q),r),final(q).fifo@==old(q).fifo@,out.0.is_some() ==> out.1.is_none(),
{
    q.cancel_receive(state,Ghost(f))
}

proof fn no_outstanding_rights<T,W>(q:&Channel<PPtr<T>,W>,r:&Rights<T>)
    requires safe(q,r),q.closed,q.fifo@.len()==0,q.log@.private.is_empty(),
    ensures r.fifo.len()==0,r.private.is_empty(),
        q.log@.offered==q.log@.delivered.len()+q.log@.discarded.len()
            +q.log@.returned.len()+q.log@.cancelled.len(),
{
    q.reconciled();
    assert(r.private =~= Map::<nat,PointsTo<T>>::empty());
}
}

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
