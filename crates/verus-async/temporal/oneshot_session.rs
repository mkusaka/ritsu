// The two runtime fields carry T and W directly. Ghost endpoint tokens
// correspond to Sender.0 and Receiver.0. A detached W has an independent
// receipt, so either endpoint can retire before the callback finishes.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Endpoint=GhostPointsTo<bool,()>;
type Call<W>=GhostPointsTo<(),W>;
struct Session<T,W> {
    slot:Slot<T>,
    waiting:Option<W>,
    log:Ghost<State<T>>,
    edge:Ghost<Handshake>,
    ends:Tracked<GhostMapAuth<bool,()>>,
    calls:Tracked<GhostMapAuth<(),W>>,
    failed:Ghost<bool>,
}

impl<T,W> Session<T,W> {
    spec fn live(&self,tx:bool)->bool { self.ends@@.contains_key(tx) }
    spec fn pending(&self)->bool { self.calls@@.contains_key(()) }
    spec fn owns(&self,e:Endpoint,tx:bool)->bool {
        e.id()==self.ends@.id() && e.key()==tx
    }
    spec fn keeps(&self,s:&Self)->bool {
        self.ends@.id()==s.ends@.id() && self.calls@.id()==s.calls@.id()
    }
    spec fn inv(&self)->bool {
        let s=self.edge@;
        &&& represents(self.log@,self.slot)
        &&& handshake_valid(s) && s.phase!=Phase::Checking && !s.owed
        &&& s.registered==self.waiting.is_some()
        &&& s.registered==(s.phase==Phase::Waiting && !s.resolved)
        &&& s.resolved==!self.live(true)
        &&& (s.phase==Phase::Done)==!self.live(false)
        &&& (self.slot==Slot::<T>::Empty)==(self.live(true) && self.live(false))
        &&& self.slot is Full ==> !self.live(true) && self.live(false)
        &&& s.in_flight==(self.pending() || self.failed@)
        &&& self.failed@ ==> !self.pending()
    }

    fn channel()->(out:(Self,Tracked<Endpoint>,Tracked<Endpoint>))
        ensures out.0.inv(),out.0.owns(out.1@,true),out.0.owns(out.2@,false),
            initial(out.0.log@),out.0.edge@.phase==Phase::Idle,!out.0.edge@.resolved,
            out.0.live(false),out.0.live(true),
    {
        let tracked (mut ends,_)=GhostMapAuth::new(Map::empty());
        let tracked tx=ends.insert(true,());
        let tracked rx=ends.insert(false,());
        let tracked (calls,_)=GhostMapAuth::new(Map::empty());
        let ghost log=State::<T>{open:true,full:false,payload:None,commits:0,takes:0,discards:0};
        proof {base(log);}
        let ghost edge=Handshake{phase:Phase::Idle,resolved:false,registered:false,
            owed:false,notified:false,in_flight:false};
        (Self{slot:Slot::Empty,waiting:None,log:Ghost(log),edge:Ghost(edge),
            ends:Tracked(ends),calls:Tracked(calls),failed:Ghost(false)},Tracked(tx),Tracked(rx))
    }

