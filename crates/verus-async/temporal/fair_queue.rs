// Open bounded queue from first registration. Count live keys up to
// the target and follow the selection phase of the oldest live ticket.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress { include!("role_progress.rs"); }
mod quota { include!("../proofs/budget.rs"); }


// Reuse the full registration body and its checked contract. The
// wrapper exposes just the two paths that do not own a selected turn.
mod registrations {
    include!("../../ritsu/proofs/subscription.rs");
    verus! {
    pub(super) fn pending<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
        ticket:&mut Option<u128>,wake:W,ready:bool)->(out:Option<W>)
        requires btree_map_wf(old(waiting)),
            forall|k:u128| #[trigger] old(waiting)@.contains_key(k) ==> k<*old(next),
            if old(ticket).is_some() {old(waiting)@.contains_key(old(ticket).unwrap())}
            else {!ready && *old(next)<u128::MAX},
        ensures btree_map_wf(final(waiting)),
            forall|k:u128| #[trigger] final(waiting)@.contains_key(k) ==> k<*final(next),
            if old(ticket).is_some() {
                let id=old(ticket).unwrap();
                &&& *final(ticket)==*old(ticket) && *final(next)==*old(next)
                &&& out==Some(old(waiting)@[id])
                &&& final(waiting)@==old(waiting)@.insert(id,wake)
            } else {
                &&& *final(ticket)==Some(*old(next)) && *final(next)==*old(next)+1
                &&& out.is_none()
                &&& final(waiting)@==old(waiting)@.insert(*old(next),wake)
            },
    {
        let (grant,retired)=poll_retry(waiting,next,ticket,wake,ready);
        assert(!grant);
        retired
    }
    }
}

// A whole-queue receive may take an item reserved for a selected
// reader. A finite interference bound belongs only to the history.
// The runtime has neither a swap counter nor an extra allocation.
mod batch_transfer {
    include!("../../ritsu/proofs/channel.rs");
    verus! {
    pub(super) fn swap<T>(fifo:&mut VecDeque<T>,out:&mut VecDeque<T>)
        requires old(fifo)@.len()>0,old(out)@.len()==0,
        ensures final(out)@==old(fifo)@,final(fifo)@.len()==0,
    {
        let ok=detach_batch(fifo,out);
        assert(ok);
    }
    }
}

