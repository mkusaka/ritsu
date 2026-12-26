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
            forall|k:u128| #[trigger] old(self).live@@.contains_key(k) ==>
                notify()(old(self).status(k),final(self).status(k)),
    {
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
        loop
            invariant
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
                            assert forall|i:int,k:u128| #![trigger keys[i],batch.slots().contains_key(k)]
                                0<=i<keys.len() && batch.slots().contains_key(k) implies keys[i]<k by {
                                assert(old_slots.contains_key(k) && id<k);
                                if i<prior.len() {assert(prior[i]<k);}
                            }
                        }
                    }
                    assert(batch.slots().dom().len()+1==old_slots.dom().len());
                },
                None=>{
                    assert(before.dom() =~= Set::empty());
                    assert(out@.len()==count);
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
