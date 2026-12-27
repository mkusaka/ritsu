// Carry a physical event queue across successive listener lifetimes.
include!("inline_event.rs");

verus! {
pub struct Registry {
    head:Head<Option<usize>>,
    tail:Tail<Option<usize>>,
    next:u128,
}

impl Registry {
    pub closed spec fn fits(&self,step:usize)->bool {
        btree_map_wf(&self.tail) && fifo(self.head,self.tail@)
            && fresh(members(self.head,self.tail@),self.next)
            && self.next <= if step==0 {0int} else {(step-1)*18446744073709551618int}
    }

    pub proof fn advance(&self,step:usize)
        requires self.fits(step),step<usize::MAX,
        ensures self.fits((step+1) as usize),
    {}
}

pub fn initial()->(out:Registry)
    ensures out.fits(0),
{
    Registry{head:None,tail:BTreeMap::new(),next:0}
}

pub fn settle(queue:Registry,after_poll:bool,peer:bool,subscribed:usize,rechecked:usize,
    edits:&Vec<Edit>,retiring:bool)->(out:Registry)
    requires subscribed<rechecked<usize::MAX,queue.fits(rechecked),
    ensures out.fits((rechecked+1) as usize),
{
    let Registry{mut head,mut tail,mut next}=queue;
    assert(next+edits.len()+3<=u128::MAX);
    if peer {
        let _=subscribe_event(&mut head,&mut tail,&mut next,None);
    }
    let (selected,withdrawn,latest,rest)=history(head,tail,next,edits,after_poll,subscribed,rechecked,retiring);
    assert(selected.is_some()!=withdrawn.is_some());
    if !retiring {assert(selected==Some(latest));}
    assert(rest.next>queue.next);
    rest
}
}