// Use the production deposit/accept bodies to connect reader service to
// writer acknowledgement and the concrete FIFO offer taken at the cut.
mod live_offer {
    include!("../../ritsu/proofs/rendezvous.rs");
    use super::{Claims,claim_table};
    use verus_temporal_logic::defs::*;
    use verus_temporal_logic::rules::*;
    include!("../../ritsu/proofs/support/failure.rs");
    include!("batch_service.rs");
    include!("batch_observers.rs");
    include!("../../ritsu/proofs/shared/visits.rs");
    verus! {
    type Callbacks<W>=BTreeMap<u128,PPtr<W>>;
    type WakeRights<W>=Claims<W>;
    spec fn witnesses<W>(slots:Map<u128,PPtr<W>>,rights:WakeRights<W>)->bool {
        claim_table(slots,rights)
    }

    // A closed channel has detached writer observers, not private offers.
    // An exhausted acknowledgement retains both the ticket and all rights.
    fn acknowledge_owned<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,PPtr<T>>,
        ticket:&mut Option<u128>,wake:W,closed:bool,left:u32,Tracked(r):Tracked<&mut Claims<T>>)
        ->(out:(Option<Result<(),T>>,Option<W>,bool,u32))
        requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),
            old(ticket).is_some(),
            if closed {old(writers)@.is_empty()} else {old(writers)@.dom()==old(offers)@.dom()},
        ensures claim_table(final(offers)@,*final(r)),btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(ticket).is_none()==out.0.is_some(),
            ({
                let id=old(ticket).unwrap();
                let accepted=!old(r).contains_key(id);
                let exhausted=left==0;
                &&& out.3+(if out.0.is_some() {1int} else {0int})==left
                &&& out.2==(exhausted && (accepted || closed))
                &&& out.0.is_some()==(!exhausted && (accepted || closed))
                &&& out.0.is_none() ==> *final(ticket)==*old(ticket) && *final(r)==*old(r)
                &&& if accepted || closed {
                    &&& final(writers)@==old(writers)@ && out.1==Some(wake)
                    &&& if exhausted {
                        final(offers)@==old(offers)@
                    } else if accepted {
                        out.0==Some(Ok::<(),T>(())) && *final(r)==*old(r) && final(offers)@==old(offers)@
                    } else {
                        &&& out.0==Some(Err::<(),T>(old(r)[id].value()))
                        &&& *final(r)==old(r).remove(id)
                        &&& final(offers)@==old(offers)@.remove(id)
                    }
                } else {
                    &&& final(writers)@==old(writers)@.insert(id,wake)
                    &&& final(offers)@==old(offers)@ && out.1==Some(old(writers)@[id])
                }
            }),
    {
        let id=ticket.unwrap();
        let exhausted=left==0;
        let terminal=!offers.contains_key(&id) || closed;
        let after=if terminal && !exhausted {super::quota::charge(left).0} else {left};
        let (out,observer,deferred)=acknowledge(writers,offers,ticket,wake,closed,exhausted);
        let result=match out {
            None=>None,
            Some(Ok(()))=>Some(Ok(())),
            Some(Err(ptr))=>{
                assert(closed && !exhausted && old(offers)@.contains_key(id));
                assert(r.contains_key(id));
                let tracked right=r.tracked_remove(id);
                proof {
                    assert(r.dom() =~= offers@.dom());
                    assert forall|k:u128| #[trigger] r.contains_key(k) implies
                        r[k].is_init() && r[k].pptr()==offers@[k] by {assert(old(r).contains_key(k));}
                }
                Some(Err(ptr.into_inner(Tracked(right))))
            },
        };
        (result,observer,deferred,after)
    }

    // Repoll an unmatched offer even at zero budget. The old observer
    // belongs to the caller before retirement can run arbitrary code.
    fn refresh_registered<T,W>(writers:&mut Callbacks<W>,offers:&mut BTreeMap<u128,PPtr<T>>,
        id:u128,wake:W,Tracked(r):Tracked<&mut Claims<T>>,Tracked(wr):Tracked<&mut Claims<W>>)
        ->(old_wake:W)
        requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),
            claim_table(old(offers)@,*old(r)),claim_table(old(writers)@,*old(wr)),
            old(writers)@.dom()==old(offers)@.dom(),old(r).contains_key(id),
        ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            claim_table(final(offers)@,*final(r)),claim_table(final(writers)@,*final(wr)),
            final(writers)@.dom()==old(writers)@.dom(),final(offers)@==old(offers)@,*final(r)==*old(r),
            final(wr).contains_key(id),final(wr)[id].value()==wake,old_wake==old(wr)[id].value(),
            final(wr).remove(id)==old(wr).remove(id),final(writers)@.remove(id)==old(writers)@.remove(id),
    {
        let mut ticket=Some(id);
        let (p,Tracked(owner))=PPtr::new(wake);
        let (answer,retired,yielded,left)=acknowledge_owned(writers,offers,&mut ticket,p,
            false,0,Tracked(&mut *r));
        assert(!yielded && answer.is_none() && ticket==Some(id) && left==0);
        assert(wr.contains_key(id));
        let tracked stale=wr.tracked_remove(id);
        proof {
            wr.tracked_insert(id,owner);
            assert(writers@.dom() =~= old(writers)@.dom());
            assert(wr.dom() =~= writers@.dom());
            assert(wr.remove(id) =~= old(wr).remove(id));
            assert(writers@.remove(id) =~= old(writers)@.remove(id));
            assert forall|k:u128| #[trigger] wr.contains_key(k) implies
                wr[k].is_init() && wr[k].pptr()==writers@[k] by {
                if k!=id {assert(old(wr).contains_key(k));}
            }
        }
        retired.unwrap().into_inner(Tracked(stale))
    }

    // A stale waker destructor can call try_recv before it panics.
    // The minimum offer must then wake its replacement exactly once.
    fn reentrant_take<T,W,A:Fn(W)>(writers:&mut Callbacks<W>,offers:&mut BTreeMap<u128,PPtr<T>>,
        id:u128,wake:W,used:usize,reserved:usize,invoke:A,
        Tracked(r):Tracked<&mut Claims<T>>,Tracked(wr):Tracked<&mut Claims<W>>)
        ->(out:(W,T))
        requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),
            claim_table(old(offers)@,*old(r)),claim_table(old(writers)@,*old(wr)),
            old(writers)@.dom()==old(offers)@.dom(),old(r).contains_key(id),
            old(offers)@.dom().len()==used,used>reserved,
            forall|k:u128| #[trigger] old(writers)@.contains_key(k) ==> id<=k,
            invoke.requires((wake,)),
        ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            claim_table(final(offers)@,*final(r)),claim_table(final(writers)@,*final(wr)),
            final(writers)@==old(writers)@.remove(id),final(offers)@==old(offers)@.remove(id),
            *final(r)==old(r).remove(id),*final(wr)==old(wr).remove(id),
            out.0==old(wr)[id].value(),out.1==old(r)[id].value(),invoke.ensures((wake,),()),
    {
        let stale=refresh_registered(writers,offers,id,wake,Tracked(&mut *r),Tracked(&mut *wr));
        let ghost table=writers@;
        let available=super::unreserved(used,reserved);
        assert(available>0);
        let (observer,ptr)=take(writers,offers);
        proof {
            let k=choose|k:u128| {
                &&& table.contains_key(k) && (observer,ptr)==(table[k],old(offers)@[k])
                &&& writers@==#[trigger] table.remove(k) && offers@==old(offers)@.remove(k)
                &&& forall|j:u128| #[trigger] table.contains_key(j) ==> k<=j
            };
            assert(table.contains_key(id));
            assert(old(writers)@.contains_key(k));
            assert(k==id);
        }
        let tracked owner=r.tracked_remove(id);
        let tracked signal=wr.tracked_remove(id);
        proof {
            assert(r.dom() =~= offers@.dom());
            assert(wr.dom() =~= writers@.dom());
            assert forall|k:u128| #[trigger] r.contains_key(k) implies
                r[k].is_init() && r[k].pptr()==offers@[k] by {assert(old(r).contains_key(k));}
            assert forall|k:u128| #[trigger] wr.contains_key(k) implies
                wr[k].is_init() && wr[k].pptr()==writers@[k] by {assert(old(wr).contains_key(k));}
        }
        let value=ptr.into_inner(Tracked(owner));
        invoke(observer.into_inner(Tracked(signal)));
        (stale,value)
    }

    // Keep the detached observer batches outstanding while the original
    // sender is polled twice. The first acknowledgement has no budget.
    fn seal_then_acknowledge<T,W>(writers:&mut BTreeMap<u128,W>,readers:&mut BTreeMap<u128,W>,
        offers:&mut BTreeMap<u128,PPtr<T>>,ticket:&mut Option<u128>,first:W,second:W,
        Tracked(r):Tracked<&mut Claims<T>>)
        ->(out:(BTreeMap<u128,W>,BTreeMap<u128,W>,W,W,Result<(),T>))
        requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),
            btree_map_wf(old(readers)),btree_map_wf(old(offers)),old(ticket).is_some(),
            old(writers)@.dom()==old(offers)@.dom(),
        ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(readers)@.is_empty(),final(writers)@.is_empty(),final(ticket).is_none(),
            btree_map_wf(&out.0),btree_map_wf(&out.1),
            out.0@==old(readers)@,out.1@==old(writers)@,out.2==first,out.3==second,
            claim_table(final(offers)@,*final(r)),({
                let id=old(ticket).unwrap();
                &&& if old(r).contains_key(id) {
                    &&& out.4==Err::<(),T>(old(r)[id].value()) && *final(r)==old(r).remove(id)
                    &&& final(offers)@==old(offers)@.remove(id)
                } else {
                    &&& out.4==Ok::<(),T>(()) && *final(r)==*old(r)
                    &&& final(offers)@==old(offers)@
                }
            }),
    {
        let a=detach(readers);
        let b=detach(writers);
        let (pending,unused,yielded,left)=acknowledge_owned(writers,offers,ticket,first,true,0,Tracked(r));
        assert(left==0);
        assert(yielded && pending.is_none() && *ticket==*old(ticket));
        assert(*r==*old(r) && offers@==old(offers)@);
        let (answer,retired,_,remaining)=acknowledge_owned(writers,offers,ticket,second,true,1,Tracked(r));
        assert(remaining==0);
        (a,b,unused.unwrap(),retired.unwrap(),answer.unwrap())
    }

    // Both key spaces start at zero. Keep their permissions separate,
    // even for equivalent observers with the same numeric ticket.
    fn seal_receipts<T,W>(writers:&mut BTreeMap<u128,PPtr<W>>,readers:&mut BTreeMap<u128,PPtr<W>>,
        offers:&mut BTreeMap<u128,PPtr<T>>,ticket:&mut Option<u128>,first:W,second:W,
        Tracked(r):Tracked<&mut Claims<T>>,Tracked(rr):Tracked<Claims<W>>,Tracked(wr):Tracked<Claims<W>>)
        ->(out:(BTreeMap<u128,PPtr<W>>,BTreeMap<u128,PPtr<W>>,Tracked<Claims<W>>,Tracked<Claims<W>>,
            W,W,Result<(),T>))
        requires claim_table(old(offers)@,*old(r)),claim_table(old(readers)@,rr),
            claim_table(old(writers)@,wr),btree_map_wf(old(writers)),btree_map_wf(old(readers)),
            btree_map_wf(old(offers)),old(ticket).is_some(),old(writers)@.dom()==old(offers)@.dom(),
        ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(readers)@.is_empty(),final(writers)@.is_empty(),final(ticket).is_none(),
            btree_map_wf(&out.0),btree_map_wf(&out.1),out.0@==old(readers)@,out.1@==old(writers)@,
            out.2@==rr,out.3@==wr,claim_table(out.0@,out.2@),claim_table(out.1@,out.3@),
            out.4==first,out.5==second,claim_table(final(offers)@,*final(r)),
            work(dispatch_view(&out.0,&out.1,false,false,false))==2*(rr.dom().len()+wr.dom().len()),
            ({
                let id=old(ticket).unwrap();
                &&& if old(r).contains_key(id) {
                    &&& out.6==Err::<(),T>(old(r)[id].value()) && *final(r)==old(r).remove(id)
                    &&& out.3@.contains_key(id) && out.3@[id].value()==wr[id].value()
                } else {
                    &&& out.6==Ok::<(),T>(()) && *final(r)==*old(r) && !out.3@.contains_key(id)
                }
            }),
    {
        let (p,Tracked(g))=PPtr::new(first);
        let (q,Tracked(h))=PPtr::new(second);
        let (a,b,u,v,result)=seal_then_acknowledge(writers,readers,offers,ticket,p,q,Tracked(r));
        let first=u.into_inner(Tracked(g));
        let second=v.into_inner(Tracked(h));
        (a,b,Tracked(rr),Tracked(wr),first,second,result)
    }

    // The sender may complete both its deferred and its admitted polls
    // before either detached observer runs. Its offer right remains
    // independent of a reader callback reporting a panic.
    fn dispatch_after_ack<T,W,F,A:Fn(W)->Option<F> + Copy,D:Fn(F)>(
        writers:&mut Callbacks<W>,readers:&mut Callbacks<W>,
        offers:&mut BTreeMap<u128,PPtr<T>>,ticket:&mut Option<u128>,first:W,second:W,
        Tracked(r):Tracked<&mut Claims<T>>,Tracked(rr):Tracked<Claims<W>>,Tracked(wr):Tracked<Claims<W>>,
        guarded:bool,invoke:A,dispose:D)
        ->(out:(W,W,Result<(),T>,Option<F>,Ghost<ReceiptLog<F>>,Ghost<Option<VisitKey>>))
        requires claim_table(old(offers)@,*old(r)),claim_table(old(readers)@,rr),
            claim_table(old(writers)@,wr),btree_map_wf(old(writers)),btree_map_wf(old(readers)),
            btree_map_wf(old(offers)),old(ticket).is_some(),old(writers)@.dom()==old(offers)@.dom(),
            forall|observer:W| #[trigger] invoke.requires((observer,)),
            forall|f:F| #[trigger] dispose.requires((f,)),
        ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(readers)@.is_empty(),final(writers)@.is_empty(),final(ticket).is_none(),
            out.0==first,out.1==second,claim_table(final(offers)@,*final(r)),
            recorded_visits(rr,Map::empty(),true,out.4@,invoke),
            recorded_visits(wr,Map::empty(),false,out.4@,invoke),
            out.4@.dom().len()==rr.dom().len()+wr.dom().len(),
            call_disposition(out.4@,out.3,out.5@,guarded,dispose),
            ({
                let id=old(ticket).unwrap();
                &&& if old(r).contains_key(id) {
                    &&& out.2==Err::<(),T>(old(r)[id].value()) && *final(r)==old(r).remove(id)
                    &&& wr.contains_key(id) && out.4@.contains_key((false,id))
                    &&& invoke.ensures((wr[id].value(),),out.4@[(false,id)])
                } else {
                    &&& out.2==Ok::<(),T>(()) && *final(r)==*old(r) && !wr.contains_key(id)
                }
            }),
    {
        let (mut a,mut b,Tracked(mut ra),Tracked(mut rb),u,v,result)=
            seal_receipts(writers,readers,offers,ticket,first,second,Tracked(r),Tracked(rr),Tracked(wr));
        let (saved,log,primary)=dispatch_all(&mut a,&mut b,Tracked(&mut ra),Tracked(&mut rb),
            guarded,invoke,dispose);
        assert(ra =~= Map::empty());
        assert(rb =~= Map::empty());
        proof {
            let id=old(ticket).unwrap();
            if old(r).contains_key(id) {
                assert(wr.contains_key(id));
                assert(log@.contains_key((false,id)));
            }
        }
        (u,v,result,saved,log,primary)
    }

    // A first reader, followed by a single offer, its acceptance and
    // the sender's successful acknowledgement. Both callbacks may report
    // failure. No callback can borrow the consumed payload permission.
    #[verifier::rlimit(20)]
    fn first_exchange<T,W,F,A:Fn(W)->Option<F> + Copy,R:Fn(W) + Copy,D:Fn(F) + Copy>(
        value:T,reader:W,writer:W,repoll:W,ack:W,invoke:A,retire:R,dispose:D)
        ->(out:(T,Result<(),T>,Ghost<Option<F>>,Ghost<Option<F>>))
        requires forall|w:W| #[trigger] invoke.requires((w,)),
            forall|w:W| #[trigger] retire.requires((w,)),
            forall|f:F| #[trigger] dispose.requires((f,)),
        ensures out.0==value,out.1==Ok::<(),T>(()),
            invoke.ensures((reader,),out.2@),invoke.ensures((writer,),out.3@),
            out.2@.is_some() ==> dispose.ensures((out.2@.unwrap(),),()),
            out.3@.is_some() ==> dispose.ensures((out.3@.unwrap(),),()),
            retire.ensures((repoll,),()),retire.ensures((ack,),()),
    {
        let mut readers:Callbacks<W>=BTreeMap::new();
        let mut writers:Callbacks<W>=BTreeMap::new();
        let mut offers:BTreeMap<u128,PPtr<T>>=BTreeMap::new();
        let tracked mut rr:Claims<W>=Map::tracked_empty();
        let tracked mut wr:Claims<W>=Map::tracked_empty();
        let tracked mut r:Claims<T>=Map::tracked_empty();
        let mut reader_id=0u128;
        let mut writer_id=0u128;
        let mut ticket=None;
        let ghost empty=Set::<u128>::empty();
        let ghost one=empty.insert(0u128);
        let (ptr,Tracked(right))=PPtr::new(reader);
        let q=super::start_wait(&mut readers,&mut reader_id,&mut ticket,ptr,false,0,0,
            Ghost(empty),Ghost(empty));
        proof {
            rr.tracked_insert(0u128,right);
            assert(readers@.dom() =~= one);
            assert(rr.dom() =~= one);
            assert(super::through(empty,0u128) =~= empty);
            assert(super::through(readers@.dom().union(empty),0u128) =~= q@.live);
            assert(claim_table(readers@,rr));
            assert(claim_table(writers@,wr));
            assert(claim_table(offers@,r));
        }
        let (registered,local)=if cfg!(swap_writer_observer_control) {(repoll,writer)} else {(writer,repoll)};
        let (id,chosen,t,read_fault)=super::dispatch_supply(&mut writers,&mut writer_id,registered,
            &mut offers,Tracked(&mut r),value,&mut readers,0,Tracked(&mut wr),Tracked(&mut rr),
            invoke,dispose,q,Ghost(empty));
        proof {
            assert(wr[id].value()==writer);
            assert(chosen@.is_some());
            let k=chosen@.unwrap().0;
            assert(one.contains(k));
            assert(k==0);
            assert(readers@.dom() =~= empty);
            assert(rr.dom() =~= empty);
            assert(t@.selected =~= one);
            assert(super::through(readers@.dom().union(one),0u128) =~= t@.live);
            assert(super::through(one,0u128) =~= t@.selected);
            assert(super::ahead(empty,0u128) =~= empty);
            assert(r.dom() =~= one);
            assert(wr.dom() =~= one);
        }
        let (received,_,left,key,write_fault)=super::deliver_offer(&mut writers,&mut offers,
            Tracked(&mut r),Tracked(&mut wr),invoke,retire,dispose,&mut readers,ticket.unwrap(),
            local,1,0,1,t,Ghost(one),Ghost(empty));
        proof {
            assert(left==0 && key@.is_some());
            assert(one.contains(key@.unwrap()));
            assert(key@.unwrap()==id);
            assert(r.dom() =~= empty);
            assert(wr.dom() =~= empty);
            assert(writers@.is_empty() && offers@.is_empty());
        }
        let mut pending=Some(id);
        let (p,Tracked(owner))=PPtr::new(ack);
        let (answer,unused,_,remaining)=acknowledge_owned(&mut writers,&mut offers,&mut pending,p,
            false,1,Tracked(&mut r));
        assert(remaining==0 && pending.is_none());
        retire(unused.unwrap().into_inner(Tracked(owner)));
        (received.unwrap(),answer.unwrap(),read_fault,write_fault)
    }

    enum CancelAction<W,T> { Retire(W), Discard(Option<T>) }

    // The offer destructor never forwards a reader. The old observer and
    // pending input leave the maps together, before either destructor runs.
    fn cancel_and_dispose<T,W,F,R:Fn(CancelAction<W,T>)->Outcome<F>,D:Fn(F)>(
        writers:&mut Callbacks<W>,offers:&mut BTreeMap<u128,PPtr<T>>,
        Tracked(r):Tracked<&mut Claims<T>>,Tracked(wr):Tracked<&mut Claims<W>>,
        id:u128,Ghost(s):Ghost<super::Window>,run:R,dispose:D)
        ->(out:(Ghost<super::Window>,Option<F>,Ghost<Seq<Outcome<F>>>))
        requires claim_table(old(offers)@,*old(r)),claim_table(old(writers)@,*old(wr)),
            btree_map_wf(old(writers)),btree_map_wf(old(offers)),
            old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==s.turn.q.available,
            super::valid(s.turn.q),!s.turn.q.writer,!super::done()(s.turn),
            old(r).contains_key(id) && s.turn.q.available==1 && s.turn.q.overdue.contains(s.turn.q.head)
                ==> s.allowance>0,
            forall|action:CancelAction<W,T>| #[trigger] run.requires((action,)),
            forall|f:F| #[trigger] dispose.requires((f,)),
        ensures claim_table(final(offers)@,*final(r)),claim_table(final(writers)@,*final(wr)),
            btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(writers)@==old(writers)@.remove(id),final(offers)@==old(offers)@.remove(id),
            *final(wr)==old(wr).remove(id),*final(r)==old(r).remove(id),
            final(offers)@.dom().len()==out.0@.turn.q.available,super::valid(out.0@.turn.q),
            first_failure(out.2@,out.1),disposed(dispose,out.2@),
            if old(r).contains_key(id) {
                &&& super::revoked(s,out.0@) && old(wr).contains_key(id) && out.2@.len()==2
                &&& run.ensures((CancelAction::Retire(old(wr)[id].value()),),out.2@[0])
                &&& run.ensures((CancelAction::Discard(Some(old(r)[id].value())),),out.2@[1])
            } else {
                &&& out.0@==s && !old(wr).contains_key(id) && out.2@.len()==1
                &&& run.ensures((CancelAction::Discard(None),),out.2@[0])
            },
    {
        let (old_wake,value,after)=super::reclaim_offer(writers,offers,Tracked(r),id,Ghost(s));
        let mut actions:Vec<CancelAction<W,T>>=Vec::new();
        if let Some(ptr)=old_wake {
            assert(wr.contains_key(id));
            let tracked right=wr.tracked_remove(id);
            actions.push(CancelAction::Retire(ptr.into_inner(Tracked(right))));
        } else {
            assert(!wr.contains_key(id));
            assert(*wr =~= old(wr).remove(id));
        }
        proof {
            assert(wr.dom() =~= writers@.dom());
            assert forall|k:u128| #[trigger] wr.contains_key(k) implies
                wr[k].is_init() && wr[k].pptr()==writers@[k] by {assert(old(wr).contains_key(k));}
        }
        actions.push(CancelAction::Discard(value));
        let ghost order=actions@;
        let (saved,log)=visit_all(actions,run,dispose);
        proof {
            earliest(log@);
            assert(run.ensures((order[0],),log@[0]));
            if old(r).contains_key(id) {assert(run.ensures((order[1],),log@[1]));}
        }
        (after,saved,log)
    }

    pub(super) fn put<T>(offers:&mut BTreeMap<u128,T>,id:u128,value:T)
        requires btree_map_wf(old(offers)),!old(offers)@.contains_key(id),
        ensures btree_map_wf(final(offers)),final(offers)@==old(offers)@.insert(id,value),
    {
        deposit(offers,id,value)
    }

    pub(super) open spec fn taken<T,W>(writers:Map<u128,W>,offers:Map<u128,T>,
        remaining:Map<u128,W>,values:Map<u128,T>,pair:(W,T))->bool{
        exists|id:u128| {
            &&& writers.contains_key(id) && pair==(writers[id],offers[id])
            &&& remaining==#[trigger] writers.remove(id) && values==offers.remove(id)
            &&& forall|j:u128| #[trigger] writers.contains_key(j) ==> id<=j
        }
    }

    pub(super) fn take<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,T>)
        ->(pair:(W,T))
        requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),
            old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()>0,
        ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
            final(writers)@.dom()==final(offers)@.dom(),
            final(offers)@.dom().len()+1==old(offers)@.dom().len(),
            taken(old(writers)@,old(offers)@,final(writers)@,final(offers)@,pair),
    {
        let result=accept(writers,offers);
        proof {
            if result.is_none() {
                assert(old(writers)@.dom() =~= Set::<u128>::empty());
                assert(false);
            }
            let (observer,value)=result.unwrap();
            let id=choose|id:u128| head(old(writers)@,id,observer)
                && writers@==#[trigger] old(writers)@.remove(id)
                && value==old(offers)@[id] && offers@==old(offers)@.remove(id);
            assert(offers@.dom() =~= old(offers)@.dom().remove(id));
            assert(old(offers)@.dom().contains(id));
            assert(taken(old(writers)@,old(offers)@,writers@,offers@,(observer,value)));
        }
        result.unwrap()
    }
    }
}

// Expand the root wait macros after the nested registration client.
include!("../../ritsu/proofs/fair_channel.rs");
use vstd::simple_pptr::{PPtr,PointsTo};
include!("../../ritsu/proofs/shared/observer_cut.rs");
include!("registered_observers.rs");
include!("../../ritsu/proofs/shared/observer_handoff.rs");