    fn publish_or_abandon(&mut self,Tracked(tx):Tracked<Endpoint>,value:Option<T>)
        ->(out:(Option<T>,Option<W>,Tracked<Option<Call<W>>>))
        requires old(self).inv(),old(self).owns(tx,true),
        ensures final(self).inv(),final(self).keeps(old(self)),!final(self).live(true),
            advance()(old(self).cut(),final(self).cut()),
            final(self).live(false)==old(self).live(false),
            out.0==if old(self).live(false) {None} else {value},
            final(self).slot==if old(self).live(false) && value.is_some() {
                Slot::Full(value.unwrap())
            } else {Slot::Closed},
            match value {
                Some(v)=>step(old(self).log@,if old(self).live(false) {Event::Publish(v)}
                    else {Event::Stutter},final(self).log@),
                None=>step(old(self).log@,Event::Close,final(self).log@),
            },
            out.1==old(self).waiting,out.2@.is_some()==out.1.is_some(),
            final(self).pending()==out.1.is_some(),
            if let Some(c)=out.2@ {
                c.id()==final(self).calls@.id() && Some(c.value())==out.1
            } else {true},
            ({
                let mid=Handshake{resolved:true,owed:true,..old(self).edge@};
                transition(old(self).edge@,mid) && transition(mid,final(self).edge@)
            }),
    {
        proof {tx.agree(self.ends.borrow());self.ends.borrow_mut().delete_points_to(tx);}
        let (returned,wake)=match value {
            Some(v)=>{
                let (sent,w)=complete(&mut self.slot,&mut self.waiting,v);
                proof {
                    let t=refine_publish(self.log@,old(self).slot,v,self.slot,sent);
                    self.log=Ghost(t);
                }
                (match sent {Ok(())=>None,Err(v)=>Some(v)},w)
            },
            None=>{
                let (slot,w)=retire(&mut self.slot,&mut self.waiting);
                proof {
                    let t=refine_close(self.log@,old(self).slot,self.slot,slot);
                    self.log=Ghost(t);
                }
                (None,w)
            },
        };
        let tracked mut receipt=None;
        proof {
            if wake.is_some() {receipt=Some(self.calls.borrow_mut().insert((),wake.unwrap()));}
            let mid=Handshake{resolved:true,owed:true,..self.edge@};
            preservation(self.edge@,mid);
            let t=Handshake{registered:false,owed:false,in_flight:wake.is_some(),..mid};
            preservation(mid,t);
            self.edge=Ghost(t);
        }
        (returned,wake,Tracked(receipt))
    }

