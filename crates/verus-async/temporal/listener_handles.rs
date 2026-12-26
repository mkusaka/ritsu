// Each detached key remains live until its Listener polls or drops.
// Reusing the inline slot does not reuse the old listener identity.
include!("observer_map.rs");
include!("batch_service.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::simple_pptr::PointsTo;

verus! {
type ListenerKey=GhostPointsTo<u128,()>;
struct Listeners<W> {
    head:Head<Option<PPtr<W>>>,
    tail:Tail<Option<PPtr<W>>>,
    next:u128,
    live:Tracked<GhostMapAuth<u128,()>>,
    observers:Tracked<WakeRights<W>>,
}

impl<W> Listeners<W> {
    spec fn slots(&self)->Slots<W>{members(self.head,self.tail@)}
    spec fn valid(&self)->bool {
        &&& btree_map_wf(&self.tail) && fifo(self.head,self.tail@)
        &&& self.slots().dom().subset_of(self.live@@.dom())
        &&& fresh(self.live@@,self.next)
        &&& selected_prefix(self.slots(),self.live@@.dom())
        &&& witnesses(self.slots(),self.observers@)
    }
    spec fn status(&self,k:u128)->Interest {visible(self.slots(),k)}

    fn new()->(out:Self)
        ensures out.valid(),out.live@@.is_empty(),out.observers@.is_empty(),out.next==0,
    {
        let tracked (live,_)=GhostMapAuth::new(Map::empty());
        let out=Self{head:None,tail:BTreeMap::new(),next:0,live:Tracked(live),
            observers:Tracked(Map::tracked_empty())};
        assert(out.slots().dom().filter(|k:u128|out.slots()[k].is_some()) =~= Set::empty());
        out
    }

    fn listen(&mut self)->(out:(u128,Tracked<ListenerKey>))
        requires old(self).valid(),old(self).next<u128::MAX,
        ensures final(self).valid(),final(self).live@.id()==old(self).live@.id(),
            final(self).next==old(self).next+1,
            out.0==old(self).next,out.1@.id()==final(self).live@.id(),out.1@.key()==out.0,
            final(self).live@@==old(self).live@@.insert(out.0,()),
            final(self).slots()==old(self).slots().insert(out.0,None),
            final(self).observers@==old(self).observers@,
            rank(final(self).status(out.0))==old(self).slots().dom().len()+2,
            forall|k:u128| #[trigger] old(self).live@@.contains_key(k) ==>
                next()(old(self).status(k),final(self).status(k)),
    {
        assert(fresh(self.slots(),self.next));
        let k=subscribe_event(&mut self.head,&mut self.tail,&mut self.next,None);
        assert(!self.live@@.contains_key(k));
        let tracked h=self.live.borrow_mut().insert(k,());
        proof {
            assert(self.slots().dom().filter(|i:u128|self.slots()[i].is_some()) =~= self.observers@.dom());
            assert(self.slots().dom().filter(|i:u128|i<k) =~= old(self).slots().dom());
            assert forall|i:u128| #[trigger] old(self).live@@.contains_key(i) implies
                next()(old(self).status(i),self.status(i)) by {
                assert(i<k);
                assert(self.slots().dom().filter(|j:u128|j<i) =~= old(self).slots().dom().filter(|j:u128|j<i));
            }
        }
        (k,Tracked(h))
    }

    fn poll(&mut self,k:&mut u128,Tracked(h):Tracked<ListenerKey>,w:W)
        ->(out:(Tracked<Option<ListenerKey>>,Option<W>))
        requires old(self).valid(),old(self).live@.id()==h.id(),*old(k)==h.key(),
        ensures final(self).valid(),final(self).live@.id()==old(self).live@.id(),
            final(self).next==old(self).next,final(self).slots().dom()==old(self).slots().dom(),
            repolled()(old(self).status(*old(k)),final(self).status(*final(k))),
            out.0@.is_some()==old(self).slots().contains_key(*old(k)),
            if let Some(t)=out.0@ {
                &&& t==h && *final(k)==*old(k) && final(self).live@==old(self).live@
                &&& out.1==value_of(right_at(old(self).observers@,*old(k)))
                &&& final(self).observers@.contains_key(*final(k))
                &&& final(self).observers@[*final(k)].value()==w
                &&& final(self).observers@.remove(*final(k))==old(self).observers@.remove(*old(k))
            } else {
                &&& *final(k)==u128::MAX && out.1==Some(w)
                &&& final(self).live@@==old(self).live@@.remove(*old(k))
                &&& final(self).observers@==old(self).observers@
            },
    {
        proof {h.agree(self.live.borrow());}
        let (p,Tracked(token))=PPtr::new(w);
        let outcome=refresh_event(&mut self.head,&mut self.tail,k,Some(p));
        match outcome {
            Ok(previous)=>{
                let tracked old_right=take_right(old(self).slots(),self.observers.borrow_mut(),*k);
                proof {
                    install_right(old(self).slots().remove(*k),self.observers.borrow_mut(),*k,Some(p),Some(token));
                    assert(old(self).slots().remove(*k).insert(*k,Some(p)) =~= self.slots());
                }
                (Tracked(Some(h)),resolve_observer(Some(previous),Tracked(old_right)))
            },
            Err(unused)=>{
                proof {self.live.borrow_mut().delete_points_to(h);}
                (Tracked(None),resolve_observer(Some(unused),Tracked(Some(token))))
            },
        }
    }
}
}

verus! {
struct Batch<W> {
    head:Head<Option<PPtr<W>>>,
    tail:Tail<Option<PPtr<W>>>,
    observers:Tracked<WakeRights<W>>,
}

spec fn visits<W>(s:Slots<W>,t:Slots<W>,r:WakeRights<W>,after:WakeRights<W>,out:Option<(u128,Option<W>)>)->bool {
    match out {
        None=>s.is_empty() && t==s && r==after,
        Some((k,w))=>{
            &&& s.contains_key(k) && t==s.remove(k)
            &&& after==r.remove(k) && w==value_of(right_at(r,k))
            &&& forall|j:u128| #[trigger] s.contains_key(j) ==> k<=j
        },
    }
}

fn front<W>(head:&mut Head<Option<PPtr<W>>>,tail:&mut Tail<Option<PPtr<W>>>,
    Tracked(r):Tracked<&mut WakeRights<W>>)->(out:Option<(u128,Option<W>)>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),witnesses(members(*old(head),old(tail)@),*old(r)),
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        witnesses(members(*final(head),final(tail)@),*final(r)),
        visits(members(*old(head),old(tail)@),members(*final(head),final(tail)@),*old(r),*final(r),out),
{
    match select_event(head,tail) {
        Some((k,removed))=>{
            let tracked owner=take_right(members(*old(head),old(tail)@),r,k);
            Some((k,resolve_observer(Some(removed),Tracked(owner))))
        },
        None=>None,
    }
}

impl<W> Listeners<W> {
    fn cancel(&mut self,k:u128,Tracked(h):Tracked<ListenerKey>)->(out:Option<W>)
        requires old(self).valid(),old(self).live@.id()==h.id(),k==h.key(),
        ensures final(self).valid(),final(self).live@.id()==old(self).live@.id(),
            final(self).live@@==old(self).live@@.remove(k),
            final(self).slots()==old(self).slots().remove(k),
            final(self).observers@==old(self).observers@.remove(k),
            out==value_of(right_at(old(self).observers@,k)),
            forall|other:u128| #[trigger] final(self).live@@.contains_key(other) ==>
                next()(old(self).status(other),final(self).status(other)),
    {
        let retired=cancel_event(&mut self.head,&mut self.tail,k);
        let tracked owner=take_right(old(self).slots(),self.observers.borrow_mut(),k);
        proof {
            self.live.borrow_mut().delete_points_to(h);
            assert forall|other:u128| #[trigger] self.live@@.contains_key(other) implies
                next()(old(self).status(other),self.status(other)) by {
                assert(other!=k);
                assert(self.slots().dom().filter(|j:u128|j<other) =~=
                    old(self).slots().dom().filter(|j:u128|j<other).remove(k));
            }
        }
        resolve_observer(retired,Tracked(owner))
    }

    fn wake(&mut self)->(out:Option<(u128,Option<W>)>)
        requires old(self).valid(),
        ensures final(self).valid(),final(self).live@==old(self).live@,
            visits(old(self).slots(),final(self).slots(),old(self).observers@,final(self).observers@,out),
            forall|k:u128| #[trigger] old(self).live@@.contains_key(k) ==>
                notify()(old(self).status(k),final(self).status(k)),
    {
        let out=front(&mut self.head,&mut self.tail,Tracked(self.observers.borrow_mut()));
        if let Some((id,_))=out {
            proof {
                assert(old(self).slots().dom().contains(id));
                assert(self.slots().dom() =~= old(self).slots().dom().remove(id));
                assert forall|j:u128| #[trigger] old(self).slots().dom().contains(j) implies id<=j by {
                    assert(old(self).slots().contains_key(j));
                }
                assert(exists|i:u128| #[trigger] old(self).slots().dom().contains(i)
                    && self.slots().dom()==old(self).slots().dom().remove(i)
                    && forall|j:u128| #[trigger] old(self).slots().dom().contains(j) ==> i<=j);
            }
        } else {
            assert(self.slots().dom() =~= Set::empty());
        }
        assert forall|k:u128| #[trigger] old(self).live@@.contains_key(k) implies
            notify()(old(self).status(k),self.status(k)) by {
            let a=old(self).status(k); let b=self.status(k);
            if let Some((id,_))=out {
                assert(a.keys.contains(id));
                assert(b.keys==a.keys.remove(id));
                assert(forall|j:u128| #[trigger] a.keys.contains(j) ==> id<=j);
            }
        }
        out
    }

    fn detach_all(&mut self)->(out:Batch<W>)
        requires old(self).valid(),
        ensures final(self).valid(),final(self).live@==old(self).live@,
            final(self).next==old(self).next,
            final(self).slots().is_empty(),final(self).observers@.is_empty(),
            out.valid(),out.slots()==old(self).slots(),out.observers@==old(self).observers@,
            out.slots().dom().len()<=usize::MAX+1,
            forall|k:u128| #[trigger] old(self).live@@.contains_key(k) ==>
                notify()(old(self).status(k),final(self).status(k)),
    {
        let count=self.tail.len();
        if let Some((k,_))=self.head {
            assert(self.slots().dom() =~= self.tail@.dom().insert(k));
        }
        assert(self.slots().dom().len()<=usize::MAX+1);
        let (head,tail)=detach_event(&mut self.head,&mut self.tail);
        let mut observers=Tracked(Map::tracked_empty());
        std::mem::swap(&mut observers,&mut self.observers);
        assert(self.slots().dom() =~= Set::empty());
        assert(self.slots().dom().filter(|i:u128|self.slots()[i].is_some()) =~= Set::empty());
        Batch{head,tail,observers}
    }
}

impl<W> Batch<W> {
    spec fn slots(&self)->Slots<W>{members(self.head,self.tail@)}
    spec fn valid(&self)->bool {
        btree_map_wf(&self.tail) && fifo(self.head,self.tail@) && witnesses(self.slots(),self.observers@)
    }

    spec fn view(&self,calling:bool,failed:bool,guarded:bool)->Dispatch {
        Dispatch{reads:self.slots().dom().len(),writes:0,calling,failed,guarded}
    }

    fn step(&mut self,Ghost(failed):Ghost<bool>,Ghost(guarded):Ghost<bool>)->(out:Option<(u128,Option<W>)>)
        requires old(self).valid(),
        ensures final(self).valid(),
            visits(old(self).slots(),final(self).slots(),old(self).observers@,final(self).observers@,out),
            if let Some((k,w))=out {
                final(self).view(w.is_some(),failed,guarded)==
                    advance_dispatch(old(self).view(false,failed,guarded),false,w.is_some())
            } else {
                work(final(self).view(false,failed,guarded))==0 && final(self).observers@.is_empty()
            },
    {
        let out=front(&mut self.head,&mut self.tail,Tracked(self.observers.borrow_mut()));
        if out.is_none() {
            assert(self.observers@.dom() =~= Set::empty());
        }
        out
    }

    // Consuming ordered iteration. An unpolled listener occupies a key
    // but has no callback. Every present observer is collected once.
    fn collect(self)->(out:(Vec<W>,Ghost<Seq<u128>>))
        requires self.valid(),
        ensures out.0@.len()==self.observers@.dom().len(),out.1@.len()==out.0@.len(),
            out.1@.to_set()==self.observers@.dom(),
            forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==>
                self.observers@.contains_key(out.1@[i]) && out.0@[i]==self.observers@[out.1@[i]].value(),
            forall|i:int,j:int| #![trigger out.1@[i],out.1@[j]]
                0<=i<j<out.1@.len() ==> out.1@[i]<out.1@[j],
    {
        let ghost mut keys=Seq::<u128>::empty();
        let ghost original=self.observers@;
        let ghost count=original.dom().len();
        let mut batch=self;
        let mut out=Vec::new();
        assert(keys.to_set() =~= original.dom().difference(batch.observers@.dom()));
        loop
            invariant
                keys.to_set()==original.dom().difference(batch.observers@.dom()),
                batch.valid(),original==self.observers@,count==original.dom().len(),
                out@.len()+batch.observers@.dom().len()==count,keys.len()==out@.len(),
                forall|k:u128| #[trigger] batch.observers@.contains_key(k) ==>
                    original.contains_key(k) && original[k]==batch.observers@[k],
                forall|i:int| #![trigger keys[i]] 0<=i<keys.len() ==>
                    original.contains_key(keys[i]) && out@[i]==original[keys[i]].value(),
                forall|i:int,j:int| #![trigger keys[i],keys[j]] 0<=i<j<keys.len() ==> keys[i]<keys[j],
                forall|i:int,k:u128| #![trigger keys[i],batch.slots().contains_key(k)]
                    0<=i<keys.len() && batch.slots().contains_key(k) ==> keys[i]<k,
            decreases batch.slots().dom().len(),
        {
            let ghost old_slots=batch.slots();
            let ghost before=batch.observers@;
            match batch.step(Ghost(false),Ghost(false)) {
                Some((id,w))=>{
                    if let Some(waker)=w {
                        assert(before.contains_key(id));
                        assert(original[id]==before[id]);
                        out.push(waker);
                        proof {
                            let prior=keys;
                            keys=keys.push(id);
                            prior.lemma_push_to_set_commute(id);
                            assert(keys.to_set() =~= original.dom().difference(batch.observers@.dom()));
                            assert forall|i:int,k:u128| #![trigger keys[i],batch.slots().contains_key(k)]
                                0<=i<keys.len() && batch.slots().contains_key(k) implies keys[i]<k by {
                                assert(old_slots.contains_key(k) && id<k);
                                if i<prior.len() {assert(prior[i]<k);}
                            }
                        }
                    }
                    assert(keys.to_set() =~= original.dom().difference(batch.observers@.dom()));
                    assert(batch.slots().dom().len()+1==old_slots.dom().len());
                },
                None=>{
                    assert(before.dom() =~= Set::empty());
                    assert(out@.len()==count);
                    assert(keys.to_set() =~= original.dom());
                    return (out,Ghost(keys));
                },
            }
        }
    }
}
}

include!("../../ritsu/proofs/shared/visits.rs");

verus! {
impl<W> Batch<W> {
    // Flattened iteration is represented by the collection witness. Rust
    // passes the iterator directly to this same visit loop.
    fn invoke<F,R:Fn(W)->Outcome<F>,D:Fn(F)>(self,run:R,dispose:D)
        ->(out:(Option<F>,Ghost<Seq<u128>>,Ghost<Seq<Outcome<F>>>))
        requires self.valid(),forall|w:W| #[trigger] run.requires((w,)),
            forall|f:F| #[trigger] dispose.requires((f,)),
        ensures out.1@.len()==self.observers@.dom().len(),out.1@.len()==out.2@.len(),
            out.1@.to_set()==self.observers@.dom(),
            forall|i:int,j:int| #![trigger out.1@[i],out.1@[j]]
                0<=i<j<out.1@.len() ==> out.1@[i]<out.1@[j],
            forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==>
                self.observers@.contains_key(out.1@[i])
                && run.ensures((self.observers@[out.1@[i]].value(),),out.2@[i]),
            first_failure(out.2@,out.0),disposed(dispose,out.2@),
    {
        let (items,keys)=self.collect();
        let (fault,log)=visit_all(items,run,dispose);
        proof {
            earliest(log@);
            assert forall|i:int| #![trigger keys@[i]] 0<=i<keys@.len() implies
                self.observers@.contains_key(keys@[i])
                && run.ensures((self.observers@[keys@[i]].value(),),log@[i]) by {
                assert(run.ensures((items@[i],),log@[i]));
            }
        }
        (fault,keys,log)
    }
}
}

verus! {
// The first callback can cause cancellation of its own listener and
// repoll of its peer. A new registration uses the empty inline slot.
// Neither operation can recall the peer's detached observer.
fn detached_reuse<W>(first:W,second:W,recheck:W,later:W)->(out:(W,W,W,W))
    ensures out==(first,second,recheck,later),
{
    let mut q=Listeners::<W>::new();
    assert(q.slots().dom() =~= Set::empty());
    let (mut a,ha)=q.listen();
    let (mut b,hb)=q.listen();
    assert(q.slots().dom() =~= set![0u128,1u128]);
    assert(a==0 && b==1);
    let (Tracked(ha),_)=q.poll(&mut a,ha,first);
    assert(ha.is_some() && q.observers@.contains_key(a));
    assert(q.observers@[a].value()==first);
    let ghost first_right=q.observers@[a];
    let (Tracked(hb),_)=q.poll(&mut b,hb,second);
    assert(a==0 && b==1);
    assert(hb.is_some() && q.observers@.contains_key(b));
    assert(q.observers@.remove(b).contains_key(a) && q.observers@.remove(b)[a]==first_right);
    assert(q.observers@.dom() =~= set![0u128,1u128]);
    assert(q.observers@[0u128].value()==first && q.observers@[1u128].value()==second);
    let mut batch=q.detach_all();
    let (_,head)=batch.step(Ghost(false),Ghost(false)).unwrap();
    let (mut c,hc)=q.listen();
    let (Tracked(hc),_)=q.poll(&mut c,hc,later);
    assert(c==2 && q.observers@.contains_key(c));
    let removed=q.cancel(a,Tracked(ha.tracked_unwrap()));
    assert(removed.is_none());
    let (_,unused)=q.poll(&mut b,Tracked(hb.tracked_unwrap()),recheck);
    let (_,peer)=batch.step(Ghost(false),Ghost(false)).unwrap();
    assert(batch.slots().is_empty() && batch.observers@.is_empty());
    let (_,last)=q.wake().unwrap();
    let retired=q.cancel(c,Tracked(hc.tracked_unwrap()));
    assert(retired.is_none() && q.live@@.is_empty() && q.observers@.is_empty());
    (head.unwrap(),peer.unwrap(),unused.unwrap(),last.unwrap())
}
}

verus! {
// Track the batch which removed the target only. Concurrent
// publications can dispatch separate batches without acquiring any
// rights to the target's already detached observer.
enum ServiceInput { Notify(bool), Poll, Visit(bool), Return(bool), Other }
enum Responsible { Publisher, Poller, Iterator, Callback, Complete }
struct Service {
    ticket:Interest,
    batch:Dispatch,
    last:ServiceInput,
}

spec fn pending(s:Interest)->bool { s.keys.contains(s.target) }
spec fn service_valid(s:Service)->bool {
    &&& !s.ticket.keys.contains(u128::MAX)
    &&& pending(s.ticket) ==> work(s.batch)==0
}
spec fn service_next()->ActionPred<Service> {
    |s:Service,t:Service| {
        &&& service_valid(s) && service_valid(t)
        &&& match t.last {
            ServiceInput::Notify(all)=>{
                &&& notify()(s.ticket,t.ticket)
                &&& if pending(s.ticket) && !pending(t.ticket) {
                    &&& t.batch.writes==0 && !t.batch.failed
                    &&& if all {
                        !t.batch.calling && t.batch.reads==s.ticket.keys.len()
                            && t.batch.reads<=usize::MAX+1 && t.ticket.keys.is_empty()
                    } else {t.batch.reads==0 && t.ticket.keys==s.ticket.keys.remove(s.ticket.target)}
                } else {t.batch==s.batch}
            },
            ServiceInput::Poll=>repolled()(s.ticket,t.ticket) && t.batch==s.batch,
            ServiceInput::Visit(call)=>!s.batch.calling && s.ticket==t.ticket
                && t.batch==advance_dispatch(s.batch,false,call),
            ServiceInput::Return(fail)=>s.batch.calling && s.ticket==t.ticket
                && t.batch==advance_dispatch(s.batch,fail,false),
            ServiceInput::Other=>s.ticket.target==t.ticket.target
                && (s.ticket.target==u128::MAX || next()(s.ticket,t.ticket))
                && pending(s.ticket)==pending(t.ticket) && s.batch==t.batch,
        }
    }
}
spec fn service_work(s:Service)->nat {
    rank(s.ticket)+work(s.batch)+if pending(s.ticket) {2*(usize::MAX as nat+1)}else{0nat}
}
spec fn who(s:Service)->Responsible {
    if pending(s.ticket) {Responsible::Publisher}
    else if s.batch.calling {Responsible::Callback}
    else if work(s.batch)>0 {Responsible::Iterator}
    else if s.ticket.target!=u128::MAX {Responsible::Poller}
    else {Responsible::Complete}
}
spec fn event_input()->ActionPred<Service> {
    |s:Service,t:Service| match who(s) {
        Responsible::Publisher=>t.last is Notify,
        Responsible::Poller=>t.last==ServiceInput::Poll,
        Responsible::Iterator=>t.last is Visit,
        Responsible::Callback=>t.last is Return,
        Responsible::Complete=>true,
    }
}
spec fn resolved()->StatePred<Service> {
    |s:Service|s.ticket.target==u128::MAX && s.batch.reads==0
        && s.batch.writes==0 && !s.batch.calling
}
proof fn service_descent(s:Service,t:Service)
    requires service_next()(s,t),
    ensures service_work(t)<=service_work(s),
        event_input()(s,t) && service_work(s)>0 ==> service_work(t)<service_work(s),
        service_work(s)==service_work(t) ==> who(t)==who(s),
        resolved()(s)==(service_work(s)==0),resolved()(t)==(service_work(t)==0),
{
    if s.ticket.target!=u128::MAX {monotone(s.ticket,t.ticket);}
    match t.last {
        ServiceInput::Visit(_)=>{if s.batch.reads>0 {} else if s.batch.writes>0 {}},
        ServiceInput::Notify(all)=>{if pending(s.ticket) && !pending(t.ticket) {}},
        _=>{},
    }
}
}

mod listener_service { include!("role_progress.rs"); }
verus! {
spec fn obligations()->listener_service::Duties<Service,Responsible> {
    listener_service::Duties{next:service_next(),service:event_input(),
        role:|s:Service|who(s),rank:|s:Service|service_work(s)}
}
proof fn event_enabled()
    ensures forall|s:Service| #[trigger] enabled(event_input())(s),
{
    assert forall|s:Service| #[trigger] enabled(event_input())(s) by {
        let last=match who(s) {
            Responsible::Publisher=>ServiceInput::Notify(true),
            Responsible::Poller=>ServiceInput::Poll,
            Responsible::Iterator=>ServiceInput::Visit(false),
            Responsible::Callback=>ServiceInput::Return(false),
            Responsible::Complete=>ServiceInput::Other,
        };
        assert(event_input()(s,Service{last,..s}));
    }
}

proof fn callback_and_repoll(model:TempPred<Service>)
    requires model.entails(always(lift_action(service_next()))),
        forall|r:Responsible| #[trigger] model.entails(weak_fairness(obligations().duty(r))),
    ensures model.entails(lift_state(|s:Service|pending(s.ticket)).leads_to(always(lift_state(resolved())))),
{
    event_enabled();
    assert forall|s:Service,t:Service| #[trigger] service_next()(s,t) implies {
        &&& service_work(t)<=service_work(s)
        &&& event_input()(s,t) && service_work(s)>0 ==> service_work(t)<service_work(s)
        &&& service_work(s)==service_work(t) ==> who(t)==who(s)
        &&& resolved()(s)==(service_work(s)==0) && resolved()(t)==(service_work(t)==0)
    } by {service_descent(s,t);}
    obligations().settle(model,|s:Service|pending(s.ticket),resolved());
}
}