// Arbitrary serialization of concurrent operations under the event mutex.
// A callback is labeled by the unique step at which it was registered.
verus! {
#[derive(Copy,Clone)]
pub enum Edit {
    Enroll,
    Poll(u128),
    Defer(usize),
    Cancel(u128),
    Notify,
    NotifyAll,
}

fn history(mut head:Head<Option<usize>>,mut tail:Tail<Option<usize>>,mut next:u128,
    edits:&Vec<Edit>,after_poll:bool,subscribed:usize,rechecked:usize,retiring:bool)
    ->(out:(Option<Option<usize>>,Option<Option<usize>>,Option<usize>,Registry))
    requires btree_map_wf(&tail), fifo(head,tail@), fresh(members(head,tail@),next),
        next+edits.len()+2<=u128::MAX,subscribed<rechecked,
    // An outer Some owns the registration. Its observer may still be empty.
    ensures btree_map_wf(&out.3.tail),fifo(out.3.head,out.3.tail@),
        fresh(members(out.3.head,out.3.tail@),out.3.next),
        next<out.3.next<=next+edits.len()+2,
        if out.0.is_some() {
        out.0==Some(out.2) && out.1.is_none()
    } else {
        retiring && out.1==Some(out.2)
    },
{
    let key=subscribe_event(&mut head,&mut tail,&mut next,None);
    let mut latest=None;
    if after_poll {
        let mut ticket=key;
        let prior=refresh_event(&mut head,&mut tail,&mut ticket,Some(subscribed));
        assert(prior==Ok::<Option<usize>,Option<usize>>(None));
        latest=Some(subscribed);
    }
    finish_history(head,tail,next,key,latest,edits,rechecked,retiring)
}

// Resume an existing ticket. No new key or empty callback is substituted
// when a hand-polled operation crosses the retry boundary.
fn finish_history(mut head:Head<Option<usize>>,mut tail:Tail<Option<usize>>,mut next:u128,
    key:u128,mut latest:Option<usize>,edits:&Vec<Edit>,rechecked:usize,retiring:bool)
    ->(out:(Option<Option<usize>>,Option<Option<usize>>,Option<usize>,Registry))
    requires btree_map_wf(&tail), fifo(head,tail@), fresh(members(head,tail@),next),
        key<next,next+edits.len()+1<=u128::MAX,
        members(head,tail@).contains_key(key),members(head,tail@)[key]==latest,
    ensures btree_map_wf(&out.3.tail),fifo(out.3.head,out.3.tail@),
        fresh(members(out.3.head,out.3.tail@),out.3.next),
        next<out.3.next<=next+edits.len()+1,
        if out.0.is_some() {out.0==Some(out.2) && out.1.is_none()}
        else {retiring && out.1==Some(out.2)},
{
    let ghost base=next;
    let mut captured=None;
    let mut i=0;
    while i<edits.len()
        invariant i<=edits.len(),base<=next<=base+i, next+edits.len()-i<u128::MAX, key<next,
            fifo(head,tail@),btree_map_wf(&tail),fresh(members(head,tail@),next),
            if captured.is_none() {
                members(head,tail@).contains_key(key) && members(head,tail@)[key]==latest
            } else {
                !members(head,tail@).contains_key(key) && captured==Some(latest)
            },
        decreases edits.len()-i,
    {
        match edits[i] {
            Edit::Enroll=>{
                let _=subscribe_event(&mut head,&mut tail,&mut next,None);
            }
            Edit::Defer(stamp)=>{
                let ghost before=members(head,tail@);
                let mut ticket=key;
                let returned=refresh_event(&mut head,&mut tail,&mut ticket,Some(stamp));
                if captured.is_none() {
                    assert(ticket==key);
                    assert(returned==Ok::<Option<usize>,Option<usize>>(latest));
                    latest=Some(stamp);
                } else {
                    assert(ticket==u128::MAX);
                    let offered=if cfg!(discard_stale_offer_control) {None} else {match returned {
                        Err(value)=>Some(value),Ok(_)=>None,
                    }};
                    assert(offered==Some(Some(stamp)));
                    assert(members(head,tail@)==before);
                }
            }
            Edit::Poll(id)=>{
                if id<next {
                    let mut ticket=id;
                    let result=refresh_event(&mut head,&mut tail,&mut ticket,Some(i));
                    if id==key {
                        if captured.is_none() {
                            assert(result==Ok::<Option<usize>,Option<usize>>(latest));
                            latest=Some(i);
                        } else {
                            assert(result==Err::<Option<usize>,Option<usize>>(Some(i)));
                        }
                    }
                }
            }
            Edit::Cancel(id)=>{
                // Only the owning operation may cancel this ticket.
                if id!=key {
                    let _=cancel_event(&mut head,&mut tail,id);
                }
            }
            Edit::Notify=>{
                if let Some((id,value))=select_event(&mut head,&mut tail) {
                    if id==key {captured=Some(value);}
                }
            }
            Edit::NotifyAll=>{
                let (batch,rest)=detach_event(&mut head,&mut tail);
                if captured.is_none() {
                    captured=visit_history(batch,rest,key);
                    if cfg!(lost_batch_control) {captured=None;}
                }
            }
        }
        i+=1;
    }
    // A terminal operation drops its listener even after a racing
    // notification. A completed wait needs notification, not cancellation.
    let mut withdrawn=None;
    if retiring {
        let removed=cancel_event(&mut head,&mut tail,key);
        if !cfg!(lost_retirement_control) {withdrawn=removed;}
        if captured.is_none() {
            assert(withdrawn==Some(latest));
        } else {
            assert(withdrawn.is_none());
        }
        assert(!members(head,tail@).contains_key(key));
    } else if captured.is_none() {
        let skip=empty_event(&head,&tail);
        assert(!skip);
        let (batch,rest)=detach_event(&mut head,&mut tail);
        captured=visit_history(batch,rest,key);
        assert(captured==Some(latest));
    }
    assert(captured.is_some()!=withdrawn.is_some());
    let fresh_id=subscribe_event(&mut head,&mut tail,&mut next,None);
    let mut ticket=key;
    let result=refresh_event(&mut head,&mut tail,&mut ticket,Some(rechecked));
    assert(result==Err::<Option<usize>,Option<usize>>(Some(rechecked)));
    assert(members(head,tail@).contains_key(fresh_id));
    (captured,withdrawn,latest,Registry{head,tail,next})
}
}

