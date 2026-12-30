// Staged and exposed permits are charged to the same pool. A callback
// may reenter the semaphore between stage_lease and commit_lease, so
// accounting cannot depend on retaining the pool mutex across that gap.
include!("lease.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Waiting<P>=GhostPointsTo<u128,P>;
type Charged<P>=GhostPointsTo<nat,P>;
struct Staged<P> { pool:Option<P>,grant:Tracked<Charged<P>> }
struct Permit<P> { pool:P,grant:Tracked<Charged<P>> }
struct Pool<P,W> {
    queue:BTreeMap<u128,W>,
    next:u128,
    free:usize,
    cap:usize,
    live:Tracked<GhostMapAuth<u128,P>>,
    held:Tracked<GhostMapAuth<nat,P>>,
    issued:Ghost<nat>,
}

spec fn same_pool<P,W>(s:&Pool<P,W>,t:&Pool<P,W>)->bool {
    s.cap==t.cap && s.live@.id()==t.live@.id() && s.held@.id()==t.held@.id()
}

spec fn pending_handle<P>(live:&GhostMapAuth<u128,P>,h:Option<Waiting<P>>,ticket:Option<u128>,p:P)->bool {
    match h {
        None=>ticket.is_none(),
        Some(t)=>t.id()==live.id() && ticket==Some(t.key()) && t.value()==p,
    }
}

proof fn move_waiter<P>(tracked live:&mut GhostMapAuth<u128,P>,tracked h:Option<Waiting<P>>,
    prior:Option<u128>,now:Option<u128>,pool:P)->(tracked out:Option<Waiting<P>>)
    requires pending_handle(old(live),h,prior,pool),
        prior.is_some() && now.is_some() ==> prior==now,
        prior.is_none() && now.is_some() ==> !old(live)@.contains_key(now.unwrap()),
    ensures final(live).id()==old(live).id(),
        final(live)@.dom()==advance(old(live)@.dom(),prior,now),
        pending_handle(final(live),out,now,pool),
{
    let tracked next=if let Some(t)=h {
        t.agree(live);
        if now.is_some() {Some(t)} else {live.delete_points_to(t);None}
    } else if let Some(k)=now {
        Some(live.insert(k,pool))
    } else {None};
    assert(live@.dom() =~= advance(old(live)@.dom(),prior,now));
    next
}

spec fn ordered<P>(m:Map<nat,P>,issued:nat)->bool {
    forall|k:nat| #[trigger] m.contains_key(k) ==> k<issued
}
proof fn charge<P>(tracked held:&mut GhostMapAuth<nat,P>,issued:nat,pool:P)
    ->(tracked out:Charged<P>)
    requires ordered(old(held)@,issued),
    ensures final(held).id()==old(held).id(),out.id()==final(held).id(),
        final(held)@.dom()==old(held)@.dom().insert(issued),
        out.key()==issued,out.value()==pool,ordered(final(held)@,issued+1),
        final(held)@.dom().len()==old(held)@.dom().len()+1,
{
    assert(!held@.contains_key(issued));
    let tracked right=held.insert(issued,pool);
    assert(held@.dom() =~= old(held)@.dom().insert(issued));
    right
}

impl<P,W> Pool<P,W> {
    spec fn inv(&self)->bool {
        &&& btree_map_wf(&self.queue)
        &&& ordered(self.held@@,self.issued@)
        &&& balanced(self.queue@,self.live@@.dom(),self.next,self.free,self.held@@.dom().len(),self.cap)
    }
    spec fn staged(&self,d:&Staged<P>)->bool {
        d.grant@.id()==self.held@.id() && d.pool==Some(d.grant@.value())
    }
    spec fn owns(&self,p:&Permit<P>)->bool {
        p.grant@.id()==self.held@.id() && p.pool==p.grant@.value()
    }

    fn new(cap:usize)->(out:Self)
        ensures out.inv(),out.issued@==0,out.next==0,out.cap==cap,out.free==cap,out.live@@.is_empty(),out.held@@.is_empty(),
    {
        let tracked (live,_)=GhostMapAuth::new(Map::empty());
        let tracked (held,_)=GhostMapAuth::new(Map::empty());
        let queue=BTreeMap::<u128,W>::new();
        proof {initial(queue@,cap);}
        Self{queue,next:0,free:cap,cap,live:Tracked(live),held:Tracked(held),issued:Ghost(0)}
    }

    fn fast(&mut self,source:&mut Option<P>)->(out:Option<Permit<P>>)
        requires old(self).inv(),old(source).is_some(),
        ensures final(self).inv(),same_pool(old(self),final(self)),
            final(self).live@==old(self).live@,final(self).queue@==old(self).queue@,
            final(self).next==old(self).next,
            out.is_some()==(old(self).free>0),
            final(self).issued@==old(self).issued@+if out.is_some(){1nat}else{0nat},
            out.is_some() ==> out.unwrap().grant@.key()==old(self).issued@
                && final(self).held@@.dom()==old(self).held@@.dom().insert(old(self).issued@),
            out.is_some() ==> admissible(old(self).live@@.dom(),None,old(self).held@@.dom().len(),old(self).cap),
            if let Some(p)=out {
                final(self).owns(&p) && Some(p.pool)==*old(source) && final(source).is_none()
                && final(self).held@@.dom().len()==old(self).held@@.dom().len()+1
            } else {*final(source)==*old(source) && final(self).held@==old(self).held@},
    {
        let took=try_now::<W>(&mut self.free,self.next,self.cap,Ghost(self.queue@),
            Ghost(self.live@@.dom()),Ghost(self.held@@.dom().len()));
        if took {
            let pool=commit_lease(source);
            let tracked token=charge(self.held.borrow_mut(),self.issued@,pool);
            self.issued=Ghost(self.issued@+1);
            Some(Permit{pool,grant:Tracked(token)})
        } else {None}
    }

    fn poll(&mut self,source:&mut Option<P>,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<Waiting<P>>>,
        observer:W)->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
        requires old(self).inv(),old(source).is_some(),
            pending_handle(&old(self).live@,h,*old(ticket),old(source).unwrap()),
            old(ticket).is_some() || old(self).free>0 || old(self).next<u128::MAX,
        ensures final(self).inv(),same_pool(old(self),final(self)),
            final(self).issued@==old(self).issued@+if out.0.is_some(){1nat}else{0nat},
            pending_handle(&final(self).live@,out.1@,*final(ticket),old(source).unwrap()),
            final(self).live@@.dom()==advance(old(self).live@@.dom(),*old(ticket),*final(ticket)),
            old(ticket).is_none() ==> out.0.is_some()==(old(self).free>0),
            out.0.is_some() ==> admissible(old(self).live@@.dom(),*old(ticket),old(self).held@@.dom().len(),old(self).cap),
            !out.0.is_some() ==> *final(ticket)==if old(ticket).is_some(){*old(ticket)}else{Some(old(self).next)},
            final(self).next==old(self).next+(if old(ticket).is_none() && !out.0.is_some(){1int}else{0int}),
            out.0.is_some()==final(ticket).is_none(),out.0.is_some()==final(source).is_none(),
            old(ticket).is_some() ==> out.0.is_some()==!old(self).queue@.contains_key(old(ticket).unwrap()),
            if let Some(d)=out.0 {
                final(self).staged(&d) && d.pool==*old(source) && out.2==Some(observer)
                && d.grant@.key()==old(self).issued@
                && final(self).held@@.dom()==old(self).held@@.dom().insert(d.grant@.key())
                && final(self).held@@.dom().len()==old(self).held@@.dom().len()+1
                && final(self).queue@==old(self).queue@
            } else {
                *final(source)==*old(source) && final(self).held@==old(self).held@
                && final(self).queue@==old(self).queue@.insert(final(ticket).unwrap(),observer)
                && out.2==if old(ticket).is_some() {Some(old(self).queue@[old(ticket).unwrap()])} else {None}
            },
    {
        proof {
            if let Some(t)=&h {t.agree(self.live.borrow());}
            assert(!self.live@@.contains_key(self.next));
        }
        let (ready,wake)=attempt(&mut self.queue,&mut self.next,ticket,&mut self.free,observer,
            Ghost(self.live@@.dom()),Ghost(self.held@@.dom().len()),self.cap);
        let tracked active=move_waiter(self.live.borrow_mut(),h,*old(ticket),*ticket,old(source).unwrap());
        let pool=stage_lease(source,ready);
        if ready {
            let tracked token=charge(self.held.borrow_mut(),self.issued@,pool.unwrap());
            self.issued=Ghost(self.issued@+1);
            (Some(Staged{pool,grant:Tracked(token)}),Tracked(active),wake)
        } else {(None,Tracked(active),wake)}
    }
}
}

