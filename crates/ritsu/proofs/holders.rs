// Executable client that derives all live and held counts from concrete
// handles. These two registries are verification witnesses, not allocations
// in the runtime. No integer specifying the number of owners is supplied.
include!("lease.rs");

verus! {
struct Holders<P,W> {
    pending:BTreeMap<u128,W>,
    futures:BTreeMap<u128,P>,
    owned:BTreeMap<u128,P>,
    free:usize,
    next:u128,
    cap:usize,
}

impl<P,W> Holders<P,W> {
    spec fn valid(self)->bool {
        &&& btree_map_wf(&self.pending)
        &&& btree_map_wf(&self.futures)
        &&& btree_map_wf(&self.owned)
        &&& balanced(self.pending@,self.futures@.dom(),self.next,self.free,self.owned@.dom().len(),self.cap)
    }

    fn new(cap:usize)->(s:Self)
        ensures s.valid(),s.free==cap,s.cap==cap,s.next==0,
            s.owned@.is_empty(),s.futures@.is_empty(),s.pending@.is_empty(),
    {
        let s=Self{pending:BTreeMap::new(),futures:BTreeMap::new(),owned:BTreeMap::new(),
            next:0,free:cap,cap};
        proof {initial(s.pending@,cap);}
        s
    }

    // An Ok argument starts a fresh acquisition. Err resumes the owner
    // of a concrete future ticket. A ready result claims a fresh holder
    // slot before any potentially unwinding observer disposal.
    fn poll(&mut self,request:Result<P,u128>,owner:u128,wake:W)
        ->(out:(Option<u128>,Option<W>))
        requires old(self).valid(),old(self).next<u128::MAX || request.is_err() || old(self).free>0,
            !old(self).owned@.contains_key(owner),
            if let Err(id)=request {old(self).futures@.contains_key(id)} else {true},
        ensures final(self).valid(),final(self).cap==old(self).cap,
            ({
                let source=match request {Ok(p)=>p,Err(id)=>old(self).futures@[id]};
                let rest=match request {Ok(_)=>old(self).futures@,Err(id)=>old(self).futures@.remove(id)};
                match out.0 {
                    Some(id)=>final(self).futures@==rest.insert(id,source)
                        && final(self).owned@==old(self).owned@ && !rest.contains_key(id),
                    None=>final(self).futures@==rest && final(self).owned@==old(self).owned@.insert(owner,source)
                        && out.1==Some(wake),
                }
            }),
            final(self).next==old(self).next+if request.is_ok() && out.0.is_some() {1int}else{0int},
            if let Some(id)=out.0 {
                id==match request {Ok(_)=>old(self).next,Err(k)=>k}
                    && final(self).pending@==old(self).pending@.insert(id,wake)
                    && out.1==if request.is_err() {Some(old(self).pending@[id])} else {None}
            } else {final(self).pending@==old(self).pending@},
            out.0.is_none()==match request {
                Ok(_)=>old(self).free>0,Err(id)=>!old(self).pending@.contains_key(id)
            },
    {
        let ghost live=self.futures@.dom();
        let ghost held=self.owned@.dom().len();
        let (mut ticket,mut source)=match request {
            Ok(p)=>(None,Some(p)),
            Err(id)=>(Some(id),withdraw(&mut self.futures,id)),
        };
        let prior=ticket;
        let (lease,retired)=acquire_lease(&mut self.pending,&mut self.next,&mut ticket,
            &mut self.free,wake,&mut source,Ghost(live),Ghost(held),self.cap);
        proof {
            assert(self.futures@.dom() =~= advance(live,prior,None));
        }
        if let Some(permit)=lease {
            let displaced=self.owned.insert(owner,permit);
            assert(displaced.is_none());
            assert(self.owned@.dom() =~= old(self).owned@.dom().insert(owner));
        } else {
            let id=ticket.unwrap();
            assert(!self.futures@.contains_key(id));
            let displaced=self.futures.insert(id,source.unwrap());
            assert(displaced.is_none());
            assert(self.futures@.dom() =~= advance(live,prior,ticket));
        }
        (ticket,retired)
    }

    fn cancel(&mut self,id:u128)->(out:(P,Option<W>,Option<(u128,W)>))
        requires old(self).valid(),old(self).futures@.contains_key(id),
        ensures final(self).valid(),final(self).cap==old(self).cap,
            final(self).owned@==old(self).owned@,
            final(self).futures@==old(self).futures@.remove(id),
            !final(self).futures@.contains_key(id),out.0==old(self).futures@[id],
            out.1.is_some()==old(self).pending@.contains_key(id),
            if out.1.is_some() {
                out.2.is_none() && out.1==Some(old(self).pending@[id])
                    && final(self).pending@==old(self).pending@.remove(id)
            } else {given(old(self).pending@,old(self).free,final(self).pending@,final(self).free,out.2,false)},
    {
        let mut ticket=Some(id);
        let (retired,wake)=drop_credit(&mut self.pending,&mut ticket,&mut self.free,self.next,self.cap,
            Ghost(self.futures@.dom()),Ghost(self.owned@.dom().len()));
        let source=withdraw(&mut self.futures,id).unwrap();
        assert(self.futures@.dom() =~= old(self).futures@.dom().remove(id));
        (source,retired,wake)
    }

    // Both delivery rollback and normal guard destruction withdraw the
    // one owning slot. A second release cannot satisfy this precondition.
    fn release(&mut self,owner:u128)->(out:(P,Option<(u128,W)>))
        requires old(self).valid(),old(self).owned@.contains_key(owner),
        ensures final(self).valid(),final(self).cap==old(self).cap,
            final(self).next==old(self).next,
            final(self).owned@==old(self).owned@.remove(owner),
            !final(self).owned@.contains_key(owner),out.0==old(self).owned@[owner],
            final(self).futures@==old(self).futures@,
            given(old(self).pending@,old(self).free,final(self).pending@,final(self).free,out.1,false),
    {
        let ghost held=self.owned@.dom().len();
        let permit=withdraw(&mut self.owned,owner).unwrap();
        assert(self.owned@.dom() =~= old(self).owned@.dom().remove(owner));
        release_lease(&mut self.pending,&mut self.free,self.next,self.cap,permit,
            Ghost(self.futures@.dom()),Ghost(held))
    }

    proof fn drained(self)
        requires self.valid(),self.owned@.is_empty(),self.futures@.is_empty(),
        ensures self.free==self.cap,self.pending@.is_empty(),
    {
        assert(self.pending@.dom() =~= Set::<u128>::empty());
    }
}
}

