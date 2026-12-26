
// A weak registration remembers its strong map's identity. Holding a
// stale numerical count, or a weak from a different allocation, never
// authorizes minting an unrelated handle.
verus! {
tracked struct WeakGrant {
    ghost strong:vstd::resource::Loc,
    tracked token:Handle,
}

// Consider one weak-CAS attempt. On failure, rely only on the unchanged
// modification history, never on the failure's returned count.
fn acquire_ref(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<Handle>>)
    requires old(s).valid(cell),seen<usize::MAX,
    ensures final(s).valid(cell),final(s).auth.id()==old(s).auth.id(),
        match out {
            None=>final(s).auth@==old(s).auth@ && final(s).pt==old(s).pt,
            Some(grant)=>seen==old(s).size() && seen>0 && grant@.id()==old(s).auth.id()
                && !old(s).auth@.dom().contains(grant@.key())
                && final(s).auth@==old(s).auth@.insert(grant@.key(),())
                && final(s).size()==old(s).size()+1,
        },
{
    if seen==0 && !cfg!(upgrade_zero_control) {return None;}
    let ghost start=view@;
    let ghost prior=s.pt;
    let (result,acq,op)=cell.compare_exchange_weak(seen,seen+1,Ordering::Acquire,Ordering::Relaxed,
        Tracked(view),Tracked(rel),Tracked(&mut s.pt));
    if result.is_err() {return None;}
    let ghost c=Rmw{before:prior,after:s.pt,previous:seen,next:(seen+1) as usize,
        start,end:view@,release:rel@,acquire:acq@@,op:op@,order:Ordering::Acquire};
    let ghost key=s.fresh;
    proof {
        extend(c,s.base,s.base+s.cuts.len(),s.size() as usize);
        assert(seen>0);
        assert(s.size()==seen);
        record(s.cuts,c,s.base);
        s.cuts=s.cuts.push(c);
        assert(!s.auth@.dom().contains(key));
    }
    let tracked fresh=s.auth.insert(key,());
    proof {
        s.fresh=key+1;
        assert(s.auth@.dom() =~= old(s).auth@.dom().insert(key));
        assert forall|k:nat| #[trigger] s.auth@.dom().contains(k) implies k<s.fresh by {
            if k!=key {assert(old(s).auth@.dom().contains(k));}
        }
    }
    Some(Tracked(fresh))
}

fn downgrade_once(weak:&PAtomicWeakUsize,Tracked(s):Tracked<&Owners>,Tracked(owner):Tracked<&Handle>,
        Tracked(w):Tracked<&mut Owners>,Tracked(implicit):Tracked<&Handle>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<WeakGrant>>)
    requires owner.id()==s.auth.id(),old(w).valid(weak),old(w).auth.id()==implicit.id(),
        seen<usize::MAX,
    ensures final(w).valid(weak),final(w).auth.id()==old(w).auth.id(),
        match out {
            Some(g)=>final(w).size()==old(w).size()+1 && g@.strong==s.auth.id()
                && g@.token.id()==final(w).auth.id() && g@.token.key()!=implicit.key(),
            None=>final(w).auth@==old(w).auth@ && final(w).pt==old(w).pt,
        },
{
    proof {implicit.agree(&w.auth);owner.agree(&s.auth);}
    match acquire_ref(weak,Tracked(w),Tracked(view),Tracked(rel),seen) {
        Some(grant)=>{let Tracked(token)=grant;Some(Tracked(WeakGrant{strong:s.auth.id(),token}))},
        None=>None,
    }
}

fn upgrade_once(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(h):Tracked<&WeakGrant>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,seen:usize)
        ->(out:Option<Tracked<Handle>>)
    requires old(s).valid(cell),old(s).auth.id()==h.strong,seen<usize::MAX,
    ensures final(s).valid(cell),final(s).auth.id()==old(s).auth.id(),
        match out {
            None=>final(s).auth@==old(s).auth@ && final(s).pt==old(s).pt,
            Some(grant)=>seen==old(s).size() && seen>0 && grant@.id()==h.strong
                && !old(s).auth@.dom().contains(grant@.key())
                && final(s).size()==old(s).size()+1,
        },
{
    acquire_ref(cell,Tracked(s),Tracked(view),Tracked(rel),seen)
}