    fn poll(&mut self,Tracked(rx):Tracked<Endpoint>,wake:W)
        ->(out:(Result<T,TryTakeError>,Option<W>,Option<W>,Tracked<Option<Endpoint>>))
        requires old(self).inv(),old(self).owns(rx,false),
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).calls==old(self).calls,
            advance()(old(self).cut(),final(self).cut()),
            final(self).live(true)==old(self).live(true),
            out.1==old(self).waiting,taken(old(self).slot,final(self).slot,out.0),
            match out.0 {
                Ok(v)=>step(old(self).log@,Event::Take(v),final(self).log@),
                Err(_)=>step(old(self).log@,Event::Stutter,final(self).log@),
            },
            if old(self).live(true) {
                out.3@==Some(rx) && out.2.is_none() && final(self).waiting==Some(wake)
            } else {
                out.3@.is_none() && out.2==Some(wake) && !final(self).live(false)
            },
            ({
                let mid=Handshake{phase:Phase::Checking,registered:true,notified:false,..old(self).edge@};
                transition(old(self).edge@,mid) && transition(mid,final(self).edge@)
            }),
    {
        proof {rx.agree(self.ends.borrow());}
        let (result,prior,cleanup)=check(&mut self.slot,&mut self.waiting,wake,self.edge);
        let tracked mut retained=None;
        proof {
            let t=refine_take(self.log@,old(self).slot,self.slot,result);
            self.log=Ghost(t);
            let mid=Handshake{phase:Phase::Checking,registered:true,notified:false,..self.edge@};
            if result==Err::<T,_>(TryTakeError::Empty) {
                retained=Some(rx);
                self.edge=Ghost(Handshake{phase:Phase::Waiting,..mid});
            } else {
                self.ends.borrow_mut().delete_points_to(rx);
                self.edge=Ghost(Handshake{phase:Phase::Done,registered:false,..mid});
            }
        }
        (result,prior,cleanup,Tracked(retained))
    }

    // No result means the owner must arrange a new poll after releasing
    // the mutex. Some(Err(Empty)) instead means the observer is installed.
    fn budget_poll(&mut self,Tracked(rx):Tracked<Endpoint>,wake:W,metered:bool,exhausted:bool)
        ->(out:(Option<Result<T,TryTakeError>>,Option<W>,Option<W>,Tracked<Option<Endpoint>>))
        requires old(self).inv(),old(self).owns(rx,false),
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).calls==old(self).calls,
            advance()(old(self).cut(),final(self).cut()),
            out.0.is_none()==(metered && !old(self).live(true) && exhausted),
            match out.0 {
                None=>*final(self)==*old(self) && out.3@==Some(rx)
                    && out.1.is_none() && out.2==Some(wake),
                Some(result)=>taken(old(self).slot,final(self).slot,result)
                    && out.1==old(self).waiting
                    && (if old(self).live(true) {
                        out.3@==Some(rx) && out.2.is_none() && final(self).waiting==Some(wake)
                    } else {
                        out.3@.is_none() && out.2==Some(wake) && !final(self).live(false)
                    }),
            },
    {
        proof {rx.agree(self.ends.borrow());}
        if metered && !matches!(&self.slot,Slot::Empty) && exhausted {
            (None,None,Some(wake),Tracked(Some(rx)))
        } else {
            let (result,prior,cleanup,endpoint)=self.poll(Tracked(rx),wake);
            (Some(result),prior,cleanup,endpoint)
        }
    }

    fn cancel(&mut self,Tracked(rx):Tracked<Endpoint>)->(out:(Slot<T>,Option<W>))
        requires old(self).inv(),old(self).owns(rx,false),
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).calls==old(self).calls,
            advance()(old(self).cut(),final(self).cut()),
            final(self).live(true)==old(self).live(true),!final(self).live(false),
            out==(old(self).slot,old(self).waiting),out.0 is Full ==> out.1.is_none(),
            step(old(self).log@,Event::Close,final(self).log@),
            transition(old(self).edge@,final(self).edge@),
    {
        proof {rx.agree(self.ends.borrow());self.ends.borrow_mut().delete_points_to(rx);}
        let out=receiver_drop(&mut self.slot,&mut self.waiting);
        proof {
            let t=refine_close(self.log@,old(self).slot,self.slot,out.0);
            self.log=Ghost(t);
            let e=Handshake{phase:Phase::Done,registered:false,..self.edge@};
            preservation(self.edge@,e);
            self.edge=Ghost(e);
        }
        out
    }

    // A panic consumes the detached observer without establishing
    // notification. Fair callback delivery excludes this stuttering cut.
    fn finish(&mut self,Tracked(c):Tracked<Call<W>>,ok:bool)
        requires old(self).inv(),c.id()==old(self).calls@.id(),
        ensures final(self).inv(),final(self).keeps(old(self)),!final(self).pending(),
            advance()(old(self).cut(),final(self).cut()),
            final(self).ends==old(self).ends,final(self).slot==old(self).slot,
            final(self).waiting==old(self).waiting,final(self).log==old(self).log,
            old(self).calls@@[()]==c.value(),final(self).failed@==!ok,
            if ok {transition(old(self).edge@,final(self).edge@) && final(self).edge@.notified}
            else {final(self).edge==old(self).edge},
    {
        proof {
            c.agree(self.calls.borrow());
            self.calls.borrow_mut().delete_points_to(c);
            if ok {
                let e=Handshake{in_flight:false,notified:true,..self.edge@};
                preservation(self.edge@,e);
                self.edge=Ghost(e);
            } else {self.failed=Ghost(true);}
        }
    }

    proof fn settled(&self)
        requires self.inv(),!self.live(true),!self.live(false),!self.pending(),
        ensures self.slot==Slot::<T>::Closed,self.waiting.is_none(),
            self.log@.commits==self.log@.takes+self.log@.discards,
            self.edge@.phase==Phase::Done,self.edge@.in_flight==self.failed@,
    {}
}
}