verus! {
impl<W> Listeners<W> {
    proof fn excludes_done(&self)
        requires self.valid(),
        ensures !self.slots().dom().contains(u128::MAX),
    {
        if self.slots().dom().contains(u128::MAX) {assert(self.live@@.contains_key(u128::MAX));}
    }

    spec fn observes(&self,s:Service)->bool {
        self.valid() && service_valid(s) && self.status(s.ticket.target)==s.ticket
        && (s.ticket.target!=u128::MAX ==> self.live@@.contains_key(s.ticket.target))
    }

    spec fn cut(&self,s:Service,last:ServiceInput)->Service {
        Service{ticket:self.status(s.ticket.target),last,..s}
    }

    fn detach_cut(&mut self,Ghost(s):Ghost<Service>,guarded:bool)->(out:Batch<W>)
        requires old(self).observes(s),pending(s.ticket),
        ensures out.valid(),out.observers@==old(self).observers@,
            final(self).live@==old(self).live@,final(self).slots().is_empty(),
            final(self).observers@.is_empty(),
            final(self).observes(Service{ticket:final(self).status(s.ticket.target),
                batch:out.view(false,false,guarded),last:ServiceInput::Notify(true)}),
            service_next()(s,Service{ticket:final(self).status(s.ticket.target),
                batch:out.view(false,false,guarded),last:ServiceInput::Notify(true)}),
    {
        let b=self.detach_all();
        proof {self.excludes_done();}
        b
    }

    fn wake_cut(&mut self,Ghost(s):Ghost<Service>)->(out:(u128,Option<W>))
        requires old(self).observes(s),pending(s.ticket),
        ensures service_next()(s,Service{ticket:final(self).status(s.ticket.target),
            batch:if out.0==s.ticket.target {
                Dispatch{reads:0,writes:0,calling:out.1.is_some(),failed:false,guarded:false}
            } else {s.batch},last:ServiceInput::Notify(false)}),
            out.1==value_of(right_at(old(self).observers@,out.0)),
    {
        let out=self.wake().unwrap();
        proof {
            self.excludes_done();
            assert(self.slots().dom() =~= old(self).slots().dom().remove(out.0));
        }
        out
    }

    fn poll_cut(&mut self,k:&mut u128,h:Tracked<ListenerKey>,w:W,Ghost(s):Ghost<Service>)
        ->(out:(Tracked<Option<ListenerKey>>,Option<W>))
        requires old(self).observes(s),old(self).live@.id()==h@.id(),*old(k)==h@.key(),
            *old(k)==s.ticket.target,
        ensures final(self).observes(Service{ticket:final(self).status(*final(k)),last:ServiceInput::Poll,..s}),
            service_next()(s,Service{ticket:final(self).status(*final(k)),last:ServiceInput::Poll,..s}),
            out.0@.is_some()==pending(s.ticket),!pending(s.ticket) ==> out.1==Some(w),
            pending(s.ticket) ==> out.1==value_of(right_at(old(self).observers@,*old(k))),
            pending(s.ticket) ==> final(self).observers@.contains_key(*final(k))
                && final(self).observers@[*final(k)].value()==w,
            !pending(s.ticket) ==> final(self).observers@==old(self).observers@,
    {
        let out=self.poll(k,h,w);
        proof {self.excludes_done();}
        out
    }

    fn new_cut(&mut self,Ghost(s):Ghost<Service>)->(out:(u128,Tracked<ListenerKey>))
        requires old(self).observes(s),old(self).next<u128::MAX,
        ensures service_next()(s,final(self).cut(s,ServiceInput::Other)),
            final(self).observes(final(self).cut(s,ServiceInput::Other)),
            out.1@.key()==out.0,out.1@.id()==final(self).live@.id(),
    {
        let out=self.listen();
        proof {
            self.excludes_done();
        }
        out
    }

    fn cancel_cut(&mut self,k:u128,h:Tracked<ListenerKey>,Ghost(s):Ghost<Service>)->(out:Option<W>)
        requires old(self).observes(s),old(self).live@.id()==h@.id(),k==h@.key(),k!=s.ticket.target,
        ensures service_next()(s,final(self).cut(s,ServiceInput::Other)),
            final(self).observes(final(self).cut(s,ServiceInput::Other)),
            out==value_of(right_at(old(self).observers@,k)),
    {
        let out=self.cancel(k,h);
        proof {
            self.excludes_done();
        }
        out
    }
}
}