// Model the detached head followed by BTreeMap::into_values() as
// successive minimum-key visits. Labels identify registrations, not
// distinct Waker objects. A callback may reenter the live queue, which
// is disjoint from the owned batch.
verus! {
fn visit_history<W>(first:Head<W>,rest:Tail<W>,key:u128)
    ->(found:Option<W>)
    requires btree_map_wf(&rest), fifo(first,rest@),
    ensures found==if members(first,rest@).contains_key(key) {
        Some(members(first,rest@)[key])
    } else {None},
{
    let mut head=first;
    let mut tail=rest;
    let ghost start=members(first,rest@);
    let mut hit=None;
    loop
        invariant start==members(first,rest@), btree_map_wf(&tail), fifo(head,tail@),
            if members(head,tail@).contains_key(key) {
                hit.is_none() && start.contains_key(key) && start[key]==members(head,tail@)[key]
            } else {
                hit==if start.contains_key(key) {Some(start[key])} else {None}
            },
        decreases members(head,tail@).dom().len(),
    {
        let ghost prior=members(head,tail@);
        match select_event(&mut head,&mut tail) {
            None=>{assert(!prior.contains_key(key));return hit;},
            Some((id,value))=>{
                assert(members(head,tail@).dom() =~= prior.dom().remove(id));
                if id==key {
                    assert(hit.is_none());
                    if !cfg!(skip_visit_control) {hit=Some(value);}
                }
            }
        }
    }
}
}

verus! {
// An exhausted checkpoint keeps the same ticket in the poll slot.
// A detach racing the refresh must leave unrelated registrations intact.
fn deferred_refresh(mut head:Head<Option<usize>>,mut tail:Tail<Option<usize>>,
    key:u128,stamp:usize)
    requires btree_map_wf(&tail),fifo(head,tail@),key<u128::MAX,
{
    let ghost prior=members(head,tail@);
    let mut ticket=key;
    let out=refresh_event(&mut head,&mut tail,&mut ticket,Some(stamp));
    if out.is_ok() {
        assert(prior.contains_key(key));
        assert(ticket==key);
        assert(out==Ok::<Option<usize>,Option<usize>>(prior[key]));
        let (batch,rest)=detach_event(&mut head,&mut tail);
        let found=visit_history(batch,rest,key);
        assert(found==Some(Some(stamp)));
    } else {
        assert(out==Err::<Option<usize>,Option<usize>>(Some(stamp)));
        assert(members(head,tail@)==prior);
    }
}
}