verus! {
impl<P,W> Pool<P,W> {
    fn withdraw_waiter(&mut self,pool:P,id:u128,Tracked(h):Tracked<Waiting<P>>)
        ->(out:(P,Option<W>,Option<(u128,W)>))
        requires old(self).inv(),h.id()==old(self).live@.id(),h.key()==id,h.value()==pool,
        ensures final(self).inv(),same_pool(old(self),final(self)),
            final(self).issued@==old(self).issued@,
            final(self).held@==old(self).held@,final(self).live@@==old(self).live@@.remove(id),
            out.0==pool,out.1.is_some()==old(self).queue@.contains_key(id),
            if out.1.is_some() {
                final(self).queue@==old(self).queue@.remove(id) && out.2.is_none() && out.1==Some(old(self).queue@[id])
            } else {
                given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.2,false)
            },
    {
        proof {h.agree(self.live.borrow());}
        let mut ticket=Some(id);
        let (retired,forward)=drop_credit(&mut self.queue,&mut ticket,&mut self.free,self.next,
            self.cap,Ghost(self.live@@.dom()),Ghost(self.held@@.dom().len()));
        proof {self.live.borrow_mut().delete_points_to(h);}
        (pool,retired,forward)
    }

    fn expose(&self,mut delivery:Staged<P>)->(out:Permit<P>)
        requires self.staged(&delivery),
        ensures self.owns(&out),out.grant@==delivery.grant@,Some(out.pool)==delivery.pool,
    {
        let pool=commit_lease(&mut delivery.pool);
        assert(delivery.pool.is_none());
        Permit{pool,grant:delivery.grant}
    }

    fn return_charge(&mut self,pool:P,Tracked(h):Tracked<Charged<P>>)->(out:(P,Option<(u128,W)>))
        requires old(self).inv(),old(self).held@.id()==h.id(),pool==h.value(),
        ensures final(self).inv(),same_pool(old(self),final(self)),out.0==pool,
            final(self).issued@==old(self).issued@,old(self).held@@.contains_key(h.key()),
            final(self).live@==old(self).live@,
            final(self).held@@==old(self).held@@.remove(h.key()),
            final(self).held@@.dom().len()+1==old(self).held@@.dom().len(),
            given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.1,false),
    {
        proof {
            h.agree(self.held.borrow());
            assert(self.held@@.dom().len()>0);
        }
        let out=release_lease(&mut self.queue,&mut self.free,self.next,self.cap,pool,
            Ghost(self.live@@.dom()),Ghost(self.held@@.dom().len()));
        proof {self.held.borrow_mut().delete_points_to(h);}
        out
    }

    fn unwind(&mut self,delivery:Staged<P>)->(out:(P,Option<(u128,W)>))
        requires old(self).inv(),old(self).staged(&delivery),
        ensures final(self).inv(),same_pool(old(self),final(self)),Some(out.0)==delivery.pool,
            final(self).issued@==old(self).issued@,old(self).held@@.contains_key(delivery.grant@.key()),
            final(self).live@==old(self).live@,
            final(self).held@@==old(self).held@@.remove(delivery.grant@.key()),
            final(self).held@@.dom().len()+1==old(self).held@@.dom().len(),
            given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.1,false),
    {
        self.return_charge(delivery.pool.unwrap(),delivery.grant)
    }

    fn release(&mut self,permit:Permit<P>)->(out:(P,Option<(u128,W)>))
        requires old(self).inv(),old(self).owns(&permit),
        ensures final(self).inv(),same_pool(old(self),final(self)),out.0==permit.pool,
            final(self).issued@==old(self).issued@,old(self).held@@.contains_key(permit.grant@.key()),
            final(self).live@==old(self).live@,
            final(self).held@@==old(self).held@@.remove(permit.grant@.key()),
            final(self).held@@.dom().len()+1==old(self).held@@.dom().len(),
            given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.1,false),
    {
        self.return_charge(permit.pool,permit.grant)
    }

    proof fn restored(&self)
        requires self.inv(),self.live@@.is_empty(),self.held@@.is_empty(),
        ensures self.free==self.cap,self.queue@.is_empty(),
    {
        assert(self.queue@.dom() =~= Set::empty());
    }
}

