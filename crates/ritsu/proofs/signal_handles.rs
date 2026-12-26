// Notify and AutoResetEvent consume a grant on normal delivery. During
// observer disposal that grant is a pending obligation, not a consumed
// signal. Rolling it back may merge with a later publication.
include!("notify.rs");

verus! {
struct Signals<P,W> {
    queue:BTreeMap<u128,W>,
    next:u128,
    free:usize,
    live:Tracked<GhostMapAuth<u128,P>>,
    staged:Tracked<GhostMapAuth<nat,P>>,
    issued:Ghost<nat>,
    published:Ghost<nat>,
    consumed:Ghost<nat>,
    merged:Ghost<nat>,
}
spec fn linked<P,W>(s:&Signals<P,W>,t:&Signals<P,W>)->bool {
    s.live@.id()==t.live@.id() && s.staged@.id()==t.staged@.id()
}

impl<P,W> Signals<P,W> {
    spec fn used(&self)->nat {self.consumed@+self.staged@@.dom().len()}
    spec fn inv(&self)->bool {
        &&& btree_map_wf(&self.queue) && ordered(self.staged@@,self.issued@)
        &&& accounted(self.queue@,self.live@@.dom(),self.next,self.free,
            self.published@,self.used(),self.merged@)
    }
    spec fn armed(&self,d:&Staged<P>)->bool {
        d.grant@.id()==self.staged@.id() && d.pool==Some(d.grant@.value())
    }
    fn new(raised:bool)->(out:Self)
        ensures out.inv(),out.next==0,out.free==if raised {1usize}else{0usize},out.live@@.is_empty(),out.staged@@.is_empty(),
            out.published@==if raised {1nat}else{0nat},out.consumed@==0,out.merged@==0,
    {
        let queue=BTreeMap::<u128,W>::new();
        let tracked (live,_)=GhostMapAuth::new(Map::empty());
        let tracked (staged,_)=GhostMapAuth::new(Map::empty());
        proof {empty_notify(queue@,raised);}
        Self{queue,next:0,free:if raised {1}else{0},live:Tracked(live),staged:Tracked(staged),
            issued:Ghost(0),published:Ghost(if raised {1nat}else{0nat}),consumed:Ghost(0),merged:Ghost(0)}
    }

    fn set(&mut self)->(wake:Option<(u128,W)>)
        requires old(self).inv(),
        ensures final(self).inv(),linked(old(self),final(self)),
            final(self).live==old(self).live,final(self).staged==old(self).staged,
            final(self).published@==old(self).published@+1,final(self).consumed@==old(self).consumed@,
            final(self).merged@==old(self).merged@+if old(self).free>0 {1nat}else{0nat},
            given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,wake,true),
    {
        let ghost used=self.used();
        let wake=issue(&mut self.queue,&mut self.free,self.next,Ghost(self.live@@.dom()),
            self.published,Ghost(used),self.merged);
        self.published=Ghost(self.published@+1);
        self.merged=Ghost(if old(self).free>0 {self.merged@+1} else {self.merged@});
        wake
    }

    fn try_wait(&mut self)->(out:bool)
        requires old(self).inv(),
        ensures final(self).inv(),linked(old(self),final(self)),out==(old(self).free>0),
            final(self).queue@==old(self).queue@,final(self).published@==old(self).published@,
            final(self).consumed@==old(self).consumed@+if out {1nat}else{0nat},
    {
        let ghost used=self.used();
        let ok=consume_stored::<W>(&mut self.free,self.next,Ghost(self.queue@),Ghost(self.live@@.dom()),
            self.published,Ghost(used),self.merged);
        if ok {self.consumed=Ghost(self.consumed@+1);}
        ok
    }

    fn poll(&mut self,source:&mut Option<P>,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<Waiting<P>>>,
        observer:W)->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
        requires old(self).inv(),old(source).is_some(),
            pending_handle(&old(self).live@,h,*old(ticket),old(source).unwrap()),
            old(ticket).is_some() || old(self).free>0 || old(self).next<u128::MAX,
        ensures final(self).inv(),linked(old(self),final(self)),
            final(self).published@==old(self).published@,final(self).consumed@==old(self).consumed@,
            pending_handle(&final(self).live@,out.1@,*final(ticket),old(source).unwrap()),
            final(self).live@@.dom()==advance(old(self).live@@.dom(),*old(ticket),*final(ticket)),
            final(self).next==old(self).next+if old(ticket).is_none() && out.0.is_none() {1int}else{0int},
            final(self).staged@@.dom().len()==old(self).staged@@.dom().len()+if out.0.is_some() {1nat}else{0nat},
            old(ticket).is_none() ==> out.0.is_some()==(old(self).free>0),
            old(ticket).is_some() ==> out.0.is_some()==!old(self).queue@.contains_key(old(ticket).unwrap()),
            if let Some(d)=out.0 {
                &&& final(self).armed(&d) && d.pool==*old(source) && out.2==Some(observer)
                &&& final(source).is_none() && final(ticket).is_none() && final(self).queue@==old(self).queue@
            } else {
                &&& *final(source)==*old(source) && final(ticket).is_some()
                &&& final(self).queue@==old(self).queue@.insert(final(ticket).unwrap(),observer)
                &&& out.2==if old(ticket).is_some() {Some(old(self).queue@[old(ticket).unwrap()])} else {None}
                &&& *final(ticket)==if old(ticket).is_some() {*old(ticket)}else{Some(old(self).next)}
            },
    {
        proof {
            if let Some(t)=&h {t.agree(self.live.borrow());}
            assert(!self.live@@.contains_key(self.next));
        }
        let ghost used=self.used();
        let (ready,wake)=wait_signal(&mut self.queue,&mut self.next,ticket,&mut self.free,observer,
            Ghost(self.live@@.dom()),self.published,Ghost(used),self.merged);
        let tracked active=move_waiter(self.live.borrow_mut(),h,*old(ticket),*ticket,old(source).unwrap());
        let pool=stage_lease(source,ready);
        if ready {
            let tracked token=charge(self.staged.borrow_mut(),self.issued@,pool.unwrap());
            self.issued=Ghost(self.issued@+1);
            (Some(Staged{pool,grant:Tracked(token)}),Tracked(active),wake)
        } else {(None,Tracked(active),wake)}
    }
}
}