verus! {
fn dispatch_cut<W>(b:&mut Batch<W>,Ghost(s):Ghost<Service>)->(out:(u128,Option<W>))
    requires service_valid(s),old(b).valid(),!old(b).slots().is_empty(),
        s.batch==old(b).view(false,s.batch.failed,s.batch.guarded),
    ensures final(b).valid(),out.1==value_of(right_at(old(b).observers@,out.0)),
        final(b).observers@==old(b).observers@.remove(out.0),
        service_next()(s,Service{last:ServiceInput::Visit(out.1.is_some()),
            batch:final(b).view(out.1.is_some(),s.batch.failed,s.batch.guarded),..s}),
{
    let out=b.step(Ghost(s.batch.failed),Ghost(s.batch.guarded)).unwrap();
    assert(old(b).slots().dom().len()>0);
    out
}

fn callback_cut<F>(saved:&mut Option<F>,fault:Option<F>,guarded:bool,Ghost(s):Ghost<Service>)
    ->(out:Option<F>)
    requires service_valid(s),s.batch.calling,s.batch.failed==old(saved).is_some(),
        s.batch.guarded==guarded,
    ensures service_next()(s,Service{last:ServiceInput::Return(fault.is_some()),
            batch:Dispatch{calling:false,failed:final(saved).is_some(),..s.batch},..s}),
        if guarded || old(saved).is_some() {out==fault && *final(saved)==*old(saved)}
            else {out.is_none() && *final(saved)==fault},
{
    callback_return(saved,fault,guarded,Ghost(s.batch))
}
}

