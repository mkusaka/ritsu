// New arrivals cannot change the prefix before an outstanding ticket.
// Polling a pre-existing peer may replace its observer or consume a
// reservation. Neither event can alter another waiter's grant or debt.
verus! {
spec fn touched<P,W>(a:Grant<P,W>,q:WakeRights<W>)->Grant<P,W>{
    Grant{queue:q,last:Change::Peer,..a}
}

proof fn preserve_grant<P,W>(a:Grant<P,W>,q:WakeRights<W>,changed:Option<u128>)
    requires valid_grant(a),
        forall|i:u128| #[trigger] q.contains_key(i) ==> q[i].is_init(),
        if let Some(i)=changed {
            &&& i!=a.key && q.contains_key(i) && q.remove(i)==a.queue.remove(i)
            &&& !a.queue.contains_key(i) ==> a.key<i
        } else {q==a.queue},
    ensures grant_step()(a,touched(a,q)),phase(a)==phase(touched(a,q)),
        right_at(a.queue,a.key)==right_at(q,a.key),
{
    if let Some(i)=changed {
        assert(a.queue.remove(i).contains_key(a.key)==q.remove(i).contains_key(a.key));
        if a.queue.contains_key(a.key) {
            assert(a.queue.remove(i)[a.key]==q.remove(i)[a.key]);
        }
    }
    assert(grant_step()(a,touched(a,q)));
    grant_projection(a,touched(a,q));
}

proof fn distinct_grants<P>(tracked h:Option<Waiting<P>>,tracked target:&Waiting<P>)
    ->(tracked out:Option<Waiting<P>>)
    requires h.is_some() ==> h.unwrap().id()==target.id(),
    ensures out.is_some()==h.is_some(),h.is_some() ==> {
        &&& h.unwrap().key()!=target.key()
        &&& out.unwrap().key()==h.unwrap().key()
        &&& out.unwrap().id()==h.unwrap().id()
        &&& out.unwrap().value()==h.unwrap().value()
    },
{
    if h.is_some() {
        let tracked mut peer=h.tracked_unwrap();
        peer.disjoint(target);
        Some(peer)
    } else {None}
}
}

macro_rules! peer_claim {
    ($name:ident,$pool:ident,$poll:ident,$link:ident,$armed:ident,$charged:ident) => {
        verus! {
            fn $name<P,W>(s:&mut $pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
                Ghost(a):Ghost<Grant<P,W>>,Tracked(target):Tracked<&Waiting<P>>,
                source:&mut Option<P>,ticket:&mut Option<u128>,
                Tracked(peer):Tracked<Option<Waiting<P>>>,wake:W)
                ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),
                    a.queue==*old(r),a.transfer==Transfer::Waiting,
                    target.id()==old(s).live@.id(),target.key()==a.key,target.value()==a.source,
                    old(source).is_some(),pending_handle(&old(s).live@,peer,*old(ticket),old(source).unwrap()),
                    old(ticket).is_some() || old(s).free>0 || old(s).next<u128::MAX,
                ensures final(s).inv(),$link(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
                    pending_handle(&final(s).live@,out.1@,*final(ticket),old(source).unwrap()),
                    final(s).live@@.contains_key(a.key),
                    final(s).$charged@@.dom().len()==old(s).$charged@@.dom().len()
                        +if out.0.is_some() {1nat}else{0nat},
                    grant_step()(a,touched(a,*final(r))),
                    right_at(a.queue,a.key)==right_at(*final(r),a.key),
                    out.0.is_some() ==> final(s).$armed(&out.0.unwrap()),
            {
                let tracked mut h=peer;
                proof {
                    target.agree(s.live.borrow());
                    h=distinct_grants(h,target);
                    assert(*ticket!=Some(a.key) && a.key<s.next);
                }
                let out=$poll(s,Tracked(r),source,ticket,Tracked(h),wake);
                proof {
                    if let Some(k)=*ticket {
                        if old(ticket).is_some() {
                            assert(old(r).contains_key(k));
                        }
                    }
                    preserve_grant(a,*r,*ticket);
                }
                out
            }
        }
    };
}
peer_claim!(peer_permit_history,Pool,poll_permit,same_pool,staged,held);
peer_claim!(peer_signal_history,Signals,poll_signal,linked,armed,staged);