verus! {
// A second projection follows one hand-polled ticket through every pending
// return. Peers can subscribe before it and between successive refreshes.
pub struct Hand {
    selected:bool,
    queue:Registry,
    active:Option<(usize,u128,Option<usize>)>,
}

impl Hand {
    pub closed spec fn notified(&self)->bool {self.selected}
    pub closed spec fn issued(&self)->u128 {self.queue.next}
    pub fn was_notified(&self)->(out:bool)
        ensures out==self.notified(),
    {self.selected}

    pub closed spec fn agrees(&self,at:usize,origin:Option<usize>)->bool {
        let live=members(self.queue.head,self.queue.tail@);
        &&& btree_map_wf(&self.queue.tail)
        &&& fifo(self.queue.head,self.queue.tail@)
        &&& fresh(live,self.queue.next)
        &&& self.queue.next<=18446744073709551617int*at
        &&& match self.active {
            None=>origin.is_none() && !self.selected,
            Some((start,key,latest))=>origin==Some(start) && (if self.selected {
                key==u128::MAX && !live.contains_key(key)
            } else {
                key<self.queue.next && live.contains_key(key) && live[key]==latest
            }),
        }
    }

    pub proof fn idle(&self,at:usize,origin:Option<usize>)
        requires self.agrees(at,origin),at<usize::MAX,
        ensures self.agrees((at+1) as usize,origin),
    {}
}

pub fn empty_hand()->(h:Hand)
    ensures h.agrees(0,None),
{
    Hand{selected:false,queue:initial(),active:None}
}

pub fn enroll(h:Hand,at:usize,peer:bool)->(out:Hand)
    requires h.agrees(at,None),at<usize::MAX,
    ensures out.agrees((at+1) as usize,Some(at)),
{
    let Registry{mut head,mut tail,mut next}=h.queue;
    if peer {let _=subscribe_event(&mut head,&mut tail,&mut next,None);}
    let key=subscribe_event(&mut head,&mut tail,&mut next,None);
    Hand{selected:false,queue:Registry{head,tail,next},active:Some((at,key,None))}
}

pub fn resume(h:Hand,origin:usize,at:usize,peer:bool,pending:bool,retire:bool,edits:&Vec<Edit>)->(out:Hand)
    requires h.agrees(at,Some(origin)),at<usize::MAX,!(pending && retire),pending ==> !h.notified(),
    ensures out.agrees((at+1) as usize,if pending {Some(origin)} else {None}),
{
    let Registry{mut head,mut tail,mut next}=h.queue;
    if h.selected {
        assert(!pending);
        return Hand{selected:false,queue:Registry{head,tail,next},active:None};
    }
    let (_,key,latest)=h.active.unwrap();
    if peer {let _=subscribe_event(&mut head,&mut tail,&mut next,None);}
    if pending {
        let mut ticket=key;
        let value=if cfg!(stale_pending_control) {None} else {Some(at)};
        let replaced=refresh_event(&mut head,&mut tail,&mut ticket,value);
        assert(replaced==Ok::<Option<usize>,Option<usize>>(latest));
        assert(ticket==key);
        assert(members(head,tail@)[key]==Some(at));
        return Hand{selected:false,queue:Registry{head,tail,next},active:Some((origin,key,Some(at)))};
    }
    assert(next+edits.len()+1<=u128::MAX);
    let saved=if cfg!(erase_latest_control) {None} else {latest};
    assert(members(head,tail@)[key]==saved);
    let (captured,withdrawn,last,queue)=finish_history(head,tail,next,key,saved,edits,at,retire);
    assert(captured.is_some()!=withdrawn.is_some());
    if !retire {assert(captured==Some(last));}
    Hand{selected:false,queue,active:None}
}
}

verus! {
// A scheduler may exhaust the poll budget repeatedly before the next
// syscall. Each label is the new waker, in the order of those yields.
pub closed spec fn refreshed(h:Hand,out:Hand,labels:Seq<usize>)->bool {
    out.queue.next==h.queue.next && out.selected==h.selected &&
        out.active==if !h.selected && h.active.is_some() && labels.len()>0 {
            Some((h.active.unwrap().0,h.active.unwrap().1,Some(labels.last())))
        } else {h.active}
}

pub fn defer_hand(h:Hand,at:usize,origin:Option<usize>,labels:&Vec<usize>)->(out:Hand)
    requires h.agrees(at,origin),
    ensures out.agrees(at,origin),
        refreshed(h,out,labels@),
{
    if h.selected {return h;}
    let Some((start,key,prior))=h.active else {return h;};
    let Registry{mut head,mut tail,next}=h.queue;
    let mut latest=prior;
    let mut i=0usize;
    while i<labels.len()
        invariant i<=labels.len(),key<next,
            fifo(head,tail@),btree_map_wf(&tail),fresh(members(head,tail@),next),
            members(head,tail@).contains_key(key),members(head,tail@)[key]==latest,
            latest==if i==0 {prior} else {Some(labels@[i-1])},
        decreases labels.len()-i,
    {
        let mut ticket=key;
        let stamp=labels[i];
        let value=if cfg!(lost_budget_control) {None} else {Some(stamp)};
        let old_waker=refresh_event(&mut head,&mut tail,&mut ticket,value);
        assert(old_waker==Ok::<Option<usize>,Option<usize>>(latest));
        assert(ticket==key);
        assert(members(head,tail@)[key]==Some(stamp));
        latest=Some(stamp);
        i+=1;
    }
    Hand{selected:false,queue:Registry{head,tail,next},active:Some((start,key,latest))}
}
}