verus! {
impl<P,W> Signals<P,W> {
    fn cancel(&mut self,id:u128,Tracked(h):Tracked<Waiting<P>>)->(out:(Option<W>,Option<(u128,W)>))
        requires old(self).inv(),h.id()==old(self).live@.id(),h.key()==id,
        ensures final(self).inv(),linked(old(self),final(self)),
            final(self).published@==old(self).published@,final(self).consumed@==old(self).consumed@,
            final(self).live@@==old(self).live@@.remove(id),
            final(self).merged@==old(self).merged@+if out.0.is_none() && old(self).free>0 {1nat}else{0nat},
            out.0.is_some()==old(self).queue@.contains_key(id),
            if out.0.is_some() {
                final(self).queue@==old(self).queue@.remove(id) && out.1.is_none() && out.0==Some(old(self).queue@[id])
            } else {
                given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.1,true)
            },
    {
        proof {h.agree(self.live.borrow());}
        let mut ticket=Some(id);
        let ghost used=self.used();
        let out=withdraw_signal(&mut self.queue,&mut ticket,&mut self.free,self.next,
            Ghost(self.live@@.dom()),self.published,Ghost(used),self.merged);
        proof {self.live.borrow_mut().delete_points_to(h);}
        self.merged=Ghost(if out.0.is_none() && old(self).free>0 {self.merged@+1}else{self.merged@});
        out
    }

    fn resolve(&mut self,mut d:Staged<P>,ok:bool)->(out:(P,Option<(u128,W)>))
        requires old(self).inv(),old(self).armed(&d),
        ensures final(self).inv(),linked(old(self),final(self)),Some(out.0)==d.pool,
            final(self).published@==old(self).published@,
            final(self).consumed@==old(self).consumed@+if ok {1nat}else{0nat},
            final(self).merged@==old(self).merged@+if !ok && old(self).free>0 {1nat}else{0nat},
            final(self).live==old(self).live,
            final(self).staged@@==old(self).staged@@.remove(d.grant@.key()),
            if ok {out.1.is_none() && final(self).queue@==old(self).queue@ && final(self).free==old(self).free}
            else {given(old(self).queue@,old(self).free,final(self).queue@,final(self).free,out.1,true)},
    {
        let ghost used=self.used();
        proof {
            d.grant.borrow().agree(self.staged.borrow());
            assert(self.staged@@.dom().len()>0);
            self.staged.borrow_mut().delete_points_to(d.grant.get());
        }
        if ok {
            self.consumed=Ghost(self.consumed@+1);
            (commit_lease(&mut d.pool),None)
        } else {
            let wake=issue(&mut self.queue,&mut self.free,self.next,Ghost(self.live@@.dom()),
                self.published,Ghost(used),self.merged);
            self.merged=Ghost(if old(self).free>0 {self.merged@+1} else {self.merged@});
            (d.pool.unwrap(),wake)
        }
    }

    proof fn settled(&self)
        requires self.inv(),self.live@@.is_empty(),self.staged@@.is_empty(),
        ensures self.queue@.is_empty(),self.free<=1,
            self.published@==self.consumed@+self.merged@+self.free,
    {
        assert(self.queue@.dom() =~= Set::empty());
    }
}
}

verus! {
// A second publication races observer disposal. If disposal unwinds,
// both the new signal and the original grant select independent
// waiters. The queue may contain an arbitrary suffix of later tickets.
fn racing_rollback<P,W>(s:&mut Signals<P,W>,d:Staged<P>,publish_first:bool)
    ->(out:((u128,W),(u128,W),P))
    requires old(s).inv(),old(s).armed(&d),old(s).queue@.dom().len()>=2,
    ensures final(s).inv(),linked(old(s),final(s)),
        final(s).published@==old(s).published@+1,final(s).merged==old(s).merged,
        final(s).consumed==old(s).consumed,final(s).live==old(s).live,
        final(s).staged@@==old(s).staged@@.remove(d.grant@.key()),
        final(s).free==0,Some(out.2)==d.pool,
        out.0.0<out.1.0,
        old(s).queue@.contains_pair(out.0.0,out.0.1),
        old(s).queue@.contains_pair(out.1.0,out.1.1),
        final(s).queue@==old(s).queue@.remove(out.0.0).remove(out.1.0),
        forall|k:u128| #[trigger] final(s).queue@.contains_key(k) ==> out.1.0<k,
{
    let (first,second,owner)=if publish_first {
        let first=s.set().unwrap();
        assert(s.queue@.dom() =~= old(s).queue@.dom().remove(first.0));
        assert(s.queue@.dom().len()>=1);
        let (owner,second)=s.resolve(d,false);
        (first,second.unwrap(),owner)
    } else {
        let (owner,first)=s.resolve(d,false);
        let first=first.unwrap();
        assert(s.queue@.dom() =~= old(s).queue@.dom().remove(first.0));
        assert(s.queue@.dom().len()>=1);
        (first,s.set().unwrap(),owner)
    };
    assert(s.live@@.contains_key(second.0));
    (first,second,owner)
}
}