verus! {
impl<P,W> Holders<P,W> {
    fn try_acquire(&mut self,owner:u128,source:&mut Option<P>)->(ok:bool)
        requires old(self).valid(),old(source).is_some(),!old(self).owned@.contains_key(owner),
        ensures final(self).valid(),final(self).cap==old(self).cap,
            final(self).pending@==old(self).pending@,final(self).futures@==old(self).futures@,
            final(self).next==old(self).next,
            final(self).free+(if ok {1int}else{0int})==old(self).free,
            ok==(old(self).free>0),
            if ok {final(source).is_none() && final(self).owned@==old(self).owned@.insert(owner,old(source).unwrap())}
            else {*final(source)==*old(source) && final(self).owned@==old(self).owned@},
    {
        let ok=take_signal(&mut self.free);
        if ok {
            let permit=commit_lease(source);
            let previous=self.owned.insert(owner,permit);
            assert(previous.is_none());
            assert(self.owned@.dom() =~= old(self).owned@.dom().insert(owner));
        }
        ok
    }

    // A shutdown client that drops every outstanding handle terminates
    // under normal destructor and callback completion. Releasing owners
    // first can leave grants in flight. Cancellation must account for them.
    fn retire(&mut self)
        requires old(self).valid(),
        ensures final(self).valid(),final(self).cap==old(self).cap,
            final(self).owned@.is_empty(),final(self).futures@.is_empty(),
            final(self).pending@.is_empty(),final(self).free==old(self).cap,
    {
        loop
            invariant self.valid(),self.cap==old(self).cap,
            decreases self.owned@.dom().len()+self.futures@.dom().len(),
        {
            if let Some(id)=first(&self.owned) {
                let ghost before=self.owned@;
                let _=self.release(id);
                assert(self.owned@.dom() =~= before.dom().remove(id));
            } else if let Some(id)=first(&self.futures) {
                let ghost before=self.futures@;
                let _=self.cancel(id);
                assert(self.futures@.dom() =~= before.dom().remove(id));
            } else {
                proof {self.drained();}
                return;
            }
        }
    }
}
}

verus! {
// A selected acquisition has already left the queue. Retiring its
// observer can unwind before commit_lease. The armed guard returns
// the credit through the same release path as an exposed permit.
fn unwind_selected<W,P>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    free:&mut usize,wake:W,source:&mut Option<P>,Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>,cap:usize)->(out:(P,Option<(u128,W)>))
    requires btree_map_wf(old(q)),old(source).is_some(),
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),
        !old(q)@.contains_key(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),final(source).is_none(),
        Some(out.0)==*old(source),*final(next)==*old(next),
        balanced(final(q)@,live.remove(old(ticket).unwrap()),*final(next),*final(free),held,cap),
        given(old(q)@,*old(free),final(q)@,*final(free),out.1,false),
{
    let id=ticket.unwrap();
    let (ready,_)=attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap);
    let delivery=stage_lease(source,ready);
    assert(advance(live,Some(id),None)==live.remove(id));
    release_lease(q,free,*next,cap,delivery.unwrap(),Ghost(live.remove(id)),Ghost(held+1))
}

fn linear_release<P>(pool:P)->(out:P)
    ensures out==pool,
{
    let (handle,Tracked(right))=vstd::simple_pptr::PPtr::new(pool);
    let mut holders=Holders::<_,u128>::new(1);
    let (ticket,_)=holders.poll(Ok(handle),0,1);
    assert(ticket.is_none());
    let (released,_)=holders.release(0);
    holders.retire();
    assert(holders.free==1);
    released.into_inner(Tracked(right))
}
}