verus! {
struct Prefix {
    target:u128,
    writer:bool,
    live:Set<u128>,
    overdue:Set<u128>,
    selected:Set<u128>,
    available:usize,
    head:u128,
}
enum Event { Supply, Poll(u128), Cancel(u128), Later, Other }
struct Turn { q:Prefix,last:Event }
enum Role { Supply, Owner(u128), Done }

spec fn valid(q:Prefix)->bool {
    &&& q.overdue.subset_of(q.live)
    &&& q.selected.subset_of(q.live)
    &&& q.live.contains(q.target) ==> {
        &&& q.live.contains(q.head)
        &&& forall|k:u128| #[trigger] q.live.contains(k) ==> q.head<=k<=q.target
        &&& covers(q.live.difference(q.selected),q.selected,demand(q.writer,q.available as nat))
    }
}

spec fn step(s:Prefix,t:Prefix,input:Event)->bool {
    &&& valid(s) && valid(t)
    &&& s.target==t.target && s.writer==t.writer
    // Surviving reservations persist. Selection can be consumed only by
    // that owner's poll or cancellation, including while quota defers it.
    &&& s.live.contains(s.target) && s.live==t.live ==> {
        &&& s.overdue.contains(s.head) ==> t.overdue.contains(s.head)
        &&& s.selected.contains(s.head) && input!=Event::Poll(s.head)
            ==> cfg!(forget_selection) || t.selected.contains(s.head)
    }
    &&& if !s.live.contains(s.target) {
        !t.live.contains(t.target)
    } else {
        match input {
            Event::Supply=>t.live==s.live && t.available>s.available,
            Event::Poll(k)=>s.selected.contains(k) && (
                if s.available>ahead(s.overdue,k).len() {
                    t.live==s.live.remove(k) && t.available+1==s.available
                } else {
                    &&& t.live==s.live && t.available==s.available
                    &&& cfg!(skip_reservation) || t.overdue.contains(k)
                }
            ),
            Event::Cancel(k)=>s.live.contains(k) && t.live==s.live.remove(k)
                && t.available==s.available,
            Event::Later=>t.live==s.live && t.available+1==s.available
                && (cfg!(steal_overdue) || s.available>s.overdue.len()),
            Event::Other=>t.live==s.live && t.available==s.available,
        }
    }
}

// Truncation at the target preserves coverage because every observer
// ahead of a retained key is also in the prefix. No bound on younger
// registrations enters the claim.
spec fn through(keys:Set<u128>,target:u128)->Set<u128> {
    keys.filter(|id:u128|id<=target)
}

proof fn covered_prefix(waiting:Set<u128>,selected:Set<u128>,target:u128,n:nat)
    requires covers(waiting,selected,n),
    ensures ({
        let live=through(waiting.union(selected),target);
        let chosen=through(selected,target);
        covers(live.difference(chosen),chosen,n)
    }),
{
    let live=through(waiting.union(selected),target);
    let chosen=through(selected,target);
    assert forall|k:u128| #[trigger] live.difference(chosen).contains(k)
        implies n<=ahead(chosen,k).len() by {
        assert(live.contains(k));
        assert(k<=target);
        assert(!selected.contains(k));
        assert(waiting.contains(k));
        assert(ahead(chosen,k) =~= ahead(selected,k));
        assert(n<=ahead(selected,k).len());
    }
}

// A single committed item or released slot changes the shared coverage
// counts. Pass through the runtime supply decision even when an existing
// writer already owns the retry and no callback moves.
spec fn reader_arrival<W>(before:Map<u128,W>,after:Map<u128,W>,selected:Set<u128>,
    wake:Option<(u128,W)>,q:Prefix,t:Prefix)->bool {
    let next=match wake {None=>selected,Some((id,_))=>selected.insert(id)};
    &&& minimum_claim(before,after,wake)
    &&& t.selected==through(next,q.target) && t.overdue==q.overdue
    &&& t.live==through(after.dom().union(next),q.target)
    &&& t.available==q.available+1
    &&& covers(after.dom(),next,t.available as nat)
}

fn physical_supply<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,
        if writer {used>0 && q.available==limit-used} else {used<limit && q.available==used},
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures btree_map_wf(final(waiting)),step(q,out.1@,Event::Supply),
        !writer ==> reader_arrival(old(waiting)@,final(waiting)@,selected,out.0,q,out.1@),
        out.1@.available==q.available+1,out.1@.overdue==q.overdue,
        ({
            let next=match out.0 {None=>selected,Some((id,_))=>selected.insert(id)};
            &&& out.1@.selected==through(next,q.target)
            &&& out.1@.live==through(final(waiting)@.dom().union(next),q.target)
            &&& q.selected.subset_of(out.1@.selected)
            &&& out.0.is_some() ==> old(waiting)@.contains_key(out.0.unwrap().0)
                && out.0.unwrap().1==old(waiting)@[out.0.unwrap().0]
        }),
{
    let wake=supply(waiting,writer,used,limit,Ghost(selected));
    let ghost next=match wake {None=>selected,Some((id,_))=>selected.insert(id)};
    let ghost t=Prefix{available:(q.available+1) as usize,selected:through(next,q.target),..q};
    proof {
        let keys=old(waiting)@.dom();
        if let Some((id,_))=wake {
            assert(keys.contains(id));
            assert(waiting@.dom() =~= keys.remove(id));
        }
        assert(waiting@.dom().union(next) =~= keys.union(selected));
        assert(t.available==q.available+1);
        assert(covers(waiting@.dom(),next,demand(writer,t.available as nat)));
        covered_prefix(waiting@.dom(),next,q.target,demand(writer,t.available as nat));
        assert(q.selected.subset_of(t.selected));
        assert(t.selected.subset_of(t.live));
        assert(valid(t));
    }
    (wake,Ghost(t))
}

// Batch and single-item receives use the same writer selection. After
// either operation there is space and exactly one turn is sufficient,
// regardless of how many slots were released.
fn physical_writer_batch<W>(waiting:&mut BTreeMap<u128,W>,used:usize,limit:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),q.writer,
        0<used<=limit,q.available==limit-used,
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(true,used,limit)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures btree_map_wf(final(waiting)),step(q,out.1@,Event::Supply),
        out.1@.available==limit,out.1@.overdue==q.overdue,
        ({
            let next=match out.0 {None=>selected,Some((id,_))=>selected.insert(id)};
            &&& out.1@.selected==through(next,q.target)
            &&& out.1@.live==through(final(waiting)@.dom().union(next),q.target)
        }),
{
    let (wake,after)=physical_supply(waiting,true,used,limit,Ghost(q),Ghost(selected));
    let ghost one=after@;
    let ghost t=Prefix{available:limit,..one};
    assert(demand(true,one.available as nat)==demand(true,limit as nat));
    assert(valid(t));
    (wake,Ghost(t))
}

// Recompute the rank witness after removal. This is a ghost choice
// from the remaining ticket set, not an assumed next owner.
spec fn least(live:Set<u128>,k:u128)->bool {
    live.contains(k) && forall|j:u128| #[trigger] live.contains(j) ==> k<=j
}

spec fn front(live:Set<u128>)->u128 {
    if live.len()==0 {0u128} else {choose|k:u128| #[trigger] least(live,k)}
}

proof fn find_head(live:Set<u128>)
    requires live.len()>0,
    ensures least(live,front(live)),
    decreases live.len(),
{
    let k=live.choose();
    assert(live.contains(k));
    let rest=live.remove(k);
    assert(rest.len()+1==live.len());
    if rest.len()>0 {
        find_head(rest);
        let m=front(rest);
        let h=if k<m {k} else {m};
        assert forall|j:u128| #[trigger] live.contains(j) implies h<=j by {
            if k!=j {assert(rest.contains(j));}
        }
        assert(least(live,h));
    } else {
        assert forall|j:u128| #[trigger] live.contains(j) implies k<=j by {
            if k!=j {assert(rest.contains(j));assert(rest.len()>0);}
        }
        assert(least(live,k));
    }
    assert(exists|j:u128| #[trigger] least(live,j));
}


// Establish the initial temporal state from the physical registration.
// The caller supplies the full selected and reserved populations in
// the same lock scope as the queue and ticket counter.
fn start_wait<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,writer:bool,available:usize,reserved:usize,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:Ghost<Prefix>)
    requires btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),
        old(ticket).is_none(),*old(next)<u128::MAX,available<=reserved,reserved==overdue.len(),
        forall|k:u128| #[trigger] selected.contains(k) ==> k<*old(next),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        covers(old(waiting)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(waiting)),fresh(final(waiting)@,*final(next)),
        *final(next)==*old(next)+1,*final(ticket)==Some(*old(next)),
        final(waiting)@==old(waiting)@.insert(*old(next),wake),
        valid(out@),out@.target==*old(next),out@.live.contains(out@.target),
        out@.writer==writer,out@.available==available,
        out@.selected==selected,out@.overdue==overdue,
        out@.live==final(waiting)@.dom().union(selected),
        !out@.selected.contains(out@.target),!out@.overdue.contains(out@.target),
{
    let ready=unreserved(available,reserved)>0;
    let retired=registrations::pending(waiting,next,ticket,wake,ready);
    assert(retired.is_none());
    let ghost target=*old(next);
    let ghost live=waiting@.dom().union(selected);
    let ghost initial=Prefix{target,writer,live,overdue,selected,available,head:front(live)};
    proof {
        let keys=old(waiting)@.dom();
        assert forall|k:u128| #[trigger] overdue.contains(k) implies k<target by {
            if !selected.contains(k) {assert(old(waiting)@.contains_key(k));}
        }
        assert(ahead(overdue,target) =~= overdue);
        join_waiting(keys,selected,overdue,target,demand(writer,available as nat));
        assert(waiting@.dom() =~= keys.insert(target));
        assert(live.difference(selected) =~= keys.insert(target));
        assert(live.contains(target));
        assert(live.len()>0);
        find_head(live);
        assert forall|k:u128| #[trigger] live.contains(k) implies initial.head<=k<=target by {
            if !selected.contains(k) && k!=target {assert(old(waiting)@.contains_key(k));}
        }
        assert(overdue.subset_of(live));
        assert(selected.subset_of(live));
        assert(valid(initial));
    }
    Ghost(initial)
}

fn refresh_wait<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,Ghost(q):Ghost<Prefix>)->(out:W)
    requires btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),valid(q),
        old(ticket).is_some(),old(waiting)@.contains_key(old(ticket).unwrap()),
    ensures btree_map_wf(final(waiting)),fresh(final(waiting)@,*final(next)),
        *final(next)==*old(next),*final(ticket)==*old(ticket),
        out==old(waiting)@[old(ticket).unwrap()],
        final(waiting)@==old(waiting)@.insert(old(ticket).unwrap(),wake),
        final(waiting)@.dom()==old(waiting)@.dom(),step(q,q,Event::Other),
{
    let old_wake=registrations::pending(waiting,next,ticket,wake,false);
    assert(waiting@.dom() =~= old(waiting)@.dom());
    old_wake.unwrap()
}

spec fn cancel_event(q:Prefix,id:u128)->Event {
    if id<=q.target {Event::Cancel(id)} else {Event::Other}
}

fn physical_cancel<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    ticket:&mut Option<u128>,reserved_after:usize,sleepers:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<(u128,W)>,bool,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,
        if writer {q.available==limit-used} else {q.available==used},
        old(ticket).is_some(),old(waiting)@.dom().union(selected).contains(old(ticket).unwrap()),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        step(q,out.3@,cancel_event(q,old(ticket).unwrap())),
        out.3@.live==q.live.remove(old(ticket).unwrap()),
        out.3@.overdue==q.overdue.remove(old(ticket).unwrap()),
        reservation_cut(final(waiting)@.dom(),selected,overdue.remove(old(ticket).unwrap()),
            old(ticket).unwrap(),out.3@,out.1),
        selected.contains(old(ticket).unwrap()) && service_count(writer,used,limit)>0 ==>
            minimum_claim(old(waiting)@,final(waiting)@,out.1),
        watch_change(old(waiting)@,final(waiting)@,*old(ticket),None,out.0,out.1),
        out.2==(!writer && sleepers>0 && used>reserved_after),
        ({
            let id=old(ticket).unwrap();
            let chosen=match out.1 {
                None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
            };
            &&& out.3@.selected==through(chosen,q.target)
            &&& out.3@.live==through(final(waiting)@.dom().union(chosen),q.target)
        }),
{
    let ghost id=ticket.unwrap();
    let (retired,forward,notify,marked)=cancel_live(waiting,writer,used,limit,ticket,
        reserved_after,sleepers,Ghost(selected),Ghost(overdue));
    let ghost chosen=match forward {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    let ghost now=q.live.remove(id);
    let ghost t=Prefix{live:now,selected:through(chosen,q.target),head:front(now),
        overdue:through(marked@,q.target),..q};
    proof {
        let live=old(waiting)@.dom().union(selected);
        assert(through(live.remove(id),q.target) =~= now);
        assert(t.overdue =~= q.overdue.remove(id));
        assert(t.overdue.subset_of(now));
        assert(t.selected.subset_of(now));
        if now.contains(q.target) {
            assert(now.len()>0);
            find_head(now);
            assert forall|k:u128| #[trigger] now.contains(k) implies t.head<=k<=q.target by {
                assert(q.live.contains(k));
            }
            covered_prefix(waiting@.dom(),chosen,q.target,demand(writer,q.available as nat));
        }
        assert(valid(t));
        if id<=q.target {
            assert(q.live.contains(id));
            assert(!now.contains(id));
        } else {
            assert(now =~= q.live);
            assert(q.selected.subset_of(t.selected));
            assert(q.overdue =~= t.overdue);
        }
    }
    proof {
        if !old(waiting)@.contains_key(id) {
            assert(old(waiting)@.remove(id) =~= old(waiting)@);
            assert(removal(old(waiting)@,waiting@,forward));
        } else {
            assert(!selected.contains(id));
        }
    }
    (retired,forward,notify,Ghost(t))
}

