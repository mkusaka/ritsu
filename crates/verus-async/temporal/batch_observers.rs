// Common ordered dispatch for one or two detached registration maps.
// Prefix validation and payload representation are supplied by the caller.
verus! {
fn next_slot<W>(q:&mut Callbacks<W>,Tracked(r):Tracked<&mut WakeRights<W>>)
    ->(out:(u128,W))
    requires btree_map_wf(old(q)),!old(q)@.is_empty(),witnesses(old(q)@,*old(r)),
    ensures btree_map_wf(final(q)),witnesses(final(q)@,*final(r)),
        final(q)@==old(q)@.remove(out.0),old(q)@.contains_key(out.0),
        final(q)@.dom().len()+1==old(q)@.dom().len(),
        forall|k:u128| #[trigger] old(q)@.contains_key(k) ==> out.0<=k,
        *final(r)==old(r).remove(out.0),
        old(r).contains_key(out.0),out.1==old(r)[out.0].value(),
{
    let (k,entry)=extract(q).unwrap();
    assert(old(r).remove(k).dom() =~= q@.dom());
    let tracked owner=r.tracked_remove(k);
    (k,entry.into_inner(Tracked(owner)))
}

spec fn dispatch_view<W>(r:&Callbacks<W>,w:&Callbacks<W>,calling:bool,failed:bool,guarded:bool)->Dispatch {
    Dispatch{reads:r@.dom().len(),writes:w@.dom().len(),calling,failed,guarded}
}

spec fn smallest<W>(slots:Map<u128,W>,id:u128)->bool {
    forall|k:u128| #[trigger] slots.contains_key(k) ==> id<=k
}

fn pull<W>(r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    Ghost(failed):Ghost<bool>,Ghost(guarded):Ghost<bool>)->(out:(u128,W))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),
        witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        !old(r)@.is_empty() || !old(w)@.is_empty(),
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),
        witnesses(final(r)@,*final(rr)),witnesses(final(w)@,*final(wr)),
        dispatch_view(final(r),final(w),true,failed,guarded)
            ==advance_dispatch(dispatch_view(old(r),old(w),false,failed,guarded),false,true),
        ({
            let read=!old(r)@.is_empty();
            let slots=if read {old(r)@}else{old(w)@};
            let source=if read {*old(rr)}else{*old(wr)};
            &&& slots.contains_key(out.0)
            &&& smallest(slots,out.0)
            &&& source.contains_key(out.0)
            &&& out.1==source[out.0].value()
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

proof fn no_wake_rights<W>(r:&Callbacks<W>,w:&Callbacks<W>,rr:WakeRights<W>,wr:WakeRights<W>,
    calling:bool,failed:bool,guarded:bool)
    requires witnesses(r@,rr),witnesses(w@,wr),work(dispatch_view(r,w,calling,failed,guarded))==0,
    ensures rr.is_empty(),wr.is_empty(),!calling,r@.is_empty(),w@.is_empty(),
{
    assert(rr.dom() =~= Set::<u128>::empty());
    assert(wr.dom() =~= Set::<u128>::empty());
}
}

// The adapter returns None or a caught panic. Reentrant activity can
// mutate the live registry, but cannot borrow the detached iterators.
verus! {
fn dispatch_one<W,F,A:Fn(W)->Option<F>>(r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    saved:&mut Option<F>,guarded:bool,invoke:A)
    ->(out:(u128,Option<F>,Ghost<Option<F>>))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),
        witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        !old(r)@.is_empty() || !old(w)@.is_empty(),
        forall|observer:W| #[trigger] invoke.requires((observer,)),
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),
        witnesses(final(r)@,*final(rr)),witnesses(final(w)@,*final(wr)),
        ({
            let from_reader=!old(r)@.is_empty();
            let rights=if from_reader {*old(rr)} else {*old(wr)};
            let before=dispatch_view(old(r),old(w),false,old(saved).is_some(),guarded);
            let during=advance_dispatch(before,false,true);
            let after=dispatch_view(final(r),final(w),false,final(saved).is_some(),guarded);
            &&& rights.contains_key(out.0) && smallest(rights,out.0)
            &&& invoke.ensures((rights[out.0].value(),),out.2@)
            &&& if from_reader {
                *final(rr)==old(rr).remove(out.0) && *final(wr)==*old(wr)
            } else {
                *final(wr)==old(wr).remove(out.0) && *final(rr)==*old(rr)
            }
            &&& after==advance_dispatch(during,out.2@.is_some(),false)
            &&& work(after)+2==work(before)
            &&& if guarded || old(saved).is_some() {
                *final(saved)==*old(saved) && out.1==out.2@
            } else {
                *final(saved)==out.2@ && out.1.is_none()
            }
        }),
{
    let ghost failed=old(saved).is_some();
    let (id,observer)=pull(r,w,Tracked(rr),Tracked(wr),Ghost(failed),Ghost(guarded));
    let ghost during=dispatch_view(r,w,true,failed,guarded);
    let fault=invoke(observer);
    let ghost outcome=fault;
    let discard=callback_return(saved,fault,guarded,Ghost(during));
    proof {
        if !old(r)@.is_empty() {
            assert(old(r)@.dom().len()>0);
            assert forall|k:u128| #[trigger] old(rr).contains_key(k) implies id<=k by {
                assert(old(r)@.contains_key(k));
            }
        } else {
            assert(old(w)@.dom().len()>0);
            assert forall|k:u128| #[trigger] old(wr).contains_key(k) implies id<=k by {
                assert(old(w)@.contains_key(k));
            }
        }
    }
    (id,discard,Ghost(outcome))
}
}