proof fn exclusive_charge<P>(tracked a:&mut Charged<P>,tracked b:&Charged<P>)
    requires old(a).id()==b.id(),
    ensures old(a)@==final(a)@,old(a).id()==final(a).id(),old(a).key()!=b.key(),
{
    a.disjoint(b);
}
}

verus! {
// During disposal of the unused observer, an independent caller joins
// the FIFO. Normal exposure and an unwind must both grant that caller
// exactly one turn and return both linear handles.
fn reentrant_acquire<P>(p:P,r:P,panic:bool)->(out:(P,P))
    ensures out==(p,r),
{
    let (a,Tracked(first))=vstd::simple_pptr::PPtr::new(p);
    let (b,Tracked(second))=vstd::simple_pptr::PPtr::new(r);
    let mut pool=Pool::<_,u8>::new(1);
    let mut source=Some(a);
    let (stage,_,_)=pool.poll(&mut source,&mut None,Tracked(None),10);
    let armed=stage.unwrap();
    assert(pool.queue@.is_empty());
    assert(pool.live@@.dom() =~= Set::empty());
    assert(pool.free==0);
    let mut ticket=None;
    let mut other=Some(b);
    let (pending,Tracked(wait),_)=pool.poll(&mut other,&mut ticket,Tracked(None),20);
    assert(pending.is_none());
    assert(pool.queue@ =~= Map::empty().insert(0u128,20u8));
    assert(!pool.queue@.is_empty());
    let (one,wake)=if panic {
        pool.unwind(armed)
    } else {
        let guard=pool.expose(armed);
        pool.release(guard)
    };
    if let Some((k,_))=wake {assert(k==0);}
    assert(wake==Some((0u128,20u8)));
    let (next,_,_)=pool.poll(&mut other,&mut ticket,Tracked(wait),30);
    let permit=pool.expose(next.unwrap());
    let (two,_)=pool.release(permit);
    assert(pool.live@@.dom() =~= Set::empty());
    proof {pool.restored();}
    (one.into_inner(Tracked(first)),two.into_inner(Tracked(second)))
}
}

