// Independent clients retain their own handles between calls. Tickets
// authorize cancellation or polling, while only a guard can return data.
include!("mutex.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::simple_pptr::PointsTo;

verus! {
type WaitToken=GhostPointsTo<u128,()>;
type Lease=GhostPointsTo<(),()>;

struct Protected<T,W> {
    value:Option<PPtr<T>>,
    queue:BTreeMap<u128,W>,
    reserved:bool,
    next:u128,
    live:Tracked<GhostMapAuth<u128,()>>,
    lease:Tracked<GhostMapAuth<(),()>>,
    owner:Tracked<Option<PointsTo<T>>>,
}

struct Held<T> {
    value:Option<PPtr<T>>,
    lease:Tracked<Lease>,
    owner:Tracked<PointsTo<T>>,
}

spec fn paired<T>(value:Option<PPtr<T>>,owner:Option<PointsTo<T>>)->bool {
    match owner {
        None=>value.is_none(),
        Some(p)=>value==Some(p.pptr()) && p.is_init(),
    }
}
spec fn same_mutex<T,W>(a:&Protected<T,W>,b:&Protected<T,W>)->bool {
    a.live@.id()==b.live@.id() && a.lease@.id()==b.lease@.id()
}
spec fn ticket_owner(m:&GhostMapAuth<u128,()>,ticket:Option<u128>,h:Option<WaitToken>)->bool {
    match h {
        Some(t)=>t.id()==m.id() && ticket==Some(t.key()),
        None=>ticket.is_none(),
    }
}

// Consume the poll right. Only a pending poll returns one; a ready poll
// transfers the lease to Held. None is the explicit cancellation cut.
struct LockCall { ticket:Option<u128>, right:Tracked<Option<WaitToken>> }
fn lock_cut<T,W>(m:&mut Protected<T,W>,call:LockCall,wake:Option<W>)
    ->(out:Result<Option<Held<T>>,LockCall>)
    requires old(m).inv(),ticket_owner(&old(m).live@,call.ticket,call.right@),
        wake.is_some() && call.ticket.is_none() ==> old(m).next<u128::MAX ||
            (old(m).value.is_some() && !old(m).reserved),
    ensures final(m).inv(),same_mutex(old(m),final(m)),
        match out {
            Err(next)=>wake.is_some() && next.ticket.is_some()
                && ticket_owner(&final(m).live@,next.ticket,next.right@)
                && (call.ticket.is_some() ==> call.ticket==next.ticket),
            Ok(result)=>result.is_some()==wake.is_some()
                && (result.is_some() ==> result.unwrap().belongs(final(m)))
                && final(m).live@@.dom()==rights(old(m).live@@.dom(),call.ticket,None),
        },
{
    let LockCall{mut ticket,right:Tracked(right)}=call;
    if let Some(w)=wake {
        let (guard,right,_)=m.poll(&mut ticket,Tracked(right),w);
        if guard.is_some() {Ok(guard)} else {Err(LockCall{ticket,right})}
    } else {
        if let Some(k)=ticket {
            let tracked token=right.tracked_unwrap();
            m.cancel(k,Tracked(token));
        }
        Ok(None)
    }
}

impl<T> Held<T> {
    spec fn belongs<W>(&self,m:&Protected<T,W>)->bool {
        self.lease@.id()==m.lease@.id() && paired(self.value,Some(self.owner@))
    }

    fn view(&self)->(out:&T)
        requires paired(self.value,Some(self.owner@)),
        ensures *out==self.owner@.value(),
    {
        let p=*view_slot(&self.value);
        p.borrow(Tracked(self.owner.borrow()))
    }

    fn edit(&mut self)->(out:&mut T)
        requires paired(old(self).value,Some(old(self).owner@)),
        ensures paired(final(self).value,Some(final(self).owner@)),
            final(self).lease==old(self).lease,
            *out==old(self).owner@.value(),*final(out)==final(self).owner@.value(),
    {
        let p=*edit_slot(&mut self.value);
        p.borrow_mut(Tracked(self.owner.borrow_mut()))
    }

    fn replace(&mut self,new:T)->(out:T)
        requires paired(old(self).value,Some(old(self).owner@)),
        ensures paired(final(self).value,Some(final(self).owner@)),final(self).lease@==old(self).lease@,
            final(self).owner@.value()==new,out==old(self).owner@.value(),
    {
        exchange_value(self.edit(),new)
    }
}

proof fn update_ticket(tracked m:&mut GhostMapAuth<u128,()>,tracked h:Option<WaitToken>,
    prior:Option<u128>,now:Option<u128>)->(tracked out:Option<WaitToken>)
    requires ticket_owner(old(m),prior,h),
        now.is_some() && prior.is_some() ==> now==prior,
        now.is_some() && prior.is_none() ==> !old(m)@.contains_key(now.unwrap()),
    ensures ticket_owner(final(m),now,out),final(m).id()==old(m).id(),
        final(m)@.dom()==rights(old(m)@.dom(),prior,now),
{
    let tracked out=if let Some(token)=h {
        token.agree(m);
        if now.is_some() {Some(token)} else {m.delete_points_to(token);None}
    } else if let Some(k)=now {
        Some(m.insert(k,()))
    } else {None};
    assert(m@.dom() =~= rights(old(m)@.dom(),prior,now));
    out
}

fn transfer_guard<T>(value:Option<PPtr<T>>,Tracked(owner):Tracked<&mut Option<PointsTo<T>>>,
    Tracked(lease):Tracked<&mut GhostMapAuth<(),()>>)->(out:Option<Held<T>>)
    requires value.is_some() ==> paired(value,*old(owner)) && !old(lease)@.contains_key(()),
    ensures out.is_some()==value.is_some(),final(lease).id()==old(lease).id(),
        if let Some(g)=out {
            &&& g.value==value && paired(g.value,Some(g.owner@))
            &&& Some(g.owner@)==*old(owner) && final(owner).is_none()
            &&& g.lease@.id()==final(lease).id() && final(lease)@.contains_key(())
        } else {*final(owner)==*old(owner) && *final(lease)==*old(lease)},
{
    if value.is_some() {
        let tracked right=owner.tracked_take();
        let tracked token=lease.insert((),());
        Some(Held{value,lease:Tracked(token),owner:Tracked(right)})
    } else {None}
}

impl<T,W> Protected<T,W> {
    spec fn inv(&self)->bool {
        &&& btree_map_wf(&self.queue)
        &&& valid(self.queue@,self.live@@.dom(),self.next,self.value.is_some(),self.reserved)
        &&& paired(self.value,self.owner@)
        &&& self.lease@@.contains_key(())==self.value.is_none()
    }

    fn new(v:T)->(out:Self)
        ensures out.inv(),out.next==0,out.value.is_some(),out.owner@.unwrap().value()==v,out.live@@.is_empty(),
    {
        let (p,Tracked(owner))=PPtr::new(v);
        let tracked (live,_)=GhostMapAuth::new(Map::empty());
        let tracked (lease,_)=GhostMapAuth::new(Map::empty());
        let queue=BTreeMap::<u128,W>::new();
        proof {initial(queue@);}
        Self{value:Some(p),queue,reserved:false,next:0,owner:Tracked(Some(owner)),
            live:Tracked(live),lease:Tracked(lease)}
    }

    fn try_lock(&mut self)->(out:Option<Held<T>>)
        requires old(self).inv(),
        ensures final(self).inv(),same_mutex(old(self),final(self)),
            final(self).queue@==old(self).queue@,final(self).live@==old(self).live@,final(self).next==old(self).next,
            out.is_some() ==> at_front(old(self).live@@.dom(),None),
            out.is_some() ==> final(self).value.is_none(),
            out.is_some()==(old(self).value.is_some() && !old(self).reserved),
            if let Some(g)=out {
                g.belongs(final(self)) && Some(g.owner@)==old(self).owner@
            } else {final(self).owner@==old(self).owner@},
    {
        let value=try_acquire::<PPtr<T>,W>(&mut self.value,self.reserved,self.next,Ghost(self.queue@),Ghost(self.live@@.dom()));
        transfer_guard(value,Tracked(self.owner.borrow_mut()),Tracked(self.lease.borrow_mut()))
    }

    fn poll(&mut self,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<WaitToken>>,wake:W)
        ->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
        requires old(self).inv(),ticket_owner(&old(self).live@,*old(ticket),h),
            old(ticket).is_some() || old(self).next<u128::MAX ||
                (old(self).value.is_some() && !old(self).reserved),
        ensures final(self).inv(),same_mutex(old(self),final(self)),
            old(self).next<=final(self).next,
            out.0.is_some() ==> final(self).owner@.is_none(),
            ticket_owner(&final(self).live@,*final(ticket),out.1@),
            final(self).live@@.dom()==rights(old(self).live@@.dom(),*old(ticket),*final(ticket)),
            out.0.is_some() ==> at_front(old(self).live@@.dom(),*old(ticket)),
            out.0.is_some()==final(ticket).is_none(),
            old(ticket).is_some() ==> out.0.is_some()==!old(self).queue@.contains_key(old(ticket).unwrap()),
            if let Some(g)=out.0 {
                &&& g.belongs(final(self)) && Some(g.owner@)==old(self).owner@
                &&& out.2==Some(wake) && final(self).queue@==old(self).queue@
            } else {
                &&& final(self).owner@==old(self).owner@
                &&& final(self).queue@==old(self).queue@.insert(final(ticket).unwrap(),wake)
                &&& if old(ticket).is_some() {
                    *final(ticket)==*old(ticket) && out.2==Some(old(self).queue@[old(ticket).unwrap()])
                } else {*final(ticket)==Some(old(self).next) && out.2.is_none()}
            },
    {
        proof {
            if let Some(t)=&h {t.agree(self.live.borrow());}
            assert(!self.live@@.contains_key(self.next));
        }
        let (value,old_wake)=observe(&mut self.value,&mut self.reserved,&mut self.queue,
            &mut self.next,ticket,wake,Ghost(self.live@@.dom()));
        let tracked token=update_ticket(self.live.borrow_mut(),h,*old(ticket),*ticket);
        let guard=transfer_guard(value,Tracked(self.owner.borrow_mut()),Tracked(self.lease.borrow_mut()));
        (guard,Tracked(token),old_wake)
    }
}
}

verus! {
impl<T,W> Protected<T,W> {
    fn cancel(&mut self,id:u128,Tracked(h):Tracked<WaitToken>)->(out:(Option<W>,Option<(u128,W)>))
        requires old(self).inv(),old(self).live@.id()==h.id(),id==h.key(),
        ensures final(self).inv(),same_mutex(old(self),final(self)),
            final(self).next==old(self).next,
            final(self).live@@==old(self).live@@.remove(id),old(self).live@@.contains_key(id),
            final(self).owner@==old(self).owner@,final(self).lease@==old(self).lease@,
            if old(self).queue@.contains_key(id) {
                &&& out.0==Some(old(self).queue@[id]) && out.1.is_none()
                &&& final(self).queue@==old(self).queue@.remove(id)
            } else {
                out.0.is_none() && selected(old(self).queue@,final(self).queue@,out.1)
            },
    {
        proof {h.agree(self.live.borrow());}
        let mut ticket=Some(id);
        let out=drop_future(&mut self.queue,&mut self.reserved,&mut ticket,self.value.is_some(),
            self.next,Ghost(self.live@@.dom()));
        proof {self.live.borrow_mut().delete_points_to(h);}
        out
    }

    // A guard implies the payload is absent, even when other futures
    // have polled, joined or cancelled since this guard was obtained.
    fn unlock(&mut self,mut guard:Held<T>)->(out:Option<(u128,W)>)
        requires old(self).inv(),guard.belongs(old(self)),
        ensures final(self).inv(),same_mutex(old(self),final(self)),
            final(self).live@==old(self).live@,old(self).owner@.is_none(),
            final(self).owner@==Some(guard.owner@),selected(old(self).queue@,final(self).queue@,out),
    {
        proof {guard.lease.borrow().agree(self.lease.borrow());}
        let out=return_owned_guard(&mut self.value,&mut guard.value,&mut self.queue,
            &mut self.reserved,self.next,Ghost(self.live@@.dom()));
        proof {
            self.lease.borrow_mut().delete_points_to(guard.lease.get());
            *self.owner.borrow_mut()=Some(guard.owner.get());
        }
        out
    }

    fn replace_exclusive(&mut self,new:T)->(out:T)
        requires old(self).inv(),old(self).live@@.is_empty(),!old(self).lease@@.contains_key(()),
        ensures final(self).inv(),same_mutex(old(self),final(self)),
            final(self).live==old(self).live,final(self).lease==old(self).lease,
            out==old(self).owner@.unwrap().value(),final(self).owner@.unwrap().value()==new,
    {
        let p=*edit_slot(&mut self.value);
        let tracked mut owner=self.owner.borrow_mut().tracked_take();
        let out=exchange_value(p.borrow_mut(Tracked(&mut owner)),new);
        proof {*self.owner.borrow_mut()=Some(owner);}
        out
    }

    fn into_inner(self)->(out:T)
        requires self.inv(),self.live@@.is_empty(),!self.lease@@.contains_key(()),
        ensures out==self.owner@.unwrap().value(),!self.reserved,self.queue@.is_empty(),
    {
        let tracked owner=self.owner.get().tracked_unwrap();
        take_slot(self.value).into_inner(Tracked(owner))
    }
}

proof fn unique_holder(tracked a:&mut Lease,tracked b:&Lease)
    requires old(a).id()==b.id(),
    ensures false,
{
    a.disjoint(b);
}
proof fn unique_pending(tracked a:&mut WaitToken,tracked b:&WaitToken)
    requires old(a).id()==b.id(),
    ensures old(a)@==final(a)@,old(a).id()==final(a).id(),old(a).key()!=b.key(),
{
    a.disjoint(b);
}
}

verus! {
// Mutations made through a guard and later through the exclusive
// lock reference affect the same payload across guard destruction.
fn exclusive_access<T>(a:T,b:T,c:T)->(out:(T,T,T))
    ensures out==(a,b,c),
{
    let mut m=Protected::<T,()>::new(a);
    assert(!m.reserved);
    let mut guard=m.try_lock().unwrap();
    let view=guard.view();
    assert(*view==a);
    let first=guard.replace(b);
    let _=m.unlock(guard);
    let second=m.replace_exclusive(c);
    (first,second,m.into_inner())
}
}

verus! {
// Retiring the replaced observer can synchronously cancel the
// selected predecessor. If retirement unwinds, the refreshing future
// now owns a reservation, which it must forward on cancellation.
fn retirement_race<T,W>(mut m:Protected<T,W>,head:u128,middle:u128,last:u128,
        Tracked(first):Tracked<WaitToken>,Tracked(second):Tracked<WaitToken>,
        Tracked(third):Tracked<WaitToken>,fresh:W,recheck:W)
    ->(out:(W,W,W,W,T))
    requires m.inv(),middle<last,head<middle,
        m.queue@.dom()==set![middle,last],
        first.id()==m.live@.id(),first.key()==head,
        second.id()==m.live@.id(),second.key()==middle,
        third.id()==m.live@.id(),third.key()==last,
    ensures out==(m.queue@[middle],fresh,m.queue@[last],recheck,m.owner@.unwrap().value()),
{
    proof {
        first.agree(m.live.borrow());
        selected_owner(m.queue@,m.live@@.dom(),m.next,m.value.is_some(),m.reserved,head);
    }
    let mut id=Some(middle);
    let (guard,Tracked(token),retired)=m.poll(&mut id,Tracked(Some(second)),fresh);
    assert(guard.is_none() && id==Some(middle));
    let (old,selected)=m.cancel(head,Tracked(first));
    assert(old.is_none() && selected.is_some());
    assert(selected.unwrap().0==middle);
    assert(m.queue@.dom() =~= set![last]);
    assert(!m.queue@.contains_key(middle) && m.queue@.contains_key(last));
    let (old,forward)=m.cancel(middle,Tracked(token.tracked_unwrap()));
    assert(old.is_none() && forward.is_some());
    assert(forward.unwrap().0==last);
    let mut tail=Some(last);
    let (guard,_,unused)=m.poll(&mut tail,Tracked(Some(third)),recheck);
    assert(m.live@@.dom() =~= Set::empty());
    let notice=m.unlock(guard.unwrap());
    assert(notice.is_none());
    (retired.unwrap(),selected.unwrap().1,forward.unwrap().1,unused.unwrap(),m.into_inner())
}
}

verus! {
// The runtime instantiates the slot bodies with Box<T>. Moving the box in
// and out of the slot preserves the value, including a write through it.
fn boxed_payload<T>(a:T,b:T)->(out:(T,T))
    ensures out==(a,b),
{
    let mut slot=Some(Box::new(a));
    let mut guard=take_unreserved(&mut slot,false);
    assert(slot.is_none());
    let old={
        let place:&mut Box<T>=edit_slot(&mut guard);
        exchange_value(&mut **place,b)
    };
    restore_guard(&mut slot,&mut guard);
    assert(guard.is_none());
    (old,*take_slot(slot))
}
}

verus! {
// MutexGuard::into_value disarms the borrowed shell before transfer to
// OwnedMutexGuard. The selected successor also takes the same box out of
// a borrowed guard. Neither emptied shell can release it a second time.
fn boxed_owner_handoff<T>(a:T,b:T,c:T)->(out:(T,T,T))
    ensures out==(a,b,c),
{
    let mut slot=Some(Box::new(a));
    let mut borrowed=take_unreserved(&mut slot,false);
    let mut owned=borrowed.take();
    assert(borrowed.is_none() && owned.is_some() && slot.is_none());
    let first=exchange_value(&mut **edit_slot(&mut owned),b);
    let mut q=BTreeMap::<u128,u8>::new();
    let mut reserved=false;
    let mut next=0u128;
    let mut ticket=None;
    assert(fresh(q@,next));
    let _=poll_lock(&mut slot,&mut reserved,&mut q,&mut next,&mut ticket,7);
    let ghost live=q@.dom();
    assert(valid(q@,live,next,false,reserved));
    let ghost initial=q@;
    let wake=return_owned_guard(&mut slot,&mut owned,&mut q,&mut reserved,next,Ghost(live));
    assert(initial.contains_key(0u128));
    assert(owned.is_none() && wake.is_some());
    assert(wake.unwrap().0<=0u128);
    assert(wake==Some((0u128,7u8)));
    assert(!q@.contains_key(0u128));
    proof {selected_owner(q@,live,next,slot.is_some(),reserved,0u128);}
    let theft=take_unreserved(&mut slot,reserved);
    assert(theft.is_none());
    assert(fresh(q@,next));
    let (mut successor,unused)=poll_lock(&mut slot,&mut reserved,&mut q,&mut next,&mut ticket,8);
    assert(unused==Some(8u8) && !reserved && ticket.is_none());
    let mut owner=successor.take();
    assert(successor.is_none() && slot.is_none());
    let second=exchange_value(&mut **edit_slot(&mut owner),c);
    restore_guard(&mut slot,&mut owner);
    assert(owner.is_none());
    (first,second,*take_slot(slot))
}
}