// Follow one registered listener through detach and the actual visit
// loop. The matching callback may fail. It is still invoked exactly once
// and the outcome for this ticket is in that same log position.
verus! {
fn deliver_ticket<W,F,R:Fn(W)->Outcome<F>,D:Fn(F)>(
    q:&mut Listeners<W>,target:u128,run:R,dispose:D,
)->(out:(Option<F>,Ghost<Seq<u128>>,Ghost<Seq<Outcome<F>>>,Ghost<int>))
    requires old(q).valid(),old(q).observers@.contains_key(target),
        forall|w:W| #[trigger] run.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(q).valid(),final(q).live@==old(q).live@,final(q).slots().is_empty(),
        out.1@.to_set()==old(q).observers@.dom(),out.1@.len()==out.2@.len(),
        0<=out.3@<out.2@.len(),out.1@[out.3@]==target,
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() && out.1@[i]==target ==> i==out.3@,
        run.ensures((old(q).observers@[target].value(),),out.2@[out.3@]),
        first_failure(out.2@,out.0),disposed(dispose,out.2@),
{
    let batch=q.detach_all();
    let (failed,keys,log)=batch.invoke(run,dispose);
    assert(keys@.to_set().contains(target));
    assert(keys@.contains(target));
    let ghost at=choose|i:int| 0<=i<keys@.len() && keys@[i]==target;
    proof {
        assert forall|i:int| #![trigger keys@[i]] 0<=i<keys@.len() && keys@[i]==target implies i==at by {
            if i<at {assert(keys@[i]<keys@[at]);}
            if at<i {assert(keys@[at]<keys@[i]);}
        }
        assert(run.ensures((batch.observers@[keys@[at]].value(),),log@[at]));
    }
    (failed,keys,log,Ghost(at))
}
}