verus! {
// The callback reenters the receiver before returning or unwinding.
// Both receive paths retain the receipt until the callback finishes.
fn reentrant_delivery<T,W>(value:Option<T>,first:W,last:W,cleanup:W,cancel:bool,ok:bool)
    ->(out:(Option<T>,W,W,W))
    ensures out==(value,first,last,cleanup),
{
    let (mut s,tx,rx)=Session::<T,W>::channel();
    let (_,empty,_,Tracked(rx))=s.poll(rx,first);
    assert(empty.is_none());
    let (_,before,_,Tracked(rx))=s.poll(Tracked(rx.tracked_unwrap()),last);
    let (rejected,wake,Tracked(right))=s.publish_or_abandon(tx,value);
    assert(rejected.is_none());
    let observer=wake.unwrap();
    let tracked c=right.tracked_unwrap();
    assert(c.value()==observer);
    let (payload,unused)=if cancel {
        let (slot,prior)=s.cancel(Tracked(rx.tracked_unwrap()));
        assert(prior.is_none());
        (match slot {Slot::Full(v)=>Some(v),_=>None},cleanup)
    } else {
        let (result,prior,unused,Tracked(done))=s.poll(Tracked(rx.tracked_unwrap()),cleanup);
        assert(prior.is_none() && done.is_none());
        (match result {Ok(v)=>Some(v),Err(_)=>None},unused.unwrap())
    };
    assert(s.pending());
    s.finish(Tracked(c),ok);
    proof {s.settled();}
    assert(s.log@.commits==if value.is_some() {1nat} else {0nat});
    assert(s.log@.discards==if cancel && value.is_some() {1nat} else {0nat});
    assert(s.edge@.in_flight==!ok);
    (payload,before.unwrap(),observer,unused)
}
}

// Projection at unlock and callback completion. No fairness premise
// refers to an internal phase that the mutex hides from other callers.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
enum Cut {
    Open,
    Claimed,
    TerminalPending,
    Ready,
    Suppressed,
    Done,
}

impl<T,W> Session<T,W> {
    spec fn cut(&self)->Cut {
        if self.live(true) {Cut::Open}
        else if self.pending() {
            if self.live(false) {Cut::Claimed} else {Cut::TerminalPending}
        } else if !self.live(false) {Cut::Done}
        else if self.failed@ {Cut::Suppressed}
        else {Cut::Ready}
    }

    proof fn interpretation(&self)
        requires self.inv(),
        ensures (self.cut()!=Cut::Open)==self.edge@.resolved,
            self.cut()==Cut::Ready ==> self.edge@.phase==Phase::Idle || self.edge@.notified,
            self.cut()==Cut::Suppressed ==> self.failed@ && self.live(false) && !self.pending(),
            self.cut()==Cut::Done ==> self.slot==Slot::<T>::Closed && self.waiting.is_none()
                && !self.pending() && self.log@.commits==self.log@.takes+self.log@.discards,
    {
        if self.cut()==Cut::Done {self.settled();}
    }
}

spec fn callback()->ActionPred<Cut> {
    |s:Cut,t:Cut| match s {
        Cut::Claimed=>t==Cut::Ready || t==Cut::Suppressed,
        Cut::TerminalPending=>t==Cut::Done,
        _=>false,
    }
}
spec fn observe()->ActionPred<Cut> {
    |s:Cut,t:Cut| s==Cut::Ready && t==Cut::Done
}
spec fn recover()->ActionPred<Cut> {
    |s:Cut,t:Cut| s==Cut::Suppressed && t==Cut::Done
}
spec fn advance()->ActionPred<Cut> {
    |s:Cut,t:Cut| {
        ||| s==Cut::Open && t!=Cut::TerminalPending && t!=Cut::Suppressed
        ||| s==t
        ||| callback()(s,t)
        ||| observe()(s,t)
        ||| recover()(s,t)
        ||| s==Cut::Claimed && t==Cut::TerminalPending
    }
}
spec fn resolved()->StatePred<Cut> { |s:Cut| s!=Cut::Open }
spec fn returned()->StatePred<Cut> { |s:Cut| s==Cut::Done || s==Cut::Suppressed || s==Cut::Ready }
spec fn stopped()->StatePred<Cut> { |s:Cut| s==Cut::Done || s==Cut::Suppressed }
spec fn done()->StatePred<Cut> { |s:Cut| s==Cut::Done }