// Connect the cancellation step to the observer rights acquired by
// the two physical maps. The scheduler may postpone the returned action.
fn cancel_with_owner<W>(waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,writer:bool,used:usize,limit:usize,
    ticket:&mut Option<u128>,reserved_after:usize,sleepers:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<W>,bool,Ghost<Prefix>,Ghost<Option<(u128,PPtr<W>)>>))
    requires witnesses(old(waiting)@,*old(book)),btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,
        if writer {q.available==limit-used} else {q.available==used},
        old(ticket).is_some(),old(waiting)@.dom().union(selected).contains(old(ticket).unwrap()),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        step(q,out.3@,cancel_event(q,old(ticket).unwrap())),
        out.3@.live==q.live.remove(old(ticket).unwrap()),
        out.3@.overdue==q.overdue.remove(old(ticket).unwrap()),
        reservation_cut(final(waiting)@.dom(),selected,overdue.remove(old(ticket).unwrap()),
            old(ticket).unwrap(),out.3@,out.4@),
        selected.contains(old(ticket).unwrap()) && service_count(writer,used,limit)>0 ==>
            minimum_claim(old(waiting)@,final(waiting)@,out.4@),
        witnesses(final(waiting)@,*final(book)),
        out.2==(!writer && sleepers>0 && used>reserved_after),
        out.1.is_some()==out.4@.is_some(),
        old(waiting)@.contains_key(old(ticket).unwrap()) ==>
            final(waiting)@==old(waiting)@.remove(old(ticket).unwrap()),
        ({
            let id=old(ticket).unwrap();
            let s=Turn{q,last:Event::Other};
            let t=Turn{q:out.3@,last:cancel_event(q,id)};
            &&& remaining(t)<=remaining(s)
            &&& id<=q.target ==> remaining(t)<remaining(s)
            &&& done()(t)==(id==q.target)
            &&& terminal(false)(s,t)==(id==q.target)
            &&& !terminal(true)(s,t)
        }),
        ({
            let id=old(ticket).unwrap();
            &&& out.0==value_of(right_at(*old(book),id))
            &&& match out.4@ {
                Some((k,_))=>selected.contains(id) && !old(book).contains_key(id)
                    && old(book).contains_key(k) && out.1==Some(old(book)[k].value())
                    && *final(book)==old(book).remove(k)
                    && forall|j:u128| #[trigger] old(book).contains_key(j) ==> k<=j,
                None=>*final(book)==old(book).remove(id),
            }
        }),
{
    let ghost before=waiting@;
    let ghost key=*ticket;
    let ghost id=key.unwrap();
    let (retired,forward,notify,after)=physical_cancel(waiting,writer,used,limit,ticket,
        reserved_after,sleepers,Ghost(q),Ghost(selected),Ghost(overdue));
    let ghost chosen=forward;
    let (old_wake,next)=apply_change(Ghost(before),Ghost(waiting@),Tracked(&mut *book),
        Ghost(key),Ghost(None),Tracked(None),retired,forward);
    proof {
        assert(before.contains_key(id)==old(book).contains_key(id));
        if before.contains_key(id) {
            assert(!book.contains_key(id));
            assert(*book =~= old(book).remove(id));
        } else if let Some((k,_))=chosen {
            assert(selected.contains(id));
            assert(old(book).contains_key(k));
            assert(removal(before,waiting@,chosen));
            assert forall|j:u128| #[trigger] old(book).contains_key(j) implies k<=j by {
                assert(before.contains_key(j));
            }
        } else {
            assert(*book =~= old(book).remove(id));
        }
    }
    proof {
        let s=Turn{q,last:Event::Other};
        let t=Turn{q:after@,last:cancel_event(q,id)};
        descent(s,t);
        if id<=q.target {
            assert(q.live.contains(id));
            assert(t.q.live.len()+1==q.live.len());
            assert(phase(t.q)<=3);
            assert(remaining(t)<remaining(s));
        }
        if done()(t) {crossing(s,t,false);}
    }
    (old_wake,next,notify,after,Ghost(chosen))
}

fn pending_session<W>(waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,
    next:&mut u128,used:usize,limit:usize,replacement:W,
    ticket:&mut Option<u128>,wake:W,writer:bool,available:usize,reserved:usize,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(W,W,Ghost<Prefix>,Ghost<Prefix>))
    requires witnesses(old(waiting)@,*old(book)),used<=limit,
        if writer {available==limit-used} else {available==used},
        btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),
        old(ticket).is_none(),*old(next)<u128::MAX,available<=reserved,reserved==overdue.len(),
        forall|k:u128| #[trigger] selected.contains(k) ==> k<*old(next),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        covers(old(waiting)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(waiting)),fresh(final(waiting)@,*final(next)),
        final(ticket).is_none(),*final(next)==*old(next)+1,
        final(waiting)@==old(waiting)@,*final(book)==*old(book),
        out.0==wake,out.1==replacement,
        valid(out.2@),out.2@.target==*old(next),
        registered()(Turn{q:out.2@,last:Event::Other}),
        step(out.2@,out.2@,Event::Other),
        ({
            let s=Turn{q:out.2@,last:Event::Other};
            let t=Turn{q:out.3@,last:Event::Cancel(out.2@.target)};
            &&& queue_next()(s,t) && terminal(false)(s,t) && !terminal(true)(s,t)
            &&& remaining(t)<remaining(s)
        }),
{
    let ghost before=waiting@;
    let ghost id=*next;
    let (first,Tracked(a))=PPtr::new(wake);
    let q=start_wait(waiting,next,ticket,first,writer,available,reserved,Ghost(selected),Ghost(overdue));
    assert(!before.contains_key(id));
    assert(!book.contains_key(id));
    let _=install_after_poll(Ghost(before),Ghost(waiting@),Tracked(&mut *book),Ghost(id),
        first,Tracked(a),None,None);
    let ghost inserted=waiting@;
    let ghost prior=*book;
    let (second,Tracked(b))=PPtr::new(replacement);
    let retired=refresh_wait(waiting,next,ticket,second,Ghost(q@));
    let (old_wake,_)=install_after_poll(Ghost(inserted),Ghost(waiting@),Tracked(&mut *book),Ghost(id),
        second,Tracked(b),Some(retired),None);
    proof {
        assert(prior.remove(id)==old(book).remove(id));
        assert(book.remove(id)==prior.remove(id));
        assert(through(q@.live,id) =~= q@.live);
        assert(through(selected,id) =~= selected);
        assert(through(overdue,id) =~= overdue) by {
            assert forall|k:u128| #[trigger] overdue.contains(k) implies k<=id by {
                assert(q@.live.contains(k));
            }
        }
        assert(overdue.remove(id) =~= overdue);
        assert forall|k:u128| #[trigger] waiting@.dom().contains(k) implies !selected.contains(k) by {
            if k!=id {assert(before.dom().contains(k));}
        }
        assert(waiting@.dom() =~= before.dom().insert(id));
        assert(waiting@.dom() =~= q@.live.difference(selected));
        assert(book.contains_key(id));
    }
    let (last,_,_,end,_)=cancel_with_owner(waiting,Tracked(&mut *book),writer,used,limit,
        ticket,reserved,0,q,Ghost(selected),Ghost(overdue));
    proof {
        assert(*book =~= *old(book));
        assert(waiting@ =~= before);
    }
    if cfg!(swap_refresh_control) {
        (last.unwrap(),old_wake.unwrap(),q,end)
    } else {
        (old_wake.unwrap(),last.unwrap(),q,end)
    }
}

spec fn poll_event(q:Prefix,id:u128,granted:bool)->Event {
    if id<=q.target {Event::Poll(id)}
    else if granted {Event::Later} else {Event::Other}
}

spec fn projected(q:Prefix,id:u128,granted:bool,chosen:Set<u128>,marked:Set<u128>)->Prefix {
    let now=if granted {q.live.remove(id)} else {q.live};
    Prefix{
        live:now,selected:through(chosen,q.target),head:front(now),
        overdue:through(marked,q.target),
        available:if granted {(q.available-1) as usize} else {q.available},
        ..q
    }
}

// A later selected owner can consume only surplus units, even when
// there are younger reservations not represented in the prefix.
proof fn selected_step(q:Prefix,id:u128,granted:bool,live:Set<u128>,
    selected:Set<u128>,overdue:Set<u128>,waiting:Set<u128>,chosen:Set<u128>,marked:Set<u128>)
    requires valid(q),q.live.contains(q.target),selected.contains(id),selected.subset_of(live),
        overdue.subset_of(live),
        q.live==through(live,q.target),q.selected==through(selected,q.target),
        q.overdue==through(overdue,q.target),
        granted==(q.available>ahead(overdue,id).len()),
        selected.remove(id).subset_of(chosen),
        waiting.union(chosen)==if granted {live.remove(id)} else {live},
        marked==if granted {overdue.remove(id)} else {overdue.insert(id)},
        covers(waiting,chosen,demand(q.writer,if granted {(q.available-1) as nat} else {q.available as nat})),
    ensures ({
        let t=projected(q,id,granted,chosen,marked);
        &&& step(q,t,poll_event(q,id,granted))
        &&& t.live==through(waiting.union(chosen),q.target)
    }),
{
    let t=projected(q,id,granted,chosen,marked);
    assert(t.live =~= through(waiting.union(chosen),q.target));
    assert(t.overdue.subset_of(t.live));
    assert(t.selected.subset_of(t.live));
    if t.live.contains(q.target) {
        assert(t.live.len()>0);
        find_head(t.live);
        assert forall|k:u128| #[trigger] t.live.contains(k) implies t.head<=k<=q.target by {
            assert(q.live.contains(k));
        }
        covered_prefix(waiting,chosen,q.target,demand(q.writer,t.available as nat));
    }
    assert(valid(t));
    if id<=q.target {
        assert(q.selected.contains(id));
        assert(q.live.contains(id));
        assert(ahead(q.overdue,id) =~= ahead(overdue,id));
        if granted {
            assert(!t.live.contains(id));
        } else {
            assert(t.overdue.contains(id));
            assert(q.overdue.subset_of(t.overdue));
            assert(q.selected.remove(id).subset_of(t.selected));
        }
    } else {
        assert(t.live =~= q.live);
        assert(t.overdue =~= q.overdue);
        assert(q.selected.subset_of(t.selected));
        if granted {
            assert(q.overdue.subset_of(ahead(overdue,id)));
            vstd::set_lib::lemma_len_subset(q.overdue,ahead(overdue,id));
        }
    }
}

// The next cancellation or poll needs full coverage, including tickets
// beyond the prefix tracked by the temporal proof.
spec fn reservation_cut<W>(waiting:Set<u128>,selected:Set<u128>,overdue:Set<u128>,
    id:u128,q:Prefix,forward:Option<(u128,W)>)->bool {
    let chosen=match forward {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    &&& forall|k:u128| #[trigger] waiting.contains(k) ==> !chosen.contains(k)
    &&& covers(waiting,chosen,demand(q.writer,q.available as nat))
    &&& overdue.subset_of(waiting.union(chosen))
    &&& q.live==through(waiting.union(chosen),q.target)
    &&& q.selected==through(chosen,q.target)
    &&& q.overdue==through(overdue,q.target)
}

fn physical_selected<W>(waiting:&mut BTreeMap<u128,W>,writer:bool,used:usize,limit:usize,
    id:u128,wake:W,available:usize,older:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Option<W>,Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        writer==q.writer,used<=limit,available==q.available,
        if writer {available==limit-used} else {available==used},
        older==ahead(overdue,id).len(),selected.contains(id),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),out.0==(available>older),
        step(q,out.3@,poll_event(q,id,out.0)),
        !out.0 ==> reservation_cut(final(waiting)@.dom(),selected,overdue.insert(id),id,out.3@,out.2),
        out.0 ==> removal(old(waiting)@,final(waiting)@,out.2),
        !out.0 ==> poll_change(old(waiting)@,final(waiting)@,Some(id),wake,out.1,out.2)
            && out.2.is_some()==(available>0 && earlier(old(waiting)@.dom(),id)),
        out.0 ==> out.1==Some(wake),
        out.0 && !writer ==> out.2.is_none() && final(waiting)@==old(waiting)@,
        !out.0 ==> out.1.is_none() && final(waiting)@.contains_key(id) && final(waiting)@[id]==wake,
        ({
            let chosen=match out.2 {
                None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
            };
            &&& out.3@.selected==through(chosen,q.target)
            &&& out.3@.live==through(final(waiting)@.dom().union(chosen),q.target)
        }),
{
    let granted=admits(available,older);
    let ghost live=old(waiting)@.dom().union(selected);
    assert(!waiting@.contains_key(id));
    let (retired,forward,marked)=if granted {
        let next=finish_turn(waiting,writer,used,limit,id,Ghost(selected));
        (Some(wake),next,Ghost(overdue.remove(id)))
    } else {
        let (next,marked)=covered_retry(waiting,id,wake,available,Ghost(overdue),Ghost(selected),Ghost(writer));
        (None,next,marked)
    };
    let ghost chosen=match forward {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    proof {
        if let Some((k,_))=forward {
            assert(old(waiting)@.dom().contains(k));
            assert(!selected.contains(k));
        }
        assert(selected.subset_of(live));
        assert(selected.remove(id).subset_of(chosen));
        if granted {
            assert(waiting@.dom().union(chosen) =~= live.remove(id));
        } else {
            assert(waiting@.dom().union(chosen) =~= live);
        }
        if !granted {
            assert forall|j:u128| #[trigger] waiting@.dom().contains(j) implies !chosen.contains(j) by {
                if j!=id {assert(old(waiting)@.dom().contains(j));}
                if let Some((k,_))=forward {assert(!waiting@.contains_key(k));}
            }
            assert(marked@.subset_of(waiting@.dom().union(chosen)));
            assert(covers(waiting@.dom(),chosen,demand(writer,available as nat)));
            let middle=old(waiting)@.insert(id,wake);
            if let Some((k,_))=forward {
                assert forall|j:u128| #[trigger] middle.contains_key(j) implies k<=j by {
                    if j!=id {assert(old(waiting)@.contains_key(j));}
                }
            }
            assert(removal(middle,waiting@,forward));
        }
        selected_step(q,id,granted,live,selected,overdue,waiting@.dom(),chosen,marked@);
    }
    (granted,retired,forward,Ghost(projected(q,id,granted,chosen,marked@)))
}