verus! {
impl<W> Listeners<W> {
    // The listener may have already consumed the detached ticket.
    // The old batch still owns its callbacks during newer publications.
    fn later_publication(&mut self,Ghost(s):Ghost<Service>)->(out:Batch<W>)
        requires old(self).observes(s),!pending(s.ticket),
        ensures out.valid(),out.observers@==old(self).observers@,
            service_next()(s,final(self).cut(s,ServiceInput::Notify(true))),
            final(self).observes(final(self).cut(s,ServiceInput::Notify(true))),
    {
        let b=self.detach_all();
        assert(self.slots().dom() =~= Set::empty());
        b
    }

    fn peer_poll_cut(&mut self,k:&mut u128,h:Tracked<ListenerKey>,w:W,Ghost(s):Ghost<Service>)
        ->(out:(Tracked<Option<ListenerKey>>,Option<W>))
        requires old(self).observes(s),old(self).live@.id()==h@.id(),*old(k)==h@.key(),
            *old(k)!=s.ticket.target,
        ensures service_next()(s,final(self).cut(s,ServiceInput::Other)),
            final(self).observes(final(self).cut(s,ServiceInput::Other)),
            out.0@.is_some()==old(self).slots().contains_key(*old(k)),
    {
        self.poll(k,h,w)
    }
}
}