verus! {
// A broadcast ran before one further budget yield. Polling the old
// ticket invalidates it. Subsequent polls take the ready fast path.
pub fn delivered(h:Hand,at:usize,origin:Option<usize>,offer:Option<usize>)->(out:Hand)
    requires h.agrees(at,origin),
    ensures out.agrees(at,origin),out.issued()==h.issued(),
        out.notified()==(h.notified() || (origin.is_some() && offer.is_some())),
{
    let Some(stamp)=offer else {return h;};
    if h.selected {return h;}
    let Some((start,key,prior))=h.active else {return h;};
    let Registry{mut head,mut tail,next}=h.queue;
    let (batch,rest)=detach_event(&mut head,&mut tail);
    let captured=visit_history(batch,rest,key);
    assert(captured==Some(prior));
    let mut ticket=key;
    let offered=refresh_event(&mut head,&mut tail,&mut ticket,Some(stamp));
    assert(offered==Err::<Option<usize>,Option<usize>>(Some(stamp)));
    let saved=if cfg!(restore_selected_control) {key} else {ticket};
    assert(saved==u128::MAX);
    Hand{selected:true,queue:Registry{head,tail,next},active:Some((start,saved,prior))}
}
}

verus! {
fn arm_empty<W>(head:&mut Head<Option<W>>,tail:&mut Tail<Option<W>>,id:u128,label:W)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),id<u128::MAX,
        members(*old(head),old(tail)@).contains_key(id),
        members(*old(head),old(tail)@)[id].is_none(),
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        members(*final(head),final(tail)@)==members(*old(head),old(tail)@).insert(id,Some(label)),
{
    let mut key=id;
    let replaced=refresh_event(head,tail,&mut key,Some(label));
    assert(replaced==Ok::<Option<W>,Option<W>>(None));
    assert(key==id);
}

// The first callback reenters while the second is still in the detached batch.
pub fn nested_notification<W>(first:W,prior:W,updated:W,newcomer:W,offer:W)
    ->(out:(W,W,W,W,W))
    ensures out==(prior,first,offer,newcomer,updated),
{
    let mut head=None;
    let mut tail=BTreeMap::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let a=subscribe_event(&mut head,&mut tail,&mut next,None::<W>);
    let b=subscribe_event(&mut head,&mut tail,&mut next,None::<W>);
    arm_empty(&mut head,&mut tail,b,prior);
    let mut ticket=b;
    let old_label=refresh_event(&mut head,&mut tail,&mut ticket,Some(updated));
    assert(old_label==Ok::<Option<W>,Option<W>>(Some(prior)));
    arm_empty(&mut head,&mut tail,a,first);
    let (mut batch,mut rest)=detach_event(&mut head,&mut tail);
    assert(members(batch,rest@).contains_key(a));
    let ghost before=members(batch,rest@);
    assert(a==0 && before[a]==Some(first));
    let oldest=select_event(&mut batch,&mut rest);
    match oldest {
        Some((k,_))=>{assert(before.contains_key(a));assert(k<=a);assert(k==a);}
        None=>{assert(false);}
    }
    assert(oldest==Some((a,Some(first))));

    assert(fresh(members(head,tail@),next));
    let c=subscribe_event(&mut head,&mut tail,&mut next,None::<W>);
    arm_empty(&mut head,&mut tail,c,newcomer);
    let rejected=refresh_event(&mut head,&mut tail,&mut ticket,Some(offer));
    assert(rejected==Err::<Option<W>,Option<W>>(Some(offer)));
    assert(ticket==u128::MAX);
    let (nested,others)=detach_event(&mut head,&mut tail);
    let inner=visit_history(nested,others,c);
    let key=if cfg!(cross_batch_control) {c} else {b};
    let outer=visit_history(batch,rest,key);
    assert(outer==Some(Some(updated)));
    (match old_label {Ok(x)=>x.unwrap(),Err(x)=>{assert(false);x.unwrap()}},
     oldest.unwrap().1.unwrap(),match rejected {Err(x)=>x.unwrap(),Ok(x)=>{assert(false);x.unwrap()}},
     inner.unwrap().unwrap(),outer.unwrap().unwrap())
}