fn service_with_owner<W>(waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,writer:bool,used:usize,limit:usize,
    id:u128,wake:W,available:usize,older:usize,left:u32,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Option<W>,Option<W>,Ghost<Prefix>,Ghost<Option<(u128,PPtr<W>)>>,u32))
    requires witnesses(old(waiting)@,*old(book)),btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        available>older ==> left>0,
        writer==q.writer,used<=limit,available==q.available,
        if writer {available==limit-used} else {available==used},
        older==ahead(overdue,id).len(),selected.contains(id),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(waiting)),out.0==(available>older),
        step(q,out.3@,poll_event(q,id,out.0)),
        !out.0 ==> reservation_cut(final(waiting)@.dom(),selected,overdue.insert(id),id,out.3@,out.4@),
        out.5+(if out.0 {1int} else {0int})==left,
        ({
            let s=Turn{q,last:Event::Other};
            let t=Turn{q:out.3@,last:poll_event(q,id,out.0)};
            &&& remaining(t)<=remaining(s)
            &&& role(s)==Role::Owner(id) ==> service()(s,t) && remaining(t)<remaining(s)
            &&& done()(t)==(id==q.target && out.0)
            &&& terminal(true)(s,t)==(id==q.target && out.0)
        }),
        witnesses(final(waiting)@,*final(book)),
        out.2==delivered_value(*old(book),out.4@),out.2.is_some()==out.4@.is_some(),
        if out.0 {
            &&& out.1==Some(wake) && *final(book)==remaining_rights(*old(book),out.4@)
            &&& !writer ==> out.2.is_none()
        } else {
            &&& out.1.is_none() && final(book).contains_key(id) && final(book)[id].value()==wake
            &&& out.2.is_some()==(available>0 && earlier(old(waiting)@.dom(),id))
            &&& final(book).remove(id)==remaining_rights(*old(book),out.4@).remove(id)
        },
{
    let ghost before=waiting@;
    assert(!before.contains_key(id));
    assert(!book.contains_key(id));
    let (ptr,Tracked(own))=PPtr::new(wake);
    let (grant,retired,forward,turn)=physical_selected(waiting,writer,used,limit,
        id,ptr,available,older,Ghost(q),Ghost(selected),Ghost(overdue));
    let balance=if grant {quota::charge(left).0} else {left};
    let ghost chosen=forward;
    let (unused,peer)=if grant {
        let callback=take_callback(Ghost(before),Ghost(waiting@),Tracked(&mut *book),forward);
        (Some(retired.unwrap().into_inner(Tracked(own))),callback)
    } else {
        install_after_poll(Ghost(before),Ghost(waiting@),Tracked(&mut *book),Ghost(id),
            ptr,Tracked(own),retired,forward)
    };
    proof {
        let s=Turn{q,last:Event::Other};
        let t=Turn{q:turn@,last:poll_event(q,id,grant)};
        descent(s,t);
        if id==q.target {
            assert(ahead(q.overdue,id) =~= ahead(overdue,id));
            assert(t.last==Event::Poll(q.target));
        }
        assert(done()(t)==(id==q.target && grant));
        if done()(t) {crossing(s,t,true);}
        if role(s)==Role::Owner(id) {
            assert(id==q.head);
            assert(id<=q.target);
            assert(t.last==Event::Poll(id));
            assert(service()(s,t));
            assert(remaining(s)>0);
        }
    }
    (grant,unused,peer,turn,Ghost(chosen),balance)
}

// An operation without an earlier selection can consume one unit only
// on the surplus branch. A fresh ticket is above the fixed target, so
// waiting does not enter the prefix. This does not cover a batch swap.
fn physical_fresh(available:usize,reserved:usize,exhausted:bool,
    Ghost(q):Ghost<Prefix>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Ghost<Prefix>))
    requires valid(q),q.live.contains(q.target),available==q.available,
        reserved==overdue.len(),q.overdue==through(overdue,q.target),
    ensures out.0==(!exhausted && available>reserved),
        step(q,out.1@,if out.0 {Event::Later} else {Event::Other}),
        out.1@.live==q.live,out.1@.overdue==q.overdue,out.1@.selected==q.selected,
        !out.0 ==> out.1@==q,
{
    let ready=unreserved(available,reserved)>0;
    if ready && !exhausted {
        let ghost t=Prefix{available:(q.available-1) as usize,..q};
        proof {
            assert(q.overdue.subset_of(overdue));
            vstd::set_lib::lemma_len_subset(q.overdue,overdue);
            assert(demand(q.writer,t.available as nat)<=demand(q.writer,q.available as nat));
            let keys=q.live.difference(q.selected);
            assert forall|k:u128| #[trigger] keys.contains(k) implies
                demand(q.writer,t.available as nat)<=ahead(q.selected,k).len() by {
                assert(demand(q.writer,q.available as nat)<=ahead(q.selected,k).len());
            }
            assert(valid(t));
        }
        (true,Ghost(t))
    } else {
        (false,Ghost(q))
    }
}

// These projections retain younger map entries. The finite prefix is
// fixed by the ticket, not by the current population of the queue.
fn first_loss<W>(waiting:&mut BTreeMap<u128,W>,id:u128,wake:W,
    Ghost(q):Ghost<Prefix>)->(after:Ghost<Prefix>)
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,q.selected.contains(id),q.available==0,
        !old(waiting)@.contains_key(id),
    ensures btree_map_wf(final(waiting)),
        final(waiting)@==old(waiting)@.insert(id,wake),
        step(q,after@,Event::Poll(id)),after@.overdue.contains(id),
        !after@.selected.contains(id),
        after@.available==0,after@.live==q.live,
        after@.overdue==q.overdue.insert(id),after@.selected==q.selected.remove(id),
{
    let (forward,marked)=restore_retry(waiting,id,wake,0,Ghost(q.overdue));
    assert(forward.is_none());
    let ghost t=Prefix{overdue:marked@,selected:q.selected.remove(id),..q};
    assert(t.overdue.subset_of(t.live));
    assert(t.selected.subset_of(t.live));
    assert(valid(t));
    Ghost(t)
}

fn first_supply<W>(waiting:&mut BTreeMap<u128,W>,id:u128,
    Ghost(q):Ghost<Prefix>)->(out:(W,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,!q.selected.contains(id),q.available==0,
        old(waiting)@.contains_key(id),
        forall|k:u128| #[trigger] old(waiting)@.contains_key(k) ==> id<=k,
    ensures btree_map_wf(final(waiting)),
        out.0==old(waiting)@[id],final(waiting)@==old(waiting)@.remove(id),
        step(q,out.1@,Event::Supply),out.1@.selected.contains(id),
{
    assert(!Map::<u128,W>::empty().contains_key(id));
    let (ticket,wake)=extract(waiting).unwrap();
    assert(ticket==id);
    let ghost t=Prefix{selected:q.selected.insert(id),available:1,..q};
    proof {
        assert(t.selected.subset_of(t.live));
        let sleepers=t.live.difference(t.selected);
        assert forall|k:u128| #[trigger] sleepers.contains(k) implies
            1<=ahead(t.selected,k).len() by {
            assert(q.live.contains(k));
            assert(id<k);
            assert(ahead(t.selected,k).contains(id));
        }
        assert(valid(t));
    }
    (wake,Ghost(t))
}

spec fn queue_next()->ActionPred<Turn> {
    |s:Turn,t:Turn|step(s.q,t.q,t.last)
}

spec fn done()->StatePred<Turn> {
    |s:Turn|!s.q.live.contains(s.q.target)
}

spec fn phase(q:Prefix)->nat {
    if q.overdue.contains(q.head) {
        if q.available==0 {1nat} else {0nat}
    } else if q.selected.contains(q.head) {2nat} else {3nat}
}

spec fn remaining(s:Turn)->nat {
    if done()(s) {0nat}
    else {4*s.q.live.len()+phase(s.q)}
}

spec fn role(s:Turn)->Role {
    if done()(s) {Role::Done}
    else if phase(s.q)==1 || phase(s.q)==3 {Role::Supply}
    else {Role::Owner(s.q.head)}
}

spec fn service()->ActionPred<Turn> {
    |s:Turn,t:Turn|match role(s) {
        Role::Supply=>t.last==Event::Supply,
        Role::Owner(k)=>t.last==Event::Poll(k) || (cfg!(ignore_retry) && t.last==Event::Other),
        Role::Done=>true,
    }
}

spec fn duties()->progress::Duties<Turn,Role> {
    progress::Duties{next:queue_next(),service:service(),
        role:|s:Turn|role(s),rank:|s:Turn|remaining(s)}
}

proof fn selected_head(q:Prefix)
    requires valid(q),q.live.contains(q.target),
    ensures q.available>0 ==> q.selected.contains(q.head),
{
    if q.available>0 {
        assert forall|k:u128| #[trigger] q.selected.contains(k) implies q.head<=k by {
            assert(q.live.contains(k));
        }
        oldest_selected(q.live.difference(q.selected),q.selected,q.head,q.writer,q.available as nat);
    }
}

proof fn descent(s:Turn,t:Turn)
    requires queue_next()(s,t),
    ensures remaining(t)<=remaining(s),
        service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s),
        remaining(s)==remaining(t) ==> role(s)==role(t),
        done()(s)==(remaining(s)==0),done()(t)==(remaining(t)==0),
{
    if !done()(s) {
        assert(s.q.live.len()>0);
        selected_head(s.q);
        assert(ahead(s.q.overdue,s.q.head) =~= Set::empty());
        match t.last {
            Event::Poll(k)=>{assert(s.q.live.contains(k));},
            Event::Cancel(k)=>{assert(s.q.live.contains(k));},
            _=>{},
        }
        if s.q.live==t.q.live {
            assert(s.q.live.contains(t.q.head));
            assert(t.q.live.contains(s.q.head));
            assert(s.q.head==t.q.head);
            selected_head(t.q);
            if s.q.overdue.contains(s.q.head) {
                assert(s.q.overdue.len()>0);
            }
        }
    }
    if !done()(t) {assert(t.q.live.len()>0);}
}

spec fn registered()->StatePred<Turn> {
    |s:Turn|!done()(s)
}

proof fn registered_ticket_resolves(model:TempPred<Turn>)
    requires model.entails(always(lift_action(queue_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(registered()).leads_to(always(lift_state(done())))),
{
    assert forall|s:Turn| #[trigger] enabled(service())(s) by {
        let last=match role(s) {
            Role::Owner(k)=>Event::Poll(k),
            Role::Supply=>Event::Supply,
            Role::Done=>Event::Other,
        };
        assert(service()(s,Turn{last,..s}));
    }
    assert forall|s:Turn,t:Turn| #[trigger] queue_next()(s,t) implies {
        &&& remaining(t)<=remaining(s)
        &&& service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s)
        &&& remaining(s)==remaining(t) ==> role(s)==role(t)
        &&& done()(s)==(remaining(s)==0) && done()(t)==(remaining(t)==0)
    } by {descent(s,t);}
    duties().settle(model,registered(),done());
}

// Recover the actual terminating edge. Once this ticket disappears,
// later events may overwrite Turn::last, so eventual absence alone is
// not an observation of the poll that consumed a unit.
spec fn retained()->ActionPred<Turn> {
    |s:Turn,t:Turn|!done()(s) ==> t.last!=Event::Cancel(s.q.target)
}

spec fn terminal(persistent:bool)->ActionPred<Turn> {
    |s:Turn,t:Turn|!done()(s) && done()(t) && (
        (!persistent && t.last==Event::Cancel(s.q.target)) ||
        (t.last==Event::Poll(s.q.target) && s.q.selected.contains(s.q.target)
            && s.q.available>ahead(s.q.overdue,s.q.target).len()
            && t.q.available+1==s.q.available)
    )
}

proof fn crossing(s:Turn,t:Turn,persistent:bool)
    requires queue_next()(s,t),!done()(s),done()(t),
        persistent ==> cfg!(admit_target_cancellation) || retained()(s,t),
    ensures terminal(persistent)(s,t),
{
    match t.last {
        Event::Poll(k)=>{assert(k==s.q.target);},
        Event::Cancel(k)=>{assert(k==s.q.target);},
        _=>{assert(false);},
    }
}

// Turn eventual absence into an actual terminal operation, including
// when the history carries a finite whole-batch interference count.
proof fn locate_exit<S>(e:Execution<S>,i:nat,n:nat,persistent:bool,
    next:ActionPred<S>,keep:ActionPred<S>,finished:StatePred<S>,exit:ActionPred<S>)
    requires always(lift_action(next)).satisfied_by(e),
        persistent ==> always(lift_action(keep)).satisfied_by(e),
        !finished(e.suffix(i).head()),finished(e.suffix(i+n).head()),
        forall|s:S,t:S| #[trigger] next(s,t) && !finished(s) && finished(t)
            && (persistent ==> keep(s,t)) ==> exit(s,t),
    ensures eventually(lift_action(exit)).satisfied_by(e.suffix(i)),
    decreases n,
{
    assert(n>0);
    let j=(n-1) as nat;
    let before=e.suffix(i+j);
    if finished(before.head()) {
        locate_exit(e,i,j,persistent,next,keep,finished,exit);
    } else {
        assert(lift_action(next).satisfied_by(e.suffix(i+j)));
        if persistent {assert(lift_action(keep).satisfied_by(e.suffix(i+j)));}
        assert(before.head_next()==e.suffix(i+n).head());
        assert(next(before.head(),before.head_next()));
        assert(exit(before.head(),before.head_next()));
        assert(lift_action(exit).satisfied_by(e.suffix(i).suffix(j)));
    }
}

proof fn specialize<S>(model:TempPred<S>,claim:TempPred<S>,e:Execution<S>)
    requires model.entails(claim),model.satisfied_by(e),
    ensures claim.satisfied_by(e),
{
    assert(model.implies(claim).satisfied_by(e));
}