verus! {
// A callback is indexed by side and ticket, not by Waker equivalence.
// Log one receipt even if the adapter reports a failure.
type ReceiptLog<F>=Map<(bool,u128),Option<F>>;

#[verifier::prophetic]
spec fn recorded_visits<W,F,A:Fn(W)->Option<F>>(
    start:WakeRights<W>,remaining:WakeRights<W>,reader:bool,log:ReceiptLog<F>,invoke:A)->bool {
    &&& remaining.dom().subset_of(start.dom())
    &&& forall|k:u128| #[trigger] start.contains_key(k) ==> {
        if remaining.contains_key(k) {
            remaining[k]==start[k] && !log.contains_key((reader,k))
        } else {
            log.contains_key((reader,k)) && invoke.ensures((start[k].value(),),log[(reader,k)])
        }
    }
}

// Readers precede writers. A ticket number may appear on both sides.
type VisitKey=(bool,u128);

spec fn earlier_visit(a:VisitKey,b:VisitKey)->bool {
    if a.0==b.0 {a.1<b.1} else {a.0}
}

#[verifier::prophetic]
spec fn call_disposition<F,D:Fn(F)>(log:ReceiptLog<F>,saved:Option<F>,primary:Option<VisitKey>,
    guarded:bool,dispose:D)->bool {
    &&& guarded ==> saved.is_none()
    &&& saved.is_some()==primary.is_some()
    &&& primary.is_some() ==> log.contains_key(primary.unwrap()) && log[primary.unwrap()]==saved
    &&& forall|e:VisitKey| #[trigger] log.contains_key(e) ==>
        log[e].is_some() && primary!=Some(e) ==> {
            &&& guarded || (primary.is_some() && earlier_visit(primary.unwrap(),e))
            &&& dispose.ensures((log[e].unwrap(),),())
        }
}

spec fn before_tail<W>(primary:Option<VisitKey>,rr:WakeRights<W>,wr:WakeRights<W>)->bool {
    primary.is_some() ==> {
        &&& forall|k:u128| #[trigger] rr.contains_key(k) ==> earlier_visit(primary.unwrap(),(true,k))
        &&& forall|k:u128| #[trigger] wr.contains_key(k) ==> earlier_visit(primary.unwrap(),(false,k))
    }
}

