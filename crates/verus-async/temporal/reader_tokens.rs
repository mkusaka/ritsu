// The reader's ticket proves both the protected snapshot and the
// outstanding obligation. Arc release changes the same affine token
// into a departure report. Only that report can decrement references.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::simple_pptr::PointsTo;
use vstd::atomic::PermissionUsize;
include!("../../ritsu/src/primitives/turn_steps.rs");

verus! {
type Reader<T>=GhostPointsTo<int,(bool,T)>;
type Readers<T>=Map<int,(bool,T)>;
spec fn active<T>(m:Readers<T>)->Set<int>{
    m.dom().filter(|i:int|m[i].0)
}

struct Turnstile<T,W> {
    gate:Gate,
    slot:Option<PPtr<T>>,
    writer:Option<PPtr<T>>,
    count:PAtomicUsize,
    refs:usize,
    observer:Option<W>,
    data:Tracked<PointsTo<T>>,
    strong:Tracked<PermissionUsize>,
    readers:Tracked<GhostMapAuth<int,(bool,T)>>,
    next:Ghost<int>,
    returns:Tracked<GhostMapAuth<(),()>>,
}

impl<T,W> Turnstile<T,W> {
    spec fn inv(&self)->bool {
        &&& self.gate.ok()
        &&& self.returns@@.contains_key(()) ==> self.gate.owner()==Some(Turn::Write)
            && self.writer.is_none() && self.observer.is_none()
        &&& self.count.id()==self.strong@.id() && self.data@.is_init()
        &&& accounts(active(self.readers@@),self.readers@@.dom(),self.strong@.value(),self.refs)
        &&& 1<=self.strong@.value()<=self.refs
        &&& self.observer.is_some() ==> self.gate.owner()==Some(Turn::Write) && self.refs>1
        &&& if self.writer.is_some() {
            &&& self.gate.owner()==Some(Turn::Write) && self.refs==1
            &&& self.writer==Some(self.data@.pptr()) && self.slot.is_none()
        } else {self.slot==Some(self.data@.pptr())}
        &&& forall|i:int| #[trigger] self.readers@@.contains_key(i) ==>
            i<self.next@ && self.readers@@[i].1==self.data@.value()
    }
    spec fn issued(&self,h:Reader<T>,live:bool)->bool {
        h.id()==self.readers@.id() && h.value().0==live
    }
    spec fn progress(&self)->Writer {
        Writer::Readers(if self.writer.is_some() {Wait::Observed}
            else {drain_view(self.strong@.value(),self.refs)})
    }

    fn new(value:T)->(out:Self)
        ensures out.inv(),out.data@.value()==value,out.readers@@.is_empty(),out.gate.owner().is_none(),
    {
        let (ptr,Tracked(data))=PPtr::new(value);
        let (count,Tracked(strong))=PAtomicUsize::new(1);
        let tracked (returns,_)=GhostMapAuth::<(),()>::new(Map::empty());
        let tracked (readers,_)=GhostMapAuth::<int,(bool,T)>::new(Map::empty());
        assert(active(readers@) =~= Set::empty());
        Self{returns:Tracked(returns),gate:Gate::new(),slot:Some(ptr),writer:None,count,refs:1,observer:None,
            data:Tracked(data),strong:Tracked(strong),readers:Tracked(readers),next:Ghost(0)}
    }

    fn admit(&mut self)->(out:Tracked<Reader<T>>)
        requires old(self).inv(),old(self).gate.owner()!=Some(Turn::Write),old(self).refs<usize::MAX,
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).issued(out@,true),out@.value().1==old(self).data@.value(),
            final(self).data==old(self).data,
            out@.key()==old(self).next@,final(self).readers@.id()==old(self).readers@.id(),
            final(self).refs==old(self).refs+1,final(self).gate==old(self).gate,
    {
        let ghost id=self.next@;
        assert(!self.readers@@.contains_key(id));
        let _=self.count.fetch_add(Tracked(self.strong.borrow_mut()),1);
        add_reader(&mut self.refs);
        let tracked h=self.readers.borrow_mut().insert(id,(true,self.data@.value()));
        self.next=Ghost(id+1);
        assert(active(self.readers@@) =~= active(old(self).readers@@).insert(id));
        assert(!active(old(self).readers@@).contains(id));
        Tracked(h)
    }

    fn release(&mut self,Tracked(handle):Tracked<Reader<T>>)->(out:Tracked<Reader<T>>)
        requires old(self).inv(),old(self).issued(handle,true),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).issued(out@,false),out@.key()==handle.key(),
            event(old(self).progress(),final(self).progress(),Input::ReleaseSnapshot),
            final(self).readers@@==old(self).readers@@.insert(handle.key(),(false,handle.value().1)),
            final(self).writer==old(self).writer,
            final(self).data==old(self).data,
            out@.value().1==handle.value().1,final(self).readers@.id()==old(self).readers@.id(),
            old(self).data@.value()==handle.value().1,final(self).refs==old(self).refs,
            final(self).observer==old(self).observer,final(self).gate==old(self).gate,
            writer_service()(old(self).progress(),final(self).progress()),
    {
        let ghost id=handle.key();
        proof {
            handle.agree(self.readers.borrow());
            assert(active(self.readers@@).contains(id));
            assert(self.readers@@.dom().len()>0);
        }
        release_arc(&self.count,Tracked(self.strong.borrow_mut()),self.refs,
            Ghost(active(self.readers@@)),Ghost(self.readers@@.dom()),Ghost(id));
        let tracked mut h=handle;
        proof {
            h.update(self.readers.borrow_mut(),(false,self.data@.value()));
            assert(active(self.readers@@) =~= active(old(self).readers@@).remove(id));
            assert(self.readers@@.dom() =~= old(self).readers@@.dom());
        }
        Tracked(h)
    }

    fn finish(&mut self,Tracked(debt):Tracked<Reader<T>>)->(out:Option<W>)
        requires old(self).inv(),old(self).issued(debt,false),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).readers@.id()==old(self).readers@.id(),
            event(old(self).progress(),final(self).progress(),Input::Report),
            final(self).writer==old(self).writer,
            final(self).data==old(self).data,
            final(self).readers@@==old(self).readers@@.remove(debt.key()),
            final(self).refs+1==old(self).refs,final(self).gate==old(self).gate,
            writer_service()(old(self).progress(),final(self).progress()),
            if final(self).refs==1 {
                out==old(self).observer && final(self).observer.is_none() && final(self).strong@.value()==1
            } else {out.is_none() && final(self).observer==old(self).observer},
    {
        let ghost id=debt.key();
        proof {
            debt.agree(self.readers.borrow());
            assert(!active(self.readers@@).contains(id));
            assert(self.readers@@.dom().len()>0);
        }
        let wake=report(&mut self.refs,&mut self.observer,Ghost(self.strong@.value()),
            Ghost(active(self.readers@@)),Ghost(self.readers@@.dom()),Ghost(id));
        proof {
            self.readers.borrow_mut().delete_points_to(debt);
            assert(active(self.readers@@) =~= active(old(self).readers@@));
            vstd::set_lib::lemma_len_subset(active(self.readers@@),self.readers@@.dom());
            assert(self.strong@.value()<=self.refs);
        }
        wake
    }
}
}