proof fn resolve_exit<S>(model:TempPred<S>,persistent:bool,
    next:ActionPred<S>,keep:ActionPred<S>,waiting:StatePred<S>,finished:StatePred<S>,exit:ActionPred<S>)
    requires model.entails(always(lift_action(next))),
        persistent ==> model.entails(always(lift_action(keep))),
        model.entails(lift_state(waiting).leads_to(always(lift_state(finished)))),
        forall|s:S| #[trigger] waiting(s) ==> !finished(s),
        forall|s:S,t:S| #[trigger] next(s,t) && !finished(s) && finished(t)
            && (persistent ==> keep(s,t)) ==> exit(s,t),
    ensures model.entails(lift_state(waiting).leads_to(lift_action(exit))),
{
    let live=lift_state(waiting);
    let absent=always(lift_state(finished));
    let edge=lift_action(exit);
    assert forall|e:Execution<S>| #[trigger] model.satisfied_by(e) implies
        live.leads_to(edge).satisfied_by(e) by {
        specialize(model,live.leads_to(absent),e);
        specialize(model,always(lift_action(next)),e);
        if persistent {specialize(model,always(lift_action(keep)),e);}
        assert forall|i:nat| #[trigger] live.implies(eventually(edge)).satisfied_by(e.suffix(i)) by {
            if live.satisfied_by(e.suffix(i)) {
                assert(waiting(e.suffix(i).head()));
                assert(live.implies(eventually(absent)).satisfied_by(e.suffix(i)));
                assert(eventually(absent).satisfied_by(e.suffix(i)));
                let n=choose|n:nat| #[trigger] absent.satisfied_by(e.suffix(i).suffix(n));
                assert(absent.satisfied_by(e.suffix(i).suffix(n)));
                assert(lift_state(finished).satisfied_by(e.suffix(i).suffix(n).suffix(0)));
                assert(finished(e.suffix(i+n).head()));
                locate_exit(e,i,n,persistent,next,keep,finished,exit);
            }
        }
    }
}

proof fn terminal_service(model:TempPred<Turn>,persistent:bool)
    requires model.entails(always(lift_action(queue_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
        persistent ==> model.entails(always(lift_action(retained()))),
    ensures model.entails(lift_state(registered()).leads_to(lift_action(terminal(persistent)))),
{
    registered_ticket_resolves(model);
    assert forall|s:Turn,t:Turn| #[trigger] queue_next()(s,t) && !done()(s) && done()(t)
        && (persistent ==> retained()(s,t)) implies terminal(persistent)(s,t) by {
        crossing(s,t,persistent);
    }
    resolve_exit(model,persistent,queue_next(),retained(),registered(),done(),terminal(persistent));
}
}

verus! {
struct Window { turn:Turn,allowance:nat }

// With the head and selections fixed, removing supply increases the
// rank only if an overdue head loses its final available item.
spec fn setback(q:Prefix,after:usize)->nat {
    if q.overdue.contains(q.head) && q.available>0 && after==0 {1nat} else {0nat}
}

spec fn swapped(s:Window,t:Window)->bool {
    &&& valid(s.turn.q) && !s.turn.q.writer && !done()(s.turn)
    &&& s.turn.q.available>s.turn.q.overdue.len()
    &&& (t.allowance+setback(s.turn.q,0)==s.allowance
        || (cfg!(repeat_swap_control) && t.allowance==s.allowance))
    &&& t.turn.last==Event::Other
    &&& t.turn.q==(Prefix{available:0,..s.turn.q})
}

fn physical_reader_batch<T>(fifo:&mut std::collections::VecDeque<T>,
    out:&mut std::collections::VecDeque<T>,reserved:usize,Ghost(s):Ghost<Window>)
    ->(result:(bool,Ghost<Window>))
    requires valid(s.turn.q),!s.turn.q.writer,!done()(s.turn),
        old(fifo)@.len()>reserved ==> setback(s.turn.q,0)<=s.allowance,
        old(fifo)@.len()==s.turn.q.available,old(out)@.len()==0,
        s.turn.q.overdue.len()<=reserved,
    ensures result.0==(old(fifo)@.len()>reserved),
        if result.0 {
            &&& final(out)@==old(fifo)@ && final(fifo)@.len()==0
            &&& swapped(s,result.1@) && valid(result.1@.turn.q)
        } else {
            &&& final(out)@==old(out)@ && final(fifo)@==old(fifo)@
            &&& result.1@==s
        },
{
    if unreserved(fifo.len(),reserved)==0 {return (false,Ghost(s));}
    batch_transfer::swap(fifo,out);
    let ghost q=Prefix{available:0,..s.turn.q};
    let ghost t=Window{turn:Turn{q,last:Event::Other},allowance:(s.allowance-setback(s.turn.q,q.available)) as nat};
    assert(covers(q.live.difference(q.selected),q.selected,0));
    (true,Ghost(t))
}

// Offer::drop removes two entries only while the offer is live.
// Once a peer took the offer, dropping its sender is a stuttering step.
spec fn revoked(s:Window,t:Window)->bool {
    &&& valid(s.turn.q) && !s.turn.q.writer && !done()(s.turn)
    &&& t.allowance+setback(s.turn.q,t.turn.q.available)==s.allowance
    &&& t.turn.last==Event::Other
    &&& t.turn.q.available+1==s.turn.q.available
    &&& t.turn.q==(Prefix{available:t.turn.q.available,..s.turn.q})
}

fn physical_offer_withdrawal<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,T>,
    id:u128,Ghost(s):Ghost<Window>)->(out:(Option<W>,Option<T>,Ghost<Window>))
    requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==s.turn.q.available,
        valid(s.turn.q),!s.turn.q.writer,!done()(s.turn),
        old(offers)@.contains_key(id) && s.turn.q.available==1 && s.turn.q.overdue.contains(s.turn.q.head)
            ==> s.allowance>0,
    ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
        final(writers)@==old(writers)@.remove(id),final(offers)@==old(offers)@.remove(id),
        final(writers)@.dom()==final(offers)@.dom(),final(offers)@.dom().len()==out.2@.turn.q.available,
        valid(out.2@.turn.q),
        if old(offers)@.contains_key(id) {
            revoked(s,out.2@) && out.0==Some(old(writers)@[id]) && out.1==Some(old(offers)@[id])
        } else {
            out.0.is_none() && out.1.is_none() && out.2@==s
        },
{
    let observer=withdraw(writers,id);
    let value=withdraw(offers,id);
    let ghost remaining=offers@.dom().len() as usize;
    let ghost q=Prefix{available:remaining,..s.turn.q};
    let ghost t=Window{turn:Turn{q,last:Event::Other},allowance:(s.allowance-setback(s.turn.q,q.available)) as nat};
    proof {
        assert(writers@.dom() =~= offers@.dom());
        assert(offers@.dom() =~= old(offers)@.dom().remove(id));
        if old(offers)@.contains_key(id) {
            assert(offers@.dom().len()+1==old(offers)@.dom().len());
            let waiting=q.live.difference(q.selected);
            assert(covers(waiting,q.selected,s.turn.q.available as nat));
            assert forall|k:u128| #[trigger] waiting.contains(k) implies
                remaining<=ahead(q.selected,k).len() by {}
            assert(valid(q));
        }
    }
    if value.is_some() {(observer,value,Ghost(t))} else {(observer,value,Ghost(s))}
}

spec fn window_step()->ActionPred<Window>{
    |s:Window,t:Window|swapped(s,t) || revoked(s,t) || (s.allowance==t.allowance && queue_next()(s.turn,t.turn))
}
spec fn window_rank(s:Window)->nat{
    if done()(s.turn) {0nat} else {remaining(s.turn)+2*s.allowance}
}
spec fn window_duties()->progress::Duties<Window,Role>{
    progress::Duties{next:window_step(),service:|s:Window,t:Window|service()(s.turn,t.turn),
        role:|s:Window|role(s.turn),rank:|s:Window|window_rank(s)}
}

proof fn window_descent(s:Window,t:Window)
    requires window_step()(s,t),
    ensures window_rank(t)<=window_rank(s),
        service()(s.turn,t.turn) && window_rank(s)>0 ==> window_rank(t)<window_rank(s),
        window_rank(s)==window_rank(t) ==> role(s.turn)==role(t.turn),
        done()(s.turn)==(window_rank(s)==0),done()(t.turn)==(window_rank(t)==0),
{
    if swapped(s,t) || revoked(s,t) {
        assert(s.turn.q.live.len()>0);
        assert(!done()(t.turn));
        let cost=setback(s.turn.q,t.turn.q.available);
        assert(phase(t.turn.q)==phase(s.turn.q)+cost);
        if cost>0 {
            assert(window_rank(t)<window_rank(s));
        } else {
            assert(role(s.turn)==role(t.turn));
            assert(!service()(s.turn,t.turn));
        }
    } else {
        descent(s.turn,t.turn);
        assert(done()(s.turn) ==> done()(t.turn));
    }
}

proof fn finite_batches(model:TempPred<Window>)
    requires model.entails(always(lift_action(window_step()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(window_duties().duty(r))),
    ensures model.entails(lift_state(|s:Window|registered()(s.turn)).leads_to(
        always(lift_state(|s:Window|done()(s.turn))))),
{
    let d=window_duties();
    assert forall|s:Window| #[trigger] enabled(d.service)(s) by {
        let last=match role(s.turn) {
            Role::Owner(k)=>Event::Poll(k),
            Role::Supply=>Event::Supply,
            Role::Done=>Event::Other,
        };
        let t=Window{turn:Turn{last,..s.turn},..s};
        assert((d.service)(s,t));
    }
    assert forall|s:Window,t:Window| #[trigger] window_step()(s,t) implies {
        &&& window_rank(t)<=window_rank(s)
        &&& service()(s.turn,t.turn) && window_rank(s)>0 ==> window_rank(t)<window_rank(s)
        &&& window_rank(s)==window_rank(t) ==> role(s.turn)==role(t.turn)
        &&& done()(s.turn)==(window_rank(s)==0) && done()(t.turn)==(window_rank(t)==0)
    } by {window_descent(s,t);}
    assert(d.valid());
    d.settle(model,|s:Window|registered()(s.turn),|s:Window|done()(s.turn));
}
}

verus! {
proof fn finite_batch_terminal(model:TempPred<Window>,persistent:bool)
    requires model.entails(always(lift_action(window_step()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(window_duties().duty(r))),
        persistent ==> model.entails(always(lift_action(|s:Window,t:Window|retained()(s.turn,t.turn)))),
    ensures model.entails(lift_state(|s:Window|registered()(s.turn)).leads_to(
        lift_action(|s:Window,t:Window|terminal(persistent)(s.turn,t.turn)))),
{
    finite_batches(model);
    let live=|s:Window|registered()(s.turn);
    let finished=|s:Window|done()(s.turn);
    let keep=|s:Window,t:Window|retained()(s.turn,t.turn);
    let exit=|s:Window,t:Window|terminal(persistent)(s.turn,t.turn);
    assert forall|s:Window,t:Window| #[trigger] window_step()(s,t) && !finished(s) && finished(t)
        && (persistent ==> keep(s,t)) implies exit(s,t) by {
        assert(!swapped(s,t) && !revoked(s,t));
        crossing(s.turn,t.turn,persistent);
    }
    resolve_exit(model,persistent,window_step(),keep,live,finished,exit);
}
}

verus! {
fn publish_offer<T,W>(writers:&mut BTreeMap<u128,W>,next:&mut u128,observer:W,
    offers:&mut BTreeMap<u128,T>,value:T,readers:&mut BTreeMap<u128,W>,used:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(u128,Option<(u128,W)>,Ghost<Prefix>))
    requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        fresh(old(writers)@,*old(next)),*old(next)<u128::MAX,used<usize::MAX,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        fresh(final(writers)@,*final(next)),out.0==*old(next),*final(next)==out.0+1,
        final(writers)@==old(writers)@.insert(out.0,observer),
        final(offers)@==old(offers)@.insert(out.0,value),
        final(writers)@.dom()==final(offers)@.dom(),
        final(offers)@.dom().len()==out.2@.available,step(q,out.2@,Event::Supply),
        reader_arrival(old(readers)@,final(readers)@,selected,out.1,q,out.2@),
        out.1.is_some() ==> old(readers)@.contains_key(out.1.unwrap().0)
            && out.1.unwrap().1==old(readers)@[out.1.unwrap().0],
{
    let id=book(writers,next,observer);
    assert(!old(writers)@.contains_key(id));
    live_offer::put(offers,id,value);
    let (reader,t)=physical_supply(readers,false,used,usize::MAX,Ghost(q),Ghost(selected));
    assert(writers@.dom() =~= offers@.dom());
    assert(offers@.dom() =~= old(offers)@.dom().insert(id));
    (id,reader,t)
}
}

verus! {
fn accept_selected<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,T>,
    readers:&mut BTreeMap<u128,W>,id:u128,wake:W,used:usize,older:usize,left:u32,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:((W,T),W,Option<(u128,W)>,Ghost<Turn>,u32))
    requires left>0,btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,id==q.target,
        older==ahead(overdue,id).len(),older<used,selected.contains(id),
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        overdue.subset_of(old(readers)@.dom().union(selected)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        final(writers)@.dom()==final(offers)@.dom(),out.1==wake,out.4+1==left,
        out.2.is_none(),final(readers)@==old(readers)@,
        live_offer::taken(old(writers)@,old(offers)@,final(writers)@,final(offers)@,out.0),
        final(offers)@.dom().len()==out.3@.q.available,
        queue_next()(Turn{q,last:Event::Other},out.3@),
        terminal(true)(Turn{q,last:Event::Other},out.3@),
{
    let (ok,old_wake,forward,t)=physical_selected(readers,false,used,usize::MAX,
        id,wake,used,older,Ghost(q),Ghost(selected),Ghost(overdue));
    assert(ok);
    let (after_charge,yielded)=quota::charge(left);
    assert(!yielded);
    let pair=live_offer::take(writers,offers);
    let ghost after=Turn{q:t@,last:Event::Poll(id)};
    proof {
        let before=Turn{q,last:Event::Other};
        assert(q.live.contains(id));
        assert(queue_next()(before,after));
        assert(ahead(q.overdue,id) =~= ahead(overdue,id));
        assert(q.available>ahead(q.overdue,id).len());
        assert(t@.live==q.live.remove(id));
        assert(done()(after));
        crossing(before,after,true);
    }
    (pair,old_wake.unwrap(),forward,Ghost(after),after_charge)
}
}

use vstd::simple_pptr::{PPtr as OfferPtr,PointsTo as OfferRight};

verus! {
type Claims<T>=Map<u128,OfferRight<T>>;

spec fn claim_table<T>(offers:Map<u128,OfferPtr<T>>,rights:Claims<T>)->bool{
    &&& offers.dom()==rights.dom()
    &&& forall|id:u128| #[trigger] rights.contains_key(id) ==>
        rights[id].is_init() && rights[id].pptr()==offers[id]
}

fn reserve_offer<T,W>(writers:&mut BTreeMap<u128,W>,next:&mut u128,observer:W,
    offers:&mut BTreeMap<u128,OfferPtr<T>>,Tracked(r):Tracked<&mut Claims<T>>,value:T,readers:&mut BTreeMap<u128,W>,used:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(u128,Option<(u128,W)>,Ghost<Prefix>))
    requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        fresh(old(writers)@,*old(next)),*old(next)<u128::MAX,used<usize::MAX,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
    ensures claim_table(final(offers)@,*final(r)),
        btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        fresh(final(writers)@,*final(next)),out.0==*old(next),*final(next)==out.0+1,
        final(writers)@==old(writers)@.insert(out.0,observer),
        final(writers)@.dom()==final(offers)@.dom(),
        final(offers)@.dom().len()==out.2@.available,step(q,out.2@,Event::Supply),
        reader_arrival(old(readers)@,final(readers)@,selected,out.1,q,out.2@),
        !old(r).contains_key(out.0),final(r).contains_key(out.0),
        final(r)[out.0].value()==value,final(r).remove(out.0)==*old(r),
{
    let (ptr,Tracked(right))=OfferPtr::new(value);
    let (id,wake,t)=publish_offer(writers,next,observer,offers,ptr,readers,used,Ghost(q),Ghost(selected));
    proof {
        assert(!old(writers)@.contains_key(id));
        assert(!old(r).contains_key(id));
        r.tracked_insert(id,right);
        assert(r.remove(id) =~= *old(r));
        assert(r.dom() =~= offers@.dom());
        assert forall|k:u128| #[trigger] r.contains_key(k) implies
            r[k].is_init() && r[k].pptr()==offers@[k] by {
            if k!=id {assert(old(r).contains_key(k));}
        }
    }
    (id,wake,t)
}

fn dispatch_supply<T,W,F,A:Fn(W)->Option<F>,D:Fn(F)>(writers:&mut BTreeMap<u128,OfferPtr<W>>,next:&mut u128,observer:W,
    offers:&mut BTreeMap<u128,OfferPtr<T>>,Tracked(r):Tracked<&mut Claims<T>>,value:T,readers:&mut BTreeMap<u128,OfferPtr<W>>,used:usize,
    Tracked(wr):Tracked<&mut Claims<W>>,Tracked(rr):Tracked<&mut Claims<W>>,invoke:A,dispose:D,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>)
    ->(out:(u128,Ghost<Option<(u128,OfferPtr<W>)>>,Ghost<Prefix>,Ghost<Option<F>>))
    requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        fresh(old(writers)@,*old(next)),*old(next)<u128::MAX,used<usize::MAX,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),
        claim_table(old(writers)@,*old(wr)),claim_table(old(readers)@,*old(rr)),
        forall|w:W| #[trigger] invoke.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures claim_table(final(offers)@,*final(r)),claim_table(final(writers)@,*final(wr)),
        claim_table(final(readers)@,*final(rr)),
        btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        fresh(final(writers)@,*final(next)),out.0==*old(next),*final(next)==out.0+1,
        final(writers)@.dom()==final(offers)@.dom(),
        final(offers)@.dom().len()==out.2@.available,step(q,out.2@,Event::Supply),
        reader_arrival(old(readers)@,final(readers)@,selected,out.1@,q,out.2@),
        !old(r).contains_key(out.0),final(r).contains_key(out.0),
        final(r)[out.0].value()==value,final(r).remove(out.0)==*old(r),
        !old(wr).contains_key(out.0),final(wr).contains_key(out.0),
        final(wr)[out.0].value()==observer,final(wr).remove(out.0)==*old(wr),
        if let Some((k,_))=out.1@ {
            &&& old(rr).contains_key(k) && *final(rr)==old(rr).remove(k)
            &&& invoke.ensures((old(rr)[k].value(),),out.3@)
            &&& out.3@.is_some() ==> dispose.ensures((out.3@.unwrap(),),())
        } else {
            &&& old(rr).is_empty() && *final(rr)==*old(rr) && out.3@.is_none()
        },
{
    let (ptr,Tracked(writer))=OfferPtr::new(observer);
    let (id,wake,t)=reserve_offer(writers,next,ptr,offers,Tracked(r),value,readers,
        used,Ghost(q),Ghost(selected));
    proof {
        assert(!old(wr).contains_key(id));
        wr.tracked_insert(id,writer);
        assert(wr.remove(id) =~= *old(wr));
        assert(wr.dom() =~= writers@.dom());
        assert forall|k:u128| #[trigger] wr.contains_key(k) implies
            wr[k].is_init() && wr[k].pptr()==writers@[k] by {
            if k!=id {assert(old(wr).contains_key(k));}
        }
    }
    let ghost selected_wake=wake;
    if let Some((k,reader))=wake {
        assert(rr.contains_key(k));
        let tracked right=rr.tracked_remove(k);
        proof {
            assert(rr.dom() =~= readers@.dom());
            assert forall|j:u128| #[trigger] rr.contains_key(j) implies
                rr[j].is_init() && rr[j].pptr()==readers@[j] by {assert(old(rr).contains_key(j));}
        }
        let fault=invoke(reader.into_inner(Tracked(right)));
        let ghost receipt=fault;
        if let Some(payload)=fault {dispose(payload);}
        (id,Ghost(selected_wake),t,Ghost(receipt))
    } else {
        assert(rr.dom() =~= Set::empty());
        (id,Ghost(selected_wake),t,Ghost(None))
    }
}

fn consume_offer<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,OfferPtr<T>>,
    Tracked(r):Tracked<&mut Claims<T>>,
    readers:&mut BTreeMap<u128,W>,id:u128,wake:W,used:usize,older:usize,left:u32,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<(W,T)>,W,Option<(u128,W)>,Ghost<Turn>,u32,Ghost<Option<u128>>))
    requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,id==q.target,
        older==ahead(overdue,id).len(),older<used,selected.contains(id),
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        overdue.subset_of(old(readers)@.dom().union(selected)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
    ensures claim_table(final(offers)@,*final(r)),
        btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        final(writers)@.dom()==final(offers)@.dom(),out.1==wake,
        final(offers)@.dom().len()==out.3@.q.available,
        out.2.is_none(),final(readers)@==old(readers)@,
        out.5@.is_some()==(left>0),out.0.is_some()==(left>0),out.4+(if out.0.is_some() {1int} else {0int})==left,
        left==0 ==> {
            &&& *final(r)==*old(r) && final(writers)@==old(writers)@ && out.2.is_none()
            &&& final(offers)@==old(offers)@ && final(readers)@==old(readers)@
            &&& out.3@.q==q && out.3@.last==Event::Other
        },
        queue_next()(Turn{q,last:Event::Other},out.3@),
        left>0 ==> terminal(true)(Turn{q,last:Event::Other},out.3@),
        left>0 ==> {
            let k=out.5@.unwrap();
            &&& old(r).contains_key(k) && *final(r)==old(r).remove(k)
            &&& out.0==Some((old(writers)@[k],old(r)[k].value()))
            &&& final(writers)@==old(writers)@.remove(k)
            &&& forall|j:u128| #[trigger] old(r).contains_key(j) ==> k<=j
        },
{
    if left==0 && admits(used,older) {
        return (None,wake,None,Ghost(Turn{q,last:Event::Other}),left,Ghost(None));
    }
    let ((observer,ptr),old_wake,forward,t,remaining)=accept_selected(writers,offers,readers,id,wake,
        used,older,left,Ghost(q),Ghost(selected),Ghost(overdue));
    let ghost k=choose|k:u128| {
        &&& old(writers)@.contains_key(k) && (observer,ptr)==(old(writers)@[k],old(offers)@[k])
        &&& writers@==#[trigger] old(writers)@.remove(k) && offers@==old(offers)@.remove(k)
        &&& forall|j:u128| #[trigger] old(writers)@.contains_key(j) ==> k<=j
    };
    assert(r.contains_key(k));
    let tracked right=r.tracked_remove(k);
    proof {
        assert(r.dom() =~= offers@.dom());
        assert forall|j:u128| #[trigger] r.contains_key(j) implies
            r[j].is_init() && r[j].pptr()==offers@[j] by {assert(old(r).contains_key(j));}
        assert forall|j:u128| #[trigger] old(r).contains_key(j) implies k<=j by {
            assert(old(writers)@.contains_key(j));
        }
    }
    let value=ptr.into_inner(Tracked(right));
    assert(*r==old(r).remove(k));
    (Some((observer,value)),old_wake,forward,t,remaining,Ghost(Some(k)))
}
}