// Cancellation and repoll have different outcomes. Keep service_next
// for a persistent subscriber. Distinguish a withdrawal by discarding
// the target identity on an Other step. Ordinary Other steps preserve
// that identity, so this edge cannot be mistaken for a refresh.
verus! {
spec fn withdrawal(s:Service,t:Service)->bool {
    &&& service_valid(s) && service_valid(t)
    &&& s.ticket.target!=u128::MAX && t.ticket.target==u128::MAX
    &&& t.last==ServiceInput::Other
    &&& t.ticket.keys==s.ticket.keys.remove(s.ticket.target)
    &&& if pending(s.ticket) {
        // Registration is optional. A returned observer is retired
        // outside the lock, and only its destructor is outstanding.
        t.batch.reads==0 && t.batch.writes==0 && !t.batch.failed
    } else {
        // The batch may be partway through visiting other callbacks.
        // No ticket operation can recall its observer.
        t.batch==s.batch
    }
}

spec fn after_withdrawal(s:Service,retire:bool,guarded:bool)->Service {
    Service {
        ticket:Interest{target:u128::MAX,keys:s.ticket.keys.remove(s.ticket.target)},
        batch:if pending(s.ticket) {
            Dispatch{reads:0,writes:0,calling:retire,failed:false,guarded}
        } else {s.batch},
        last:ServiceInput::Other,
    }
}

spec fn settlement_next()->ActionPred<Service> {
    |s:Service,t:Service|service_next()(s,t) || withdrawal(s,t)
}

impl<W> Listeners<W> {
    // The same affine right is consumed by the production cancel_event
    // projection. The sentinel is a ghost terminal state for this drop.
    fn retire_target(&mut self,k:u128,h:Tracked<ListenerKey>,guarded:bool,Ghost(s):Ghost<Service>)
        ->(out:Option<W>)
        requires old(self).observes(s),old(self).live@.id()==h@.id(),
            k==h@.key(),k==s.ticket.target,k!=u128::MAX,
        ensures final(self).observes(after_withdrawal(s,out.is_some(),guarded)),
            withdrawal(s,after_withdrawal(s,out.is_some(),guarded)),
            final(self).slots()==old(self).slots().remove(k),
            final(self).live@@==old(self).live@@.remove(k),
            final(self).observers@==old(self).observers@.remove(k),
            out==value_of(right_at(old(self).observers@,k)),
            !pending(s.ticket) ==> out.is_none(),
    {
        let retired=self.cancel(k,h);
        proof {
            self.excludes_done();
            assert(self.slots().dom() =~= old(self).slots().dom().remove(k));
            if !pending(s.ticket) {
                assert(!old(self).slots().contains_key(k));
                assert(!old(self).observers@.contains_key(k));
            }
        }
        retired
    }
}

proof fn withdrawal_descent(s:Service,t:Service)
    requires withdrawal(s,t),
    ensures !pending(s.ticket) ==> t.batch==s.batch,
        service_work(t)<service_work(s),
        resolved()(s)==(service_work(s)==0),resolved()(t)==(service_work(t)==0),
{
    assert(!pending(t.ticket));
    assert(rank(t.ticket)==0);
    if pending(s.ticket) {
        assert(work(t.batch)<=1);
        assert(rank(s.ticket)>=2);
    } else {
        assert(rank(s.ticket)==1);
    }
}

spec fn settlement_duties()->listener_service::Duties<Service,Responsible> {
    listener_service::Duties{next:settlement_next(),service:event_input(),
        role:|s:Service|who(s),rank:|s:Service|service_work(s)}
}

// A listener can either finish polling or cancel. Cancellation itself
// needs no fairness premise, and it cannot count as a callback return.
proof fn cancellation_or_repoll(model:TempPred<Service>)
    requires model.entails(always(lift_action(settlement_next()))),
        forall|r:Responsible| #[trigger] model.entails(weak_fairness(settlement_duties().duty(r))),
    ensures model.entails(lift_state(|s:Service|s.ticket.target!=u128::MAX)
        .leads_to(always(lift_state(resolved())))),
{
    event_enabled();
    assert forall|s:Service,t:Service| #[trigger] settlement_next()(s,t) implies {
        &&& service_work(t)<=service_work(s)
        &&& event_input()(s,t) && service_work(s)>0 ==> service_work(t)<service_work(s)
        &&& service_work(s)==service_work(t) ==> who(t)==who(s)
        &&& resolved()(s)==(service_work(s)==0) && resolved()(t)==(service_work(t)==0)
    } by {
        if service_next()(s,t) {service_descent(s,t);}
        else {withdrawal_descent(s,t);}
    }
    settlement_duties().settle(model,|s:Service|s.ticket.target!=u128::MAX,resolved());
}
}