proof fn service_if_needed(model:TempPred<Cut>,f:ActionPred<Cut>,p:StatePred<Cut>,q:StatePred<Cut>)
    requires model.entails(always(lift_action(advance()))),model.entails(weak_fairness(f)),
        forall|s:Cut| #[trigger] p(s) && !q(s) ==> enabled(f)(s),
        forall|s:Cut,t:Cut| p(s) && !q(s) && #[trigger] advance()(s,t)
            ==> (p(t) || q(t)) && (f(s,t) ==> q(t)),
    ensures model.entails(lift_state(p).leads_to(lift_state(q))),
{
    let a=|s:Cut| p(s) && !q(s);
    wf1(model,advance(),f,a,q);
    let waiting=lift_state(a);
    let done=lift_state(q);
    entails_implies_leads_to(model,done,done);
    or_leads_to(model,waiting,done,done);
    entails_implies_leads_to(model,lift_state(p),waiting.or(done));
    leads_to_trans(model,lift_state(p),waiting.or(done),done);
}

proof fn session_progress(model:TempPred<Cut>)
    requires model.entails(always(lift_action(advance()))),
        model.entails(weak_fairness(callback())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(resolved()).leads_to(lift_state(stopped()))),
        model.entails(weak_fairness(recover())) ==>
            model.entails(lift_state(resolved()).leads_to(lift_state(done()))),
{
    let p=resolved();
    let q=returned();
    let r=stopped();
    let d=done();
    assert forall|s:Cut| #[trigger] p(s) && !q(s) implies enabled(callback())(s) by {
        assert(callback()(s,if s==Cut::Claimed {Cut::Ready} else {Cut::Done}));
    }
    service_if_needed(model,callback(),p,q);
    assert forall|s:Cut| #[trigger] q(s) && !r(s) implies enabled(observe())(s) by {
        assert(observe()(s,Cut::Done));
    }
    service_if_needed(model,observe(),q,r);
    leads_to_trans(model,lift_state(p),lift_state(q),lift_state(r));
    if model.entails(weak_fairness(recover())) {
        assert forall|s:Cut| #[trigger] r(s) && !d(s) implies enabled(recover())(s) by {
            assert(recover()(s,Cut::Done));
        }
        service_if_needed(model,recover(),r,d);
        leads_to_trans(model,lift_state(p),lift_state(r),lift_state(d));
    }
}
}

verus! {
// Read the exact stored response under the receiver token. The
// single-item visit runs after that token and the slot have retired.
// Its guard bit records whether the thread was already unwinding.
fn discard_reply<T,W,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(
    session:&mut Session<PPtr<T>,W>,Tracked(rx):Tracked<Endpoint>,
    Tracked(own):Tracked<vstd::simple_pptr::PointsTo<T>>,run:R,dispose:D)
    ->(out:(Option<F>,Ghost<Outcome<F>>))
    requires old(session).inv(),old(session).owns(rx,false),own.is_init(),
        old(session).slot==Slot::Full(own.pptr()),
        forall|item:T| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(session).inv(),!final(session).live(false),
        final(session).live(true)==old(session).live(true),
        final(session).calls==old(session).calls,
        step(old(session).log@,Event::Close,final(session).log@),
        advance()(old(session).cut(),final(session).cut()),
        run.ensures((own.value(),),out.1@),
        match out.1@ {
            Some((f,true))=>out.0.is_none() && dispose.ensures((f,),()),
            Some((f,false))=>out.0==Some(f),
            None=>out.0.is_none(),
        },
{
    let (slot,observer)=session.cancel(Tracked(rx));
    assert(observer.is_none());
    let ptr=match slot {Slot::Full(p)=>p,_=>unreachable!()};
    let mut batch=Vec::new();
    batch.push(ptr.into_inner(Tracked(own)));
    let (failure,log)=visit_all(batch,run,dispose);
    proof {
        reveal_with_fuel(retained,2);
        assert(log@.len()==1);
        assert(log@.drop_last().len()==0 && log@.take(0).len()==0);
        assert(log@.last()==log@[0]);
        assert(run.ensures((batch@[0],),log@[0]));
        if let Some((f,true))=log@[0] {
            assert(secondary(retained(log@.take(0)),log@[0])==Some(f));
            assert(dispose.ensures((f,),()));
        }
    }
    (failure,Ghost(log@[0]))
}
}