fn nested_rights<T>(a:T,b:T,c:T,d:T,e:T)->(out:(T,T,T,T,T))
    ensures out==(b,a,e,d,c),
{
    let (first,Tracked(pa))=PPtr::new(a);
    let (prior,Tracked(pb))=PPtr::new(b);
    let (updated,Tracked(pc))=PPtr::new(c);
    let (newcomer,Tracked(pd))=PPtr::new(d);
    let (offer,Tracked(pe))=PPtr::new(e);
    let (old,lead,unused,inner,outer)=nested_notification(first,prior,updated,newcomer,offer);
    (old.into_inner(Tracked(pb)),lead.into_inner(Tracked(pa)),unused.into_inner(Tracked(pe)),
        inner.into_inner(Tracked(pd)),outer.into_inner(Tracked(pc)))
}
}

verus! {
// Hold the detached tail across live queue reuse and an arbitrary
// serialized history, then resume the suspended notification.
fn delayed_peer(first:usize,peer:usize,newcomer:usize,edits:&Vec<Edit>,retire:bool)
    ->(out:(usize,usize,Registry))
    ensures out.0==newcomer,out.1==peer,
        btree_map_wf(&out.2.tail),fifo(out.2.head,out.2.tail@),
        fresh(members(out.2.head,out.2.tail@),out.2.next),out.2.next>3,
{
    let mut head=None;
    let mut tail=BTreeMap::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let a=subscribe_event(&mut head,&mut tail,&mut next,None::<usize>);
    arm_empty(&mut head,&mut tail,a,first);
    assert(fresh(members(head,tail@),next));
    let b=subscribe_event(&mut head,&mut tail,&mut next,None::<usize>);
    arm_empty(&mut head,&mut tail,b,peer);
    let (mut batch,mut rest)=detach_event(&mut head,&mut tail);
    assert(members(batch,rest@).contains_key(a));
    let (lead,wake)=select_event(&mut batch,&mut rest).unwrap();
    assert(lead==a && wake==Some(first));
    assert(fresh(members(head,tail@),next));
    let c=subscribe_event(&mut head,&mut tail,&mut next,None::<usize>);
    arm_empty(&mut head,&mut tail,c,newcomer);
    let target=if cfg!(cancel_newcomer_control) {c} else {b};
    let stale=cancel_event(&mut head,&mut tail,target);
    assert(stale.is_none());
    let (h,t)=detach_event(&mut head,&mut tail);
    let new_wake=visit_history(h,t,c).unwrap().unwrap();
    assert(fresh(members(head,tail@),next));
    let (_,_,_,live)=history(head,tail,next,edits,true,0,1,retire);
    let old_wake=visit_history(batch,rest,b).unwrap().unwrap();
    (new_wake,old_wake,live)
}
}

mod failure_path {
    include!("readiness.rs");
    verus! {
    pub(super) fn check_retry(slot:&mut Option<u128>,failed:bool)->(out:Result<Option<u128>,u8>)
        ensures if failed {out==Err(5u8) && *final(slot)==*old(slot)}
            else {out==Ok(*old(slot)) && final(slot).is_none()},
    {
        retry_interest(slot,if failed {Some(5u8)} else {None})
    }
    }
}