fn dispatch_all<W,F,A:Fn(W)->Option<F> + Copy,D:Fn(F)>(
    r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    guarded:bool,invoke:A,dispose:D)->(out:(Option<F>,Ghost<ReceiptLog<F>>,Ghost<Option<VisitKey>>))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),
        witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        forall|observer:W| #[trigger] invoke.requires((observer,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),
        final(r)@.is_empty(),final(w)@.is_empty(),final(rr).is_empty(),final(wr).is_empty(),
        recorded_visits(*old(rr),*final(rr),true,out.1@,invoke),
        recorded_visits(*old(wr),*final(wr),false,out.1@,invoke),
        out.1@.dom().len()==old(rr).dom().len()+old(wr).dom().len(),
        guarded ==> out.0.is_none(),call_disposition(out.1@,out.0,out.2@,guarded,dispose),
{
    let mut saved:Option<F>=None;
    let ghost mut log:ReceiptLog<F>=Map::empty();
    let ghost mut primary:Option<VisitKey>=None;
    while !r.is_empty() || (!cfg!(skip_detached_writers) && !w.is_empty())
        invariant
            btree_map_wf(r),btree_map_wf(w),witnesses(r@,*rr),witnesses(w@,*wr),
            recorded_visits(*old(rr),*rr,true,log,invoke),
            recorded_visits(*old(wr),*wr,false,log,invoke),
            log.dom().len()+rr.dom().len()+wr.dom().len()==old(rr).dom().len()+old(wr).dom().len(),
            call_disposition(log,saved,primary,guarded,dispose),before_tail(primary,*rr,*wr),
            forall|observer:W| #[trigger] invoke.requires((observer,)),
            forall|f:F| #[trigger] dispose.requires((f,)),
        decreases rr.dom().len()+wr.dom().len(),
    {
        let ghost from_reader=!r@.is_empty();
        let ghost before_r=*rr;
        let ghost before_w=*wr;
        let ghost prior=saved;
        let (k,secondary,fault)=dispatch_one(r,w,Tracked(rr),Tracked(wr),&mut saved,guarded,invoke);
        let ghost discarded=secondary;
        if !cfg!(leak_secondary_control) {
            if let Some(payload)=secondary {dispose(payload);}
        }
        proof {
            let visit=(from_reader,k);
            if from_reader {
                assert(before_r.contains_key(k));
                assert(old(rr).contains_key(k));
                assert(before_r[k]==old(rr)[k]);
                assert(rr.dom() =~= before_r.dom().remove(k));
            } else {
                assert(before_w.contains_key(k));
                assert(old(wr).contains_key(k));
                assert(before_w[k]==old(wr)[k]);
                assert(wr.dom() =~= before_w.dom().remove(k));
            }
            assert(!log.contains_key((from_reader,k)));
            let next=log.insert((from_reader,k),fault@);
            assert(next.dom() =~= log.dom().insert((from_reader,k)));
            assert(next.dom().len()==log.dom().len()+1);
            assert(recorded_visits(*old(rr),*rr,true,next,invoke));
            assert(recorded_visits(*old(wr),*wr,false,next,invoke));
            let prior_key=primary;
            if prior.is_none() && saved.is_some() {
                primary=Some(visit);
                if from_reader {
                    assert(smallest(before_r,k));
                } else {
                    assert(smallest(before_w,k));
                    assert(before_r.is_empty());
                }
            }
            assert(before_tail(primary,*rr,*wr));
            assert forall|e:VisitKey| #[trigger] next.contains_key(e)
                && next[e].is_some() && primary!=Some(e) implies {
                    &&& guarded || (primary.is_some() && earlier_visit(primary.unwrap(),e))
                    &&& dispose.ensures((next[e].unwrap(),),())
                } by {
                if e==visit {
                    assert(discarded==next[e]);
                    assert(dispose.ensures((discarded.unwrap(),),()));
                } else {
                    assert(log.contains_key(e));
                    assert(log[e]==next[e]);
                    assert(prior_key!=Some(e));
                    assert(guarded || prior_key.is_some());
                }
            }
            assert(call_disposition(next,saved,primary,guarded,dispose));
            log=next;
        }
    }
    assert(w@.is_empty());
    proof {no_wake_rights(r,w,*rr,*wr,false,saved.is_some(),guarded);}
    (saved,Ghost(log),Ghost(primary))
}
}