// Serialize withdrawal on each side of detachment. The caller receives
// the removed observer for retirement in the first order only. Every
// other registered observer runs exactly once even when callbacks fail.
verus! {
fn withdraw_and_drain<W,F,R:Fn(W)->Outcome<F>,D:Fn(F)>(
    q:&mut Listeners<W>,k:u128,h:Tracked<ListenerKey>,before:bool,
    run:R,dispose:D,Ghost(s):Ghost<Service>,
)->(out:(Option<W>,Option<F>,Ghost<Seq<u128>>,Ghost<Seq<Outcome<F>>>))
    requires old(q).observes(s),pending(s.ticket),k==s.ticket.target,
        old(q).live@.id()==h@.id(),k==h@.key(),
        forall|w:W| #[trigger] run.requires((w,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(q).valid(),final(q).live@@==old(q).live@@.remove(k),
        final(q).slots().is_empty(),final(q).observers@.is_empty(),
        out.0==(if before {value_of(right_at(old(q).observers@,k))} else {None}),
        out.2@.to_set()==(if before {old(q).observers@.dom().remove(k)}
            else {old(q).observers@.dom()}),
        out.2@.len()==out.3@.len(),
        forall|i:int,j:int| #![trigger out.2@[i],out.2@[j]]
            0<=i<j<out.2@.len() ==> out.2@[i]<out.2@[j],
        forall|i:int| #![trigger out.2@[i]] 0<=i<out.2@.len() ==>
            old(q).observers@.contains_key(out.2@[i])
            && run.ensures((old(q).observers@[out.2@[i]].value(),),out.3@[i]),
        first_failure(out.3@,out.1),disposed(dispose,out.3@),
{
    assert(k!=u128::MAX);
    let (retired,batch)=if before {
        let w=q.retire_target(k,h,false,Ghost(s));
        assert(q.observers@.dom() =~= old(q).observers@.dom().remove(k));
        (w,q.detach_all())
    } else {
        let b=q.detach_cut(Ghost(s),false);
        let ghost detached=Service{ticket:q.status(k),batch:b.view(false,false,false),
            last:ServiceInput::Notify(true)};
        assert(!pending(detached.ticket));
        let w=q.retire_target(k,h,false,Ghost(detached));
        assert(q.slots() =~= Map::empty());
        assert(q.observers@ =~= Map::empty());
        (w,b)
    };
    let (fault,ids,log)=batch.invoke(run,dispose);
    assert forall|i:int| #![trigger ids@[i]] 0<=i<ids@.len() implies
        old(q).observers@.contains_key(ids@[i])
        && run.ensures((old(q).observers@[ids@[i]].value(),),log@[i]) by {
        assert(batch.observers@.contains_key(ids@[i]));
        assert(batch.observers@[ids@[i]]==old(q).observers@[ids@[i]]);
    }
    (retired,fault,ids,log)
}
}