verus! {
// Two turns illustrate the distinction between selection and delivery.
// The head keeps its reservation while a later recipient finishes first.
fn independent_delivery()->(out:(u8,u8,usize))
    ensures out==(10u8,20u8,2usize),
{
    let mut pool=Pool::<(),u8>::new(2);
    let a=pool.fast(&mut Some(())).unwrap();
    let b=pool.fast(&mut Some(())).unwrap();
    assert(pool.free==0);
    let mut head=None;
    let mut next=None;
    let (_,first,_)=pool.poll(&mut Some(()),&mut head,Tracked(None),10);
    let (_,second,_)=pool.poll(&mut Some(()),&mut next,Tracked(None),20);
    assert(head==Some(0u128) && next==Some(1u128));
    assert(pool.queue@.dom() =~= set![0u128,1u128]);
    assert(pool.queue@.contains_pair(0u128,10u8) && pool.queue@.contains_pair(1u128,20u8));
    let (_,one)=pool.release(a);
    if let Some((k,_))=one {assert(k==0);}
    assert(one==Some((0u128,10u8)));
    assert(pool.queue@.dom() =~= set![1u128]);
    let (_,two)=pool.release(b);
    if let Some((k,_))=two {assert(k==1);}
    assert(two==Some((1u128,20u8)));
    assert(pool.live@@.dom() =~= set![0u128,1u128]);
    assert(!at_front(pool.live@@.dom(),next));
    let (stage,_,_)=pool.poll(&mut Some(()),&mut next,second,21);
    let later=pool.expose(stage.unwrap());
    assert(pool.live@@.dom() =~= set![0u128]);
    let _=pool.release(later);
    assert(pool.free==1 && at_front(pool.live@@.dom(),head));
    let (stage,_,_)=pool.poll(&mut Some(()),&mut head,first,11);
    let earlier=pool.expose(stage.unwrap());
    let _=pool.release(earlier);
    assert(pool.live@@.dom() =~= Set::empty());
    proof {pool.restored();}
    (one.unwrap().1,two.unwrap().1,pool.free)
}
}