verus! {
// A granted reader cannot forward an unrelated reader. Retire the
// local clone before invoking the matched writer and returning its value.
// Deferral retires only that clone and leaves both maps unchanged.
fn deliver_offer<T,W,F,A:Fn(W)->Option<F>,R:Fn(W),D:Fn(F)>(writers:&mut BTreeMap<u128,OfferPtr<W>>,offers:&mut BTreeMap<u128,OfferPtr<T>>,
    Tracked(r):Tracked<&mut Claims<T>>,
    Tracked(wr):Tracked<&mut Claims<W>>,invoke:A,retire:R,dispose:D,
    readers:&mut BTreeMap<u128,OfferPtr<W>>,id:u128,wake:W,used:usize,older:usize,left:u32,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<T>,Ghost<Turn>,u32,Ghost<Option<u128>>,Ghost<Option<F>>))
    requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),btree_map_wf(old(readers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==used,
        valid(q),q.live.contains(q.target),!q.writer,q.available==used,id==q.target,
        older==ahead(overdue,id).len(),older<used,selected.contains(id),
        forall|k:u128| #[trigger] old(readers)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(readers)@.dom(),selected,service_count(false,used,usize::MAX)),
        overdue.subset_of(old(readers)@.dom().union(selected)),
        q.live==through(old(readers)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
        claim_table(old(writers)@,*old(wr)),
        forall|w:W| #[trigger] retire.requires((w,)),
        forall|w:W| #[trigger] invoke.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures claim_table(final(offers)@,*final(r)),claim_table(final(writers)@,*final(wr)),
        btree_map_wf(final(writers)),btree_map_wf(final(offers)),btree_map_wf(final(readers)),
        final(writers)@.dom()==final(offers)@.dom(),final(readers)@==old(readers)@,
        final(offers)@.dom().len()==out.1@.q.available,retire.ensures((wake,),()),
        queue_next()(Turn{q,last:Event::Other},out.1@),
        out.3@.is_some()==(left>0),out.0.is_some()==(left>0),
        out.2+(if out.0.is_some() {1int} else {0int})==left,
        left==0 ==> {
            &&& *final(r)==*old(r) && *final(wr)==*old(wr) && out.4@.is_none()
            &&& final(writers)@==old(writers)@ && final(offers)@==old(offers)@
            &&& out.1@.q==q && out.1@.last==Event::Other
        },
        left>0 ==> {
            let k=out.3@.unwrap();
            &&& terminal(true)(Turn{q,last:Event::Other},out.1@)
            &&& old(r).contains_key(k) && *final(r)==old(r).remove(k)
            &&& old(wr).contains_key(k) && *final(wr)==old(wr).remove(k)
            &&& out.0==Some(old(r)[k].value())
            &&& invoke.ensures((old(wr)[k].value(),),out.4@)
            &&& out.4@.is_some() ==> dispose.ensures((out.4@.unwrap(),),())
            &&& forall|j:u128| #[trigger] old(r).contains_key(j) ==> k<=j
        },
{
    let (ptr,Tracked(owner))=OfferPtr::new(wake);
    let (pair,unused,forward,turn,remaining,key)=consume_offer(writers,offers,Tracked(r),
        readers,id,ptr,used,older,left,Ghost(q),Ghost(selected),Ghost(overdue));
    assert(forward.is_none());
    retire(unused.into_inner(Tracked(owner)));
    if let Some((observer,value))=pair {
        let ghost k=key@.unwrap();
        assert(old(writers)@.contains_key(k));
        assert(wr.contains_key(k));
        let tracked right=wr.tracked_remove(k);
        proof {
            assert(wr.dom() =~= writers@.dom());
            assert forall|j:u128| #[trigger] wr.contains_key(j) implies
                wr[j].is_init() && wr[j].pptr()==writers@[j] by {assert(old(wr).contains_key(j));}
        }
        let fault=invoke(observer.into_inner(Tracked(right)));
        let ghost receipt=fault;
        if let Some(payload)=fault {dispose(payload);}
        (Some(value),turn,remaining,key,Ghost(receipt))
    } else {
        (None,turn,remaining,key,Ghost(None))
    }
}

fn reclaim_offer<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,OfferPtr<T>>,
    Tracked(r):Tracked<&mut Claims<T>>,id:u128,Ghost(s):Ghost<Window>)
    ->(out:(Option<W>,Option<T>,Ghost<Window>))
    requires claim_table(old(offers)@,*old(r)),btree_map_wf(old(writers)),btree_map_wf(old(offers)),
        old(writers)@.dom()==old(offers)@.dom(),old(offers)@.dom().len()==s.turn.q.available,
        valid(s.turn.q),!s.turn.q.writer,!done()(s.turn),
        old(r).contains_key(id) && s.turn.q.available==1 && s.turn.q.overdue.contains(s.turn.q.head)
            ==> s.allowance>0,
    ensures claim_table(final(offers)@,*final(r)),btree_map_wf(final(writers)),btree_map_wf(final(offers)),
        final(writers)@==old(writers)@.remove(id),final(offers)@==old(offers)@.remove(id),
        final(writers)@.dom()==final(offers)@.dom(),final(offers)@.dom().len()==out.2@.turn.q.available,
        valid(out.2@.turn.q),*final(r)==old(r).remove(id),
        if old(r).contains_key(id) {
            revoked(s,out.2@) && out.0==Some(old(writers)@[id]) && out.1==Some(old(r)[id].value())
        } else {
            out.0.is_none() && out.1.is_none() && out.2@==s
        },
{
    let (observer,value,t)=physical_offer_withdrawal(writers,offers,id,Ghost(s));
    let result=if let Some(ptr)=value {
        assert(r.contains_key(id));
        let tracked right=r.tracked_remove(id);
        Some(ptr.into_inner(Tracked(right)))
    } else {
        assert(!r.contains_key(id));
        assert(*r =~= old(r).remove(id));
        None
    };
    proof {
        assert(r.dom() =~= offers@.dom());
        assert forall|k:u128| #[trigger] r.contains_key(k) implies
            r[k].is_init() && r[k].pptr()==offers@[k] by {assert(old(r).contains_key(k));}
    }
    (observer,result,t)
}
}


verus! {
struct Recovery { waiting:Turn,supplied:Turn,deferred:Turn }

spec fn retried(q:Prefix,path:Recovery,end:Turn)->bool {
    let start=Turn{q,last:Event::Other};
    &&& queue_next()(start,path.waiting) && path.waiting.last==Event::Poll(q.target)
    &&& queue_next()(path.waiting,path.supplied) && path.supplied.last==Event::Supply
    &&& queue_next()(path.supplied,path.deferred) && path.deferred.last==Event::Other
    &&& queue_next()(path.deferred,end) && terminal(true)(path.deferred,end)
    &&& role(path.waiting)==Role::Supply && remaining(path.waiting)<=remaining(start)
    &&& role(path.supplied)==Role::Owner(q.target)
    &&& remaining(path.supplied)<remaining(path.waiting)
    &&& remaining(path.deferred)==remaining(path.supplied)
    &&& role(path.deferred)==role(path.supplied) && remaining(end)==0
}

// A selected reader finds its offer gone. Arbitrary younger waiters
// remain registered throughout the restoration and its next quota yield.
#[verifier::rlimit(24)]
fn recover_after_loss<T,W,F,A:Fn(W)->Option<F> + Copy,R:Fn(W) + Copy,D:Fn(F) + Copy>(
    readers:&mut BTreeMap<u128,OfferPtr<W>>,Tracked(rr):Tracked<&mut Claims<W>>,
    id:u128,restored:W,deferred:W,admitted:W,writer:W,value:T,
    invoke:A,retire:R,dispose:D,Ghost(q):Ghost<Prefix>)
    ->(out:(T,Ghost<Turn>,Ghost<Option<F>>,Ghost<Option<F>>,Ghost<Recovery>))
    requires btree_map_wf(old(readers)),claim_table(old(readers)@,*old(rr)),
        valid(q),!q.writer,q.head==id,q.target==id,q.available==0,
        q.live.contains(id),q.selected.contains(id),
        forall|k:u128| #[trigger] old(readers)@.contains_key(k) ==> id<k,
        forall|w:W| #[trigger] invoke.requires((w,)),
        forall|w:W| #[trigger] retire.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures btree_map_wf(final(readers)),final(readers)@==old(readers)@,*final(rr)==*old(rr),
        out.0==value,done()(out.1@),retried(q,out.4@,out.1@),
        invoke.ensures((restored,),out.2@),invoke.ensures((writer,),out.3@),
        retire.ensures((deferred,),()),retire.ensures((admitted,),()),
        out.2@.is_some() ==> dispose.ensures((out.2@.unwrap(),),()),
        out.3@.is_some() ==> dispose.ensures((out.3@.unwrap(),),()),
{
    let ghost empty=Set::<u128>::empty();
    let ghost one=empty.insert(id);
    assert(!readers@.contains_key(id));
    assert(!rr.contains_key(id));
    assert(q.live =~= one);
    assert(q.selected =~= one);
    let (ptr,Tracked(owner))=OfferPtr::new(restored);
    let lost=first_loss(readers,id,ptr,Ghost(q));
    proof {
        rr.tracked_insert(id,owner);
        assert(rr.dom() =~= readers@.dom());
        assert forall|k:u128| #[trigger] rr.contains_key(k) implies
            rr[k].is_init() && rr[k].pptr()==readers@[k] by {
            if k!=id {assert(old(rr).contains_key(k));}
        }
        assert(lost@.selected =~= empty);
        assert(lost@.overdue =~= one);
        assert(through(readers@.dom().union(empty),id) =~= one);
        assert(through(empty,id) =~= empty);
    }
    let mut writers:BTreeMap<u128,OfferPtr<W>>=BTreeMap::new();
    let mut offers:BTreeMap<u128,OfferPtr<T>>=BTreeMap::new();
    let tracked mut wr:Claims<W>=Map::tracked_empty();
    let tracked mut r:Claims<T>=Map::tracked_empty();
    let mut next=0u128;
    let ghost publication=readers@;
    let ghost before=*rr;
    let (key,chosen,t,read_fault)=dispatch_supply(&mut writers,&mut next,writer,
        &mut offers,Tracked(&mut r),value,readers,0,Tracked(&mut wr),Tracked(&mut *rr),
        invoke,dispose,lost,Ghost(empty));
    proof {
        assert(chosen@.is_some());
        let k=chosen@.unwrap().0;
        assert(publication.contains_key(id));
        assert(k<=id);
        assert(publication.contains_key(k));
        if k!=id {assert(old(readers)@.contains_key(k));}
        assert(k==id);
        assert(readers@ =~= old(readers)@);
        assert(*rr==before.remove(id));
        assert(*rr =~= *old(rr));
        assert(before[id].value()==restored);
        assert(t@.overdue==one);
        assert(r.dom() =~= empty.insert(key));
        assert(wr.dom() =~= empty.insert(key));
        assert(through(one,id) =~= one);
        assert(ahead(one,id) =~= empty);
        assert(one.len()==1);
    }
    let (surplus,next_turn)=physical_fresh(1,1,false,t,Ghost(one));
    assert(!surplus);
    let (pending,held,_,_,_)=deliver_offer(&mut writers,&mut offers,Tracked(&mut r),
        Tracked(&mut wr),invoke,retire,dispose,readers,id,deferred,1,0,0,next_turn,Ghost(one),Ghost(one));
    assert(pending.is_none() && held@.q==t@);
    let (result,turn,_,ticket,write_fault)=deliver_offer(&mut writers,&mut offers,Tracked(&mut r),
        Tracked(&mut wr),invoke,retire,dispose,readers,id,admitted,1,0,1,t,Ghost(one),Ghost(one));
    assert(ticket@.unwrap()==key);
    assert(r.dom() =~= empty);
    assert(wr.dom() =~= empty);
    let ghost waiting=Turn{q:lost@,last:Event::Poll(id)};
    let ghost supplied=Turn{q:t@,last:Event::Supply};
    proof {
        assert(lost@.head==id && t@.head==id);
        descent(Turn{q,last:Event::Other},waiting);
        assert(service()(waiting,supplied));
        descent(waiting,supplied);
        assert(terminal(true)(held@,turn@));
        descent(held@,turn@);
    }
    (result.unwrap(),turn,read_fault,write_fault,Ghost(Recovery{waiting,supplied,deferred:held@}))
}
}

verus! {
// Selected send or receive loses at exhausted quota. Dispatch the
// displaced older observer before the target is immediately dropped.
// The isolated callback is assumed to return without changing this queue.
fn withdraw_after_loss<W,A:FnOnce(W)>(
    waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,
    writer:bool,used:usize,limit:usize,id:u128,wake:W,available:usize,older:usize,
    reserved_after:usize,sleepers:usize,dispatch:A,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(W,bool,Ghost<Prefix>,Ghost<Prefix>,Ghost<Option<W>>))
    requires witnesses(old(waiting)@,*old(book)),btree_map_wf(old(waiting)),
        valid(q),q.live.contains(q.target),id==q.target,
        writer==q.writer,used<=limit,available==q.available,available<=older,
        if writer {available==limit-used} else {available==used},
        older==ahead(overdue,id).len(),selected.contains(id),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> !selected.contains(k),
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_after==overdue.remove(id).len(),
        q.live==through(old(waiting)@.dom().union(selected),q.target),
        q.selected==through(selected,q.target),q.overdue==through(overdue,q.target),
        forall|w:W| #[trigger] dispatch.requires((w,)),
    ensures witnesses(final(waiting)@,*final(book)),btree_map_wf(final(waiting)),
        out.0==wake && !final(book).contains_key(id),
        out.1==(!writer && sleepers>0 && used>reserved_after),
        out.4@.is_some()==(available>0 && earlier(old(waiting)@.dom(),id)),
        out.4@.is_some() ==> dispatch.ensures((out.4@.unwrap(),),()),
        step(q,out.2@,Event::Poll(id)),step(out.2@,out.3@,Event::Cancel(id)),
        out.3@.live==q.live.remove(id),out.3@.available==available,
        ({
            let s=Turn{q,last:Event::Other};
            let t=Turn{q:out.2@,last:Event::Poll(id)};
            let u=Turn{q:out.3@,last:Event::Cancel(id)};
            &&& remaining(u)<remaining(s)
            &&& terminal(false)(t,u) && !terminal(true)(t,u)
        }),
{
    let (granted,unused,peer,middle,forward,balance)=service_with_owner(waiting,
        Tracked(&mut *book),writer,used,limit,id,wake,available,older,0,
        Ghost(q),Ghost(selected),Ghost(overdue));
    let ghost before=*book;
    let ghost sent=peer;
    let ghost chosen=match forward@ {
        None=>selected.remove(id),Some((k,_))=>selected.remove(id).insert(k),
    };
    proof {
        assert(!granted && unused.is_none() && balance==0);
        assert(before.contains_key(id) && before[id].value()==wake);
        assert(ahead(q.overdue,id) =~= ahead(overdue,id));
        assert(middle@.available==available && middle@.live==q.live);
        assert(overdue.insert(id).remove(id) =~= overdue.remove(id));
    }
    if let Some(w)=peer {dispatch(w);}
    let mut ticket=Some(id);
    let (retired,next,notify,end,_)=cancel_with_owner(waiting,Tracked(&mut *book),
        writer,used,limit,&mut ticket,reserved_after,sleepers,middle,
        Ghost(chosen),Ghost(overdue.insert(id)));
    assert(next.is_none() && retired==Some(wake));
    assert(*book==before.remove(id));
    (retired.unwrap(),notify,middle,end,Ghost(sent))
}
}

verus! {
// An older selected call withdraws with work available. Its forwarded
// observer can drop the awakened future before returning. That callback
// is already detached and the second cancellation forwards the next one.
fn withdraw_in_callback<W>(
    waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,
    writer:bool,used:usize,limit:usize,first:u128,target:u128,
    reserved_one:usize,reserved_two:usize,sleepers:usize,
    Ghost(q):Ghost<Prefix>,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(W,Option<W>,bool,bool,Ghost<Prefix>,Ghost<Prefix>))
    requires witnesses(old(waiting)@,*old(book)),btree_map_wf(old(waiting)),valid(q),
        target==q.target,q.live.contains(target),first<target,selected.contains(first),
        old(waiting)@.contains_key(target),
        forall|k:u128| #[trigger] old(waiting)@.dom().contains(k) ==> target<=k && !selected.contains(k),
        writer==q.writer,used<=limit,service_count(writer,used,limit)>0,
        if writer {q.available==limit-used} else {q.available==used},
        covers(old(waiting)@.dom(),selected,service_count(writer,used,limit)),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        reserved_one==overdue.remove(first).len(),
        reserved_two==overdue.remove(first).remove(target).len(),
        q.live==through(old(waiting)@.dom().union(selected),target),
        q.selected==through(selected,target),q.overdue==through(overdue,target),
    ensures witnesses(final(waiting)@,*final(book)),btree_map_wf(final(waiting)),
        out.0==old(book)[target].value(),!final(book).contains_key(target),
        out.2==(!writer && sleepers>0 && used>reserved_one),
        out.3==(!writer && sleepers>0 && used>reserved_two),
        step(q,out.4@,Event::Cancel(first)),step(out.4@,out.5@,Event::Cancel(target)),
        out.5@.live==q.live.remove(first).remove(target),
        out.1.is_some()==!old(book).remove(target).is_empty(),
        if let Some(w)=out.1 {
            exists|k:u128| #[trigger] old(book).contains_key(k) && target<k &&
                old(book)[k].value()==w && *final(book)==old(book).remove(target).remove(k)
        } else {*final(book)==old(book).remove(target)},
{
    let mut a=Some(first);
    let (old1,one,notify1,middle,chosen)=cancel_with_owner(waiting,Tracked(&mut *book),
        writer,used,limit,&mut a,reserved_one,sleepers,Ghost(q),Ghost(selected),Ghost(overdue));
    let ghost marked=overdue.remove(first);
    let ghost active=selected.remove(first).insert(target);
    proof {
        assert(old(waiting)@.dom().contains(target));
        assert(!old(waiting)@.is_empty());
        assert(chosen@.is_some());
        let k=chosen@.unwrap().0;
        assert(k<=target);
        assert(old(waiting)@.dom().contains(k));
        assert(k==target);
        assert(one==Some(old(book)[target].value()) && old1.is_none());
        assert(*book==old(book).remove(target));
        assert(middle@.live.contains(target));
        assert(middle@.available==q.available);
    }
    let ghost prior=*book;
    let mut b=Some(target);
    let (old2,two,notify2,end,next)=cancel_with_owner(waiting,Tracked(&mut *book),
        writer,used,limit,&mut b,reserved_two,sleepers,middle,Ghost(active),Ghost(marked));
    proof {
        assert(!prior.contains_key(target) && old2.is_none());
        assert(prior.dom()==old(book).dom().remove(target));
        if let Some((k,_))=next@ {
            assert(prior.contains_key(k));
            assert(old(book).contains_key(k));
            assert(old(waiting)@.dom().contains(k));
            assert(target<k && old(book)[k].value()==two.unwrap());
            assert(*book==old(book).remove(target).remove(k));
        } else {
            assert(prior.remove(target) =~= prior);
            assert(prior.is_empty());
        }
    }
    (one.unwrap(),two,notify1,notify2,middle,end)
}
}