verus! {
impl<T,W> Turnstile<T,W> {
    fn poll_gate(&mut self,request:Result<Turn,u128>,wake:u128)
        requires old(self).inv(),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).readers@==old(self).readers@,
            final(self).observer==old(self).observer,final(self).writer==old(self).writer,
            final(self).data==old(self).data,
            old(self).gate.owner().is_some() ==> final(self).gate.owner()==old(self).gate.owner(),
            final(self).progress()==old(self).progress(),
    {
        self.gate.poll(request,wake);
    }

    fn cancel_gate(&mut self,id:u128)
        requires old(self).inv(),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).readers@==old(self).readers@,
            final(self).observer==old(self).observer,final(self).writer==old(self).writer,
            final(self).data==old(self).data,
            final(self).gate.owner()==old(self).gate.owner(),final(self).progress()==old(self).progress(),
    {
        self.gate.cancel(id);
    }

    fn try_gate(&mut self,turn:Turn)->(out:bool)
        requires old(self).inv(),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).readers@==old(self).readers@,
            final(self).observer==old(self).observer,final(self).writer==old(self).writer,
            final(self).data==old(self).data,
            final(self).progress()==old(self).progress(),
            if out {final(self).gate.owner()==Some(turn) && old(self).gate.owner().is_none()}
                else {final(self).gate.owner()==old(self).gate.owner()},
    {
        self.gate.try_turn(turn)
    }

    fn read(&mut self,direct:bool)->(out:Option<Tracked<Reader<T>>>)
        requires old(self).inv(),old(self).refs<usize::MAX,
            !direct ==> old(self).gate.owner()==Some(Turn::Read),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).readers@.id()==old(self).readers@.id(),
            if let Some(h)=out {
                &&& final(self).issued(h@,true) && h@.value().1==old(self).data@.value()
                &&& final(self).refs==old(self).refs+1 && final(self).gate.owner().is_none()
            } else {direct && final(self).gate.owner()==old(self).gate.owner()
                && final(self).progress()==old(self).progress()},
    {
        if direct && !self.gate.direct_read() {return None;}
        let ticket=self.admit();
        if !direct {self.gate.release();}
        Some(ticket)
    }

    fn check_snapshot(&self,Tracked(reader):Tracked<&Reader<T>>)
        requires self.inv(),self.issued(*reader,true),
        ensures self.writer.is_none(),self.slot.is_some(),self.data@.value()==reader.value().1,
            self.strong@.value()>1,
    {
        proof {
            reader.agree(self.readers.borrow());
            assert(active(self.readers@@).contains(reader.key()));
            assert(active(self.readers@@).len()>0);
        }
    }

    fn try_write(&mut self)->(ready:bool)
        requires old(self).inv(),
        ensures final(self).inv(),final(self).refs==old(self).refs,
            final(self).readers==old(self).readers,final(self).returns==old(self).returns,
            final(self).strong==old(self).strong,final(self).data==old(self).data,
            final(self).observer==old(self).observer,
            final(self).gate.queue()==old(self).gate.queue(),
            final(self).gate.calls()==old(self).gate.calls(),
            final(self).gate.fresh()==old(self).gate.fresh(),
            ready==(old(self).gate.available() && old(self).readers@@.is_empty()),
            if ready {final(self).gate.owner()==Some(Turn::Write)
                && final(self).writer==old(self).slot && final(self).strong@.value()==1}
            else {*final(self)==*old(self)},
    {
        let count=Ghost(self.strong@.value());
        let result=claim_turn!(self.gate.can_enter(),
            admitted(&mut self.slot,count,self.refs),
            self.gate.try_turn(Turn::Write));
        if result.is_some() {
            self.writer=result;
            true
        } else {false}
    }

    fn first_probe(&mut self)->(ready:bool)
        requires old(self).inv(),old(self).gate.owner()==Some(Turn::Write),
            old(self).writer.is_none(),old(self).observer.is_none(),!old(self).returns@@.contains_key(()),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).gate==old(self).gate,final(self).readers@==old(self).readers@,
            event(Writer::Gate(Wait::Observed),final(self).progress(),Input::Probe),
            final(self).observer==old(self).observer,
            final(self).refs==old(self).refs,
            final(self).data==old(self).data,
            writer_service()(Writer::Gate(Wait::Observed),final(self).progress()),
            ready==final(self).writer.is_some(),ready==old(self).readers@@.is_empty(),
    {
        self.writer=admitted(&mut self.slot,Ghost(self.strong@.value()),self.refs);
        self.writer.is_some()
    }

    fn poll_writer(&mut self,wake:W)->(out:(bool,Option<W>))
        requires old(self).inv(),old(self).gate.owner()==Some(Turn::Write),old(self).writer.is_none(),
            !old(self).returns@@.contains_key(()),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).gate==old(self).gate,final(self).readers@==old(self).readers@,
            event(old(self).progress(),final(self).progress(),Input::PollDrain),
            final(self).refs==old(self).refs,
            final(self).data==old(self).data,
            writer_next()(old(self).progress(),final(self).progress()),
            out.0==final(self).writer.is_some(),out.0==old(self).readers@@.is_empty(),
            if out.0 {out.1==Some(wake) && final(self).strong@.value()==1}
                else {out.1==old(self).observer && final(self).observer==Some(wake)},
    {
        let (value,retired)=poll_and_take(&mut self.slot,&mut self.observer,wake,
            Ghost(self.strong@.value()),self.refs);
        self.writer=value;
        (self.writer.is_some(),retired)
    }

    fn replace(&mut self,value:T)->(out:T)
        requires old(self).inv(),old(self).writer.is_some(),
        ensures final(self).inv(),final(self).returns@==old(self).returns@,final(self).data@.value()==value,out==old(self).data@.value(),
            final(self).gate==old(self).gate,final(self).readers@==old(self).readers@,
            final(self).readers@@.is_empty(),final(self).strong@.value()==1,
    {
        assert(self.readers@@.is_empty());
        assert(self.strong@.value()==1);
        let p=*edit_slot(&mut self.writer);
        exchange_value(p.borrow_mut(Tracked(self.data.borrow_mut())),value)
    }

    // Restore or claim under the data mutex. Dropping the permit is a
    // separate cut. Queued peers may run during observer destruction.
    fn clean_writer(&mut self)->(out:(Option<W>,Tracked<GhostPointsTo<(),()>>))
        requires old(self).inv(),old(self).gate.owner()==Some(Turn::Write),
            !old(self).returns@@.contains_key(()),
        ensures final(self).inv(),out.0==old(self).observer,final(self).observer.is_none(),
            final(self).gate==old(self).gate,final(self).writer.is_none(),final(self).slot.is_some(),
            final(self).data@==old(self).data@,final(self).readers@==old(self).readers@,
            final(self).returns@.id()==out.1@.id(),final(self).returns@@.contains_key(()),
    {
        let old_waker=if self.writer.is_some() {
            restore_guard(&mut self.slot,&mut self.writer);
            None
        } else {claim(&mut self.observer)};
        let tracked permit=self.returns.borrow_mut().insert((),());
        (old_waker,Tracked(permit))
    }

    fn return_gate(&mut self,Tracked(permit):Tracked<GhostPointsTo<(),()>>)
        requires old(self).inv(),old(self).returns@.id()==permit.id(),
        ensures final(self).inv(),old(self).observer.is_none(),old(self).writer.is_none(),
            final(self).gate.owner().is_none(),final(self).observer.is_none(),
            final(self).data@==old(self).data@,final(self).readers@==old(self).readers@,
            !final(self).returns@@.contains_key(()),final(self).returns@.id()==permit.id(),
    {
        proof {
            permit.agree(self.returns.borrow());
            self.returns.borrow_mut().delete_points_to(permit);
        }
        self.gate.release();
    }

    fn snapshot(&self,Tracked(reader):Tracked<&Reader<T>>)->(out:&T)
        requires self.inv(),self.issued(*reader,true),
        ensures *out==reader.value().1,self.strong@.value()>1,
    {
        self.check_snapshot(Tracked(reader));
        let p=*view_slot(&self.slot);
        p.borrow(Tracked(self.data.borrow()))
    }

    fn replace_exclusive(&mut self,new:T)->(out:T)
        requires old(self).inv(),old(self).gate.owner().is_none(),old(self).readers@@.is_empty(),
        ensures final(self).inv(),final(self).gate==old(self).gate,final(self).readers==old(self).readers,
            final(self).strong@.value()==1,out==old(self).data@.value(),final(self).data@.value()==new,
    {
        assert(self.strong@.value()==1);
        let p=*edit_slot(&mut self.slot);
        exchange_value(p.borrow_mut(Tracked(self.data.borrow_mut())),new)
    }

    fn consume(self)->(out:T)
        requires self.inv(),self.gate.owner().is_none(),self.readers@@.is_empty(),
        ensures self.strong@.value()==1,out==self.data@.value(),
    {
        take_slot(self.slot).into_inner(self.data)
    }
}

proof fn reader_or_report<T>(tracked a:&mut Reader<T>,tracked b:&Reader<T>)
    requires old(a).id()==b.id(),
    ensures old(a)@==final(a)@,old(a).id()==final(a).id(),old(a).key()!=b.key(),
{
    a.disjoint(b);
}
}

verus! {
fn snapshot_to_direct<T>(a:T,b:T)->(out:(T,T))
    ensures out==(a,b),
{
    let mut m=Turnstile::<T,()>::new(a);
    let ticket=m.admit();
    let viewed=m.snapshot(Tracked(ticket.borrow()));
    assert(*viewed==a);
    let debt=m.release(ticket);
    assert(m.strong@.value()==1 && m.refs==2);
    let _=m.finish(debt);
    assert(m.readers@@.is_empty());
    let previous=m.replace_exclusive(b);
    (previous,m.consume())
}
}