// A surviving weak observer may have sampled one before losing the
// race. Retrying with the old positive number cannot restore a right.
fn after_last(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(last):Tracked<Handle>,
        Tracked(weak):Tracked<&WeakGrant>,Tracked(owner):Tracked<&mut ViewSeen>,
        Tracked(observer):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>)
    requires old(s).valid(cell),old(s).size()==1,old(s).auth.id()==last.id(),last.id()==weak.strong,
    ensures final(s).valid(cell),final(s).size()==0,final(s).auth.id()==old(s).auth.id(),
{
    let done=drop_ref(cell,Tracked(s),Tracked(last),Tracked(owner),Tracked(rel));
    assert(done.is_some());
    let retry=upgrade_once(cell,Tracked(s),Tracked(weak),Tracked(observer),Tracked(rel),1);
    assert(retry.is_none());
}
}

verus! {
// The worker and join hold different keys for the same body. A
// registration attempt may fail spuriously and issue no weak grant.
pub(super) struct Registry<F> {
    body:vstd::simple_pptr::PPtr<Option<F>>,
    cell:PAtomicWeakUsize,
    strong:Tracked<Owners>,
    first:Tracked<Handle>,
    worker:Tracked<Handle>,
    escaped:Option<Tracked<Handle>>,
    owner:Tracked<ViewSeen>,
    weak:PAtomicWeakUsize,
    weak_count:Tracked<Owners>,
    implicit:Tracked<Handle>,
    observer:Tracked<ViewSeen>,
    observer_ref:Option<Tracked<WeakGrant>>,
}
impl<F> Registry<F> {
    pub(super) closed spec fn valid(self,p:super::Payload<F>)->bool {
        &&& self.body==p.body
        &&& self.strong@.valid(&self.cell) && self.strong@.size()==if self.escaped.is_some() {3nat} else {2nat}
        &&& self.escaped.is_some() ==> self.escaped.unwrap()@.id()==self.strong@.auth.id()
            && self.escaped.unwrap()@.key()!=self.worker@.key()
            && self.escaped.unwrap()@.key()!=self.first@.key()
        &&& self.first@.id()==self.strong@.auth.id()
        &&& self.worker@.id()==self.strong@.auth.id() && self.worker@.key()!=self.first@.key()
        &&& self.weak_count@.valid(&self.weak)
        &&& self.implicit@.id()==self.weak_count@.auth.id()
        &&& match self.observer_ref {
            Some(g)=>self.weak_count@.size()==2 && g@.strong==self.strong@.auth.id()
                && g@.token.id()==self.weak_count@.auth.id() && g@.token.key()!=self.implicit@.key(),
            None=>self.weak_count@.size()==1,
        }
    }
}
pub(super) fn bind<F>(p:&super::Payload<F>,embedded:bool)->(r:Registry<F>)
    requires p.live(),
    ensures r.valid(*p),
{
    let (cell,Tracked(mut strong),first,Tracked(mut owner))=create_ref();
    let (weak,Tracked(mut weak_count),implicit,observer)=create_ref();
    let tracked rel=ReleaseViewSeen::new();
    let worker=clone_ref(&cell,Tracked(&mut strong),Tracked(first.borrow()),Tracked(&mut owner),Tracked(rel));
    let observer_ref=downgrade_once(&weak,Tracked(&strong),Tracked(first.borrow()),
        Tracked(&mut weak_count),Tracked(implicit.borrow()),Tracked(&mut owner),Tracked(rel),1);
    let escaped=if embedded {
        proof {first.borrow().agree(&strong.auth);}
        Some(clone_ref(&cell,Tracked(&mut strong),Tracked(worker.borrow()),Tracked(&mut owner),Tracked(rel)))
    } else {None};
    Registry{body:p.body,cell,strong:Tracked(strong),first,worker,escaped,owner:Tracked(owner),weak,
        weak_count:Tracked(weak_count),implicit,observer,observer_ref}
}

pub(super) proof fn same_storage<F>(r:Registry<F>,before:super::Payload<F>,after:super::Payload<F>)
    requires r.valid(before),before.body==after.body,
    ensures r.valid(after),
{}

// Retain a proof receipt only. The task address cannot be dereferenced
// after consuming its permission. Both count histories are terminal.
pub(super) struct Disposal<F> {
    pub(super) address:vstd::simple_pptr::PPtr<Option<F>>,
    pub(super) strong:CountHistory,
    pub(super) weak:CountHistory,
}
impl<F> Disposal<F> {
    pub(super) open spec fn closed(self)->bool {
        &&& counted(self.strong) && counted(self.weak)
        &&& forall|c:Rmw<usize>|valid(c) && #[trigger] count_step(c) ==>
            !adjacent(self.strong.cuts[self.strong.last],c)
            && !adjacent(self.weak.cuts[self.weak.last],c)
    }
}

// After retirement an abort observer can race the last of the
// worker, join, and optional escaped embedded wake.
// The implicit weak stays live until the last strong releases.
pub(super) fn observer_lifetime<F>(r:Registry<F>,payload:super::Payload<F>,early:bool,worker_first:bool,copies:usize)->(out:(bool,Ghost<Disposal<F>>))
    requires r.valid(payload),payload.owns(),payload.perm@.value().is_none(),copies<usize::MAX,
    ensures out.0 ==> early,out.1@.address==payload.body,out.1@.closed(),
{
    let Registry{body:_,cell,strong:Tracked(mut strong),first,worker,escaped,owner:Tracked(mut owner),
        weak,weak_count:Tracked(mut weak_count),implicit,observer:Tracked(mut observer),observer_ref}=r;
    let tracked rel=ReleaseViewSeen::new();
    let (lead,other)=if worker_first {(worker,first)} else {(first,worker)};
    let completed=drop_ref(&cell,Tracked(&mut strong),lead,Tracked(&mut owner),Tracked(rel));
    let first=if let Some(wake)=escaped {
        let paired=drop_ref(&cell,Tracked(&mut strong),other,Tracked(&mut owner),Tracked(rel));
        assert(paired.is_none() && strong.size()==1);
        clone_fanout(&cell,Tracked(&mut strong),wake,Tracked(&mut owner),copies)
    } else {other};
    assert(completed.is_none() && strong.size()==1);
    let mut won=false;
    if let Some(grant)=observer_ref {
        let active=if early {
            upgrade_once(&cell,Tracked(&mut strong),Tracked(grant.borrow()),
                Tracked(&mut observer),Tracked(rel),1)
        } else {None};
        let released=drop_ref(&cell,Tracked(&mut strong),first,Tracked(&mut owner),Tracked(rel));
        let last=if let Some(extra)=active {
            won=true;
            assert(released.is_none());
            drop_ref(&cell,Tracked(&mut strong),extra,Tracked(&mut observer),Tracked(rel))
        } else {released};
        assert(last.is_some() && strong.size()==0);
        let Tracked(mut fence)=last.unwrap();
        let anchor=drop_ref(&weak,Tracked(&mut weak_count),implicit,Tracked(&mut fence),Tracked(rel));
        assert(anchor.is_none() && weak_count.size()==1);
        let stale=upgrade_once(&cell,Tracked(&mut strong),Tracked(grant.borrow()),
            Tracked(&mut observer),Tracked(rel),1);
        assert(stale.is_none());
        if !cfg!(leak_observer_control) {
            let Tracked(h)=grant;
            let done=drop_ref(&weak,Tracked(&mut weak_count),Tracked(h.token),Tracked(&mut observer),Tracked(rel));
            assert(done.is_some());
        }
    } else {
        let last=drop_ref(&cell,Tracked(&mut strong),first,Tracked(&mut owner),Tracked(rel));
        let Tracked(mut fence)=last.unwrap();
        let done=drop_ref(&weak,Tracked(&mut weak_count),implicit,Tracked(&mut fence),Tracked(rel));
        assert(done.is_some());
    }
    assert(strong.size()==0 && weak_count.size()==0);
    let ghost disposed=Disposal{address:payload.body,
        strong:CountHistory{cuts:strong.cuts,last:strong.cuts.len()-1},
        weak:CountHistory{cuts:weak_count.cuts,last:weak_count.cuts.len()-1}};
    proof {
        super::terminal_count(disposed.strong);
        super::terminal_count(disposed.weak);
    }
    payload.reclaim();
    (won,Ghost(disposed))
}
}