verus! {
fn cancel_permit_history<P,W>(s:&mut Pool<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,Tracked(target):Tracked<&Waiting<P>>,pool:P,id:u128,
    Tracked(peer):Tracked<Waiting<P>>)->(out:(P,Option<W>,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),
        a.queue==*old(r),a.transfer==Transfer::Waiting,
        target.id()==old(s).live@.id(),target.key()==a.key,target.value()==a.source,
        peer.id()==target.id(),peer.key()==id,peer.value()==pool,
    ensures final(s).inv(),same_pool(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live@@==old(s).live@@.remove(id),final(s).held==old(s).held,
        out.0==pool,id!=a.key,final(s).live@@.contains_key(a.key),
        grant_step()(a,selected_grant(a,*final(r),Change::Withdraw(id,out.1,out.2))),
        a.queue.contains_key(a.key) && !final(r).contains_key(a.key) ==> out.2==Some(a.queue[a.key].value()),
{
    let tracked mut h=peer;
    proof {
        target.agree(s.live.borrow());
        h.disjoint(target);
    }
    let out=cancel_permit(s,Tracked(r),pool,id,Tracked(h));
    proof {
        withdrawn_grant(a,*r,id,out.1,out.2);
        grant_projection(a,selected_grant(a,*r,Change::Withdraw(id,out.1,out.2)));
    }
    out
}

fn cancel_signal_history<P,W>(s:&mut Signals<P,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(a):Ghost<Grant<P,W>>,Tracked(target):Tracked<&Waiting<P>>,id:u128,
    Tracked(peer):Tracked<Waiting<P>>)->(out:(Option<W>,Option<W>))
    requires old(s).inv(),witnesses(old(s).queue@,*old(r)),valid_grant(a),
        a.queue==*old(r),a.transfer==Transfer::Waiting,
        target.id()==old(s).live@.id(),target.key()==a.key,target.value()==a.source,
        peer.id()==target.id(),peer.key()==id,
    ensures final(s).inv(),linked(old(s),final(s)),witnesses(final(s).queue@,*final(r)),
        final(s).live@@==old(s).live@@.remove(id),final(s).consumed==old(s).consumed,
        id!=a.key,final(s).live@@.contains_key(a.key),
        grant_step()(a,selected_grant(a,*final(r),Change::Withdraw(id,out.0,out.1))),
        a.queue.contains_key(a.key) && !final(r).contains_key(a.key) ==> out.1==Some(a.queue[a.key].value()),
{
    let tracked mut h=peer;
    proof {
        target.agree(s.live.borrow());
        h.disjoint(target);
    }
    let out=cancel_signal_observer(s,Tracked(r),id,Tracked(h));
    proof {
        withdrawn_grant(a,*r,id,out.0,out.1);
        grant_projection(a,selected_grant(a,*r,Change::Withdraw(id,out.0,out.1)));
    }
    out
}
}

verus! {
// A notification for ticket zero has detached. While its callback is
// still outstanding, ticket one replaces its observer. Cancellation of
// zero must forward the charge to the replacement, preserving both wakes.
fn forwarding_race<W>(head:W,stale:W,fresh:W,recheck:W)->(out:(W,W,W,W))
    ensures out==(head,stale,fresh,recheck),
{
    let mut s=Signals::<u64,PPtr<W>>::new(false);
    let tracked mut r=Map::<u128,PointsTo<W>>::tracked_empty();
    assert(s.queue@.dom() =~= Set::empty());
    let mut first=None;
    let mut owner=Some(41u64);
    let (_,Tracked(h0),_)=poll_signal(&mut s,Tracked(&mut r),&mut owner,&mut first,Tracked(None),head);
    assert(r.dom() =~= set![0u128]);
    let tracked first_right=h0.tracked_unwrap();
    let ghost original=waiting_grant(r,0,41u64);
    assert(s.free==0 && s.next==1);
    let mut next=None;
    let mut source=Some(42u64);
    let (_,Tracked(h1),_)=poll_signal(&mut s,Tracked(&mut r),&mut source,&mut next,Tracked(None),stale);
    assert(next==Some(1) && r.contains_key(1));
    assert(r.remove(1).dom() =~= set![0u128]);
    assert(r.dom() =~= set![0u128,1u128]);
    assert(r.remove(1)[0].value()==head);
    proof { preserve_grant(original,r,Some(1)); }
    let ghost initial=waiting_grant(r,1,42u64);
    let ghost first_queue=touched(original,r);
    assert(ahead(r,0) =~= Set::empty());
    let detached=publish_registered(&mut s,Tracked(&mut r));
    proof {
        issued_grant(initial,r,detached);
        issued_grant(first_queue,r,detached);
    }
    assert(!r.contains_key(0) && detached==Some(head));
    assert(r.dom() =~= set![1u128]);
    let ghost unseen=selected_grant(initial,r,Change::Offer(detached));
    let (_,Tracked(h2),retired)=repoll_signal_history(&mut s,Tracked(&mut r),Ghost(unseen),
        &mut source,&mut next,Tracked(h1.tracked_unwrap()),fresh);
    let ghost refreshed=polled_grant(unseen,r,None,fresh,retired);
    let tracked target=h2.tracked_unwrap();
    assert(r.remove(1)==unseen.queue.remove(1));
    assert(r.remove(1).dom() =~= Set::empty());
    assert(r.dom() =~= set![1u128]);
    assert(ahead(r,1) =~= Set::empty());
    let (unused,forward)=cancel_signal_history(&mut s,Tracked(&mut r),Ghost(refreshed),
        Tracked(&target),0,Tracked(first_right));
    let ghost selected=selected_grant(refreshed,r,Change::Withdraw(0,unused,forward));
    proof { grant_projection(refreshed,selected); }
    assert(!r.contains_key(1) && forward==Some(fresh));
    let (grant,_,probe)=repoll_signal_history(&mut s,Tracked(&mut r),Ghost(selected),
        &mut source,&mut next,Tracked(target),recheck);
    let ghost staged=polled_grant(selected,r,grant,recheck,probe);
    let (_,wake)=finish_signal_history(&mut s,Tracked(&mut r),Ghost(staged),grant.unwrap(),true);
    assert(wake.is_none());
    (detached.unwrap(),retired.unwrap(),forward.unwrap(),probe.unwrap())
}
}