verus! {
// Project the publication and detach cuts of the terminal writer.
// Earlier failures leave the callback with the caller. A later failure
// must select the installed observer or invalidate its ticket before park.
fn terminal_observer<T>(observer:T,cut:u8,detached:bool)->(out:(T,bool))
    requires cut<=4,
    ensures out.0==observer,out.1==(cut==4),
{
    let mut slot=None;
    let initial=failure_path::check_retry(&mut slot,cut==0);
    if initial.is_err() {return (observer,false);}
    let mut head=None;
    let mut tail=BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let key=subscribe_event(&mut head,&mut tail,&mut next,None);
    slot=Some(key);
    if cut==2 && detached {
        let (h,t)=detach_event(&mut head,&mut tail);
        let label=visit_history(h,t,key);
        assert(label==Some(None));
    }
    let retry=failure_path::check_retry(&mut slot,cut<=2);
    let mut ticket=match retry {
        Err(_)=>{
            let removed=cancel_event(&mut head,&mut tail,slot.unwrap());
            assert(removed==if cut==2 && detached {None} else {Some(None)});
            return (observer,false);
        }
        Ok(k)=>k.unwrap(),
    };
    if cut==3 && !cfg!(skip_failure_detach_control) {
        let (h,t)=detach_event(&mut head,&mut tail);
        let label=visit_history(h,t,key);
        assert(label==Some(None));
    }
    let (value,Tracked(right))=PPtr::new(observer);
    let result=refresh_event(&mut head,&mut tail,&mut ticket,Some(value));
    let parked=result.is_ok();
    assert(parked==(cut==4));
    let returned=match result {
        Err(unused)=>{
            assert(ticket==u128::MAX);
            unused.unwrap()
        }
        Ok(prior)=>{
            assert(prior.is_none());
            let (h,t)=detach_event(&mut head,&mut tail);
            visit_history(h,t,key).unwrap().unwrap()
        }
    };
    (returned.into_inner(Tracked(right)),parked)
}
}

verus! {
// Exactly one side owns the second label after the final detach.
fn terminal_peer<T>(first:T,second:T,early:bool)->(out:(T,T,bool))
    ensures out.0==first,out.1==second,out.2==!early,
{
    let mut head=None;
    let mut tail=BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let a=subscribe_event(&mut head,&mut tail,&mut next,None);
    let (peer,Tracked(left))=PPtr::new(first);
    arm_empty(&mut head,&mut tail,a,peer);
    let mut slot=None;
    let begin=failure_path::check_retry(&mut slot,false);
    assert(begin==Ok::<Option<u128>,u8>(None));
    assert(fresh(members(head,tail@),next));
    let b=subscribe_event(&mut head,&mut tail,&mut next,None);
    slot=Some(b);
    let mut ticket=failure_path::check_retry(&mut slot,false).unwrap().unwrap();
    let (offer,Tracked(right))=PPtr::new(second);
    let (mut h,mut t,result)=if early {
        let (h,t)=detach_event(&mut head,&mut tail);
        let r=refresh_event(&mut head,&mut tail,&mut ticket,Some(offer));
        (h,t,r)
    } else {
        let r=refresh_event(&mut head,&mut tail,&mut ticket,Some(offer));
        let (h,t)=detach_event(&mut head,&mut tail);
        (h,t,r)
    };
    let parked=result.is_ok();
    assert(parked==!early);
    let ghost before_selection=members(h,t@);
    assert(before_selection.contains_key(a));
    let (id,cb)=select_event(&mut h,&mut t).unwrap();
    assert(before_selection.contains_key(a));
    assert(id<=a);
    assert(id==a);
    let prior_peer=cb.unwrap().into_inner(Tracked(left));
    let stale=if cfg!(steal_detached_control) {
        cancel_event(&mut h,&mut t,b)
    } else {
        cancel_event(&mut head,&mut tail,b)
    };
    assert(stale==None::<Option<PPtr<T>>>);
    let seen=visit_history(h,t,b).unwrap();
    let returned=match result {
        Err(unused)=>{assert(seen.is_none());unused.unwrap()}
        Ok(prior)=>{assert(prior.is_none());seen.unwrap()}
    };
    let failed=failure_path::check_retry(&mut slot,true);
    assert(failed.is_err());
    (prior_peer,returned.into_inner(Tracked(right)),parked)
}
}