// Enrollment::poll releases the guard before finishing its displaced
// observer. A selected listener instead returns the unused new handle.
// The isolated adapter catches a failure during an existing unwind.
include!("../../ritsu/src/primitives/finish_steps.rs");
include!("../../ritsu/proofs/shared/finish.rs");
finish_steps!(check_finish);

verus! {
spec fn displaced<W>(prior:WakeRights<W>,interest:Interest,next:W)->Option<W> {
    if pending(interest) {value_of(right_at(prior,interest.target))} else {Some(next)}
}

fn refresh_and_retire<W,F,A:Fn(W)->Option<F>,B:Fn(W)->Option<F>>(
    q:&mut Listeners<W>,k:&mut u128,h:Tracked<ListenerKey>,next:W,
    unwinding:bool,isolated:A,ordinary:B,Ghost(s):Ghost<Service>,
)->(out:(Tracked<Option<ListenerKey>>,Option<F>))
    requires old(q).observes(s),old(q).live@.id()==h@.id(),*old(k)==h@.key(),
        *old(k)==s.ticket.target,
        forall|w:W| #[trigger] isolated.requires((w,)),
        forall|w:W| #[trigger] ordinary.requires((w,)),
        forall|w:W,r:Option<F>| #[trigger] isolated.ensures((w,),r) ==> r.is_none(),
    ensures unwinding ==> out.1.is_none(),
        final(q).observes(Service{ticket:final(q).status(*final(k)),last:ServiceInput::Poll,..s}),
        service_next()(s,Service{ticket:final(q).status(*final(k)),last:ServiceInput::Poll,..s}),
        out.0@.is_some()==pending(s.ticket),
        pending(s.ticket) ==> final(q).observers@.contains_key(*final(k))
            && final(q).observers@[*final(k)].value()==next,
        !pending(s.ticket) ==> final(q).observers@==old(q).observers@,
        if let Some(w)=displaced(old(q).observers@,s.ticket,next) {
            if unwinding {isolated.ensures((w,),out.1)} else {ordinary.ensures((w,),out.1)}
        } else {out.1.is_none()},
{
    let (right,retired)=q.poll_cut(k,h,next,Ghost(s));
    assert(retired==displaced(old(q).observers@,s.ticket,next));
    let failure=match retired {
        Some(old)=>finish_one(old,unwinding,isolated,ordinary),
        None=>None,
    };
    (right,failure)
}
}

// Drop consumes the ticket. Only an observer still in the registry
// gives the dropping caller work. A selected batch remains independent.
verus! {
fn withdraw_and_retire<W,F,A:Fn(W)->Option<F>,B:Fn(W)->Option<F>>(
    q:&mut Listeners<W>,k:u128,h:Tracked<ListenerKey>,
    unwinding:bool,isolated:A,ordinary:B,Ghost(s):Ghost<Service>,
)->(out:(Option<F>,Ghost<Service>))
    requires old(q).observes(s),old(q).live@.id()==h@.id(),
        k==h@.key(),k==s.ticket.target,k!=u128::MAX,
        forall|w:W| #[trigger] isolated.requires((w,)),
        forall|w:W| #[trigger] ordinary.requires((w,)),
        forall|w:W,r:Option<F>| #[trigger] isolated.ensures((w,),r) ==> r.is_none(),
    ensures pending(s.ticket) ==> resolved()(out.1@),
        !pending(s.ticket) ==> out.1@.batch==s.batch,
        unwinding ==> out.0.is_none(),
        final(q).observes(out.1@),final(q).live@@==old(q).live@@.remove(k),
        final(q).observers@==old(q).observers@.remove(k),
        if let Some(w)=value_of(right_at(old(q).observers@,k)) {
            &&& withdrawal(s,after_withdrawal(s,true,unwinding))
            &&& service_next()(after_withdrawal(s,true,unwinding),out.1@)
            &&& out.1@.last==ServiceInput::Return(out.0.is_some())
            &&& if unwinding {isolated.ensures((w,),out.0)} else {ordinary.ensures((w,),out.0)}
        } else {
            withdrawal(s,out.1@) && out.1@==after_withdrawal(s,false,unwinding) && out.0.is_none()
        },
{
    let retired=q.retire_target(k,h,unwinding,Ghost(s));
    let ghost mid=after_withdrawal(s,retired.is_some(),unwinding);
    match retired {
        Some(observer)=>{
            assert(pending(s.ticket));
            let outcome=finish_one(observer,unwinding,isolated,ordinary);
            let ghost returned=Service{last:ServiceInput::Return(outcome.is_some()),
                batch:Dispatch{calling:false,failed:outcome.is_some(),..mid.batch},..mid};
            (outcome,Ghost(returned))
        },
        None=>(None,Ghost(mid)),
    }
}
}
