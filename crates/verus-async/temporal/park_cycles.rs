// A notify_one can arrive after the original wait completed, or after
// several later parks. Each swap from WAITING owns one notification.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};


verus! {
type Notice=GhostPointsTo<nat,()>;
struct Cycles {
    signal:Word,
    generation:Ghost<nat>,
    active:Ghost<Option<Park>>,
    notices:Tracked<GhostMapAuth<nat,()>>,
    published:Ghost<nat>,
    taken:Ghost<nat>,
}
impl Cycles {
    spec fn token(&self)->bool {self.signal.value()==SIGNAL}
    spec fn keeps(&self,s:&Self)->bool {
        self.signal.cell.id()==s.signal.cell.id() && self.notices@.id()==s.notices@.id()
    }
    spec fn inv(&self)->bool {
        &&& self.signal.inv()
        &&& self.published@==self.taken@+if self.token() {1nat} else {0nat}
        &&& forall|k:nat| #[trigger] self.notices@@.contains_key(k) ==> 0<k<=self.generation@
        &&& match self.active@ {
            None=>self.token() || self.signal.value()==IDLE,
            Some(s)=>valid(s) && s.stage!=Stage::Returned && self.generation@>0
                && self.signal.value()==signal_word(s)
                && s.debt==self.notices@@.contains_key(self.generation@),
        }
    }

    fn new()->(out:Self)
        ensures out.inv(),out.active@.is_none(),!out.token(),out.notices@@.is_empty(),
            out.published@==0,out.generation@==0,
    {
        let signal=Word::new();
        let tracked (notices,_)=GhostMapAuth::new(Map::empty());
        Self{signal,generation:Ghost(0nat),active:Ghost(None),
            notices:Tracked(notices),published:Ghost(0nat),taken:Ghost(0nat)}
    }

    fn claim(&mut self)->(got:bool)
        requires old(self).inv(),old(self).active@.is_none(),
        ensures cycle_step(*old(self),*final(self),Tick::Start),
            final(self).inv(),final(self).keeps(old(self)),got==old(self).token(),
            !final(self).token(),final(self).notices==old(self).notices,
            final(self).generation@==old(self).generation@+1,
            final(self).taken@==old(self).taken@+if got {1nat} else {0nat},
            final(self).active@==if got {None} else {
                Some(Park{stage:Stage::Inspect,signal:false,expired:false,debt:false})
            },
    {
        let got=claim_cut(&mut self.signal);
        proof {
            self.generation=Ghost(self.generation@+1);
            assert(!self.notices@@.contains_key(self.generation@));
            if got {self.taken=Ghost(self.taken@+1);}
            else {self.active=Ghost(Some(Park{stage:Stage::Inspect,signal:false,expired:false,debt:false}));}
        }
        got
    }

    fn advertise(&mut self)->(out:(bool,Tracked<Option<Notice>>))
        requires old(self).inv(),
        ensures cycle_step(*old(self),*final(self),Tick::Publish),
            final(self).inv(),final(self).keeps(old(self)),final(self).token(),
            final(self).generation==old(self).generation,
            final(self).published@==old(self).published@+if old(self).token() {0nat} else {1nat},
            out.0==(old(self).active@.is_some() && !old(self).token()),
            final(self).taken==old(self).taken,
            out.0 ==> final(self).notices@@==old(self).notices@@.insert(final(self).generation@,()),
            out.1@.is_some()==out.0,
            if let Some(token)=out.1@ {
                token.id()==final(self).notices@.id() && token.key()==final(self).generation@
            } else {final(self).notices==old(self).notices},
            if let Some(s)=old(self).active@ {
                final(self).active@.is_some() && advertise(s,final(self).active@.unwrap())
            } else {final(self).active@.is_none()},
    {
        let notify=advertise_word(&mut self.signal);
        let tracked mut notice=None;
        proof {
            if !old(self).token() {self.published=Ghost(self.published@+1);}
            if let Some(s)=self.active@ {
                if notify {
                    notice=Some(self.notices.borrow_mut().insert(self.generation@,()));
                    assert forall|k:nat| #[trigger] self.notices@@.contains_key(k)
                        implies 0<k<=self.generation@ by {
                        if k!=self.generation@ {assert(old(self).notices@@.contains_key(k));}
                    }
                }
                self.active=Ghost(Some(Park{signal:true,debt:s.debt || notify,..s}));
            }
        }
        (notify,Tracked(notice))
    }

    fn finish(&mut self)->(got:bool)
        requires old(self).inv(),old(self).active@.is_some(),ready(Stage::Inspect)(old(self).active@.unwrap()),
        ensures cycle_step(*old(self),*final(self),Tick::Finish),
            final(self).inv(),final(self).keeps(old(self)),got==old(self).token(),
            final(self).active@.is_none(),!final(self).token(),
            final(self).notices==old(self).notices,final(self).generation==old(self).generation,
            final(self).taken@==old(self).taken@+if got {1nat} else {0nat},
    {
        let got=finish_cut(&mut self.signal,Ghost(self.active@.unwrap()));
        proof {
            if got {self.taken=Ghost(self.taken@+1);}
            self.active=Ghost(None);
        }
        got
    }

    fn deliver(&mut self,Tracked(receipt):Tracked<Notice>)
        requires old(self).inv(),receipt.id()==old(self).notices@.id(),
            old(self).active@.is_some() ==> old(self).active@.unwrap().stage!=Stage::Armed,
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).signal==old(self).signal,
            cycle_step(*old(self),*final(self),Tick::Deliver(receipt.key())),
            final(self).generation==old(self).generation,final(self).taken==old(self).taken,
            final(self).notices@@==old(self).notices@@.remove(receipt.key()),
            if let Some(s)=old(self).active@ {
                let t=final(self).active@.unwrap();
                &&& final(self).active@.is_some() && next()(s,t)
                &&& if receipt.key()==old(self).generation@ {notify(s,t)}
                    else {t.signal==s.signal && t.debt==s.debt && t.expired==s.expired}
                &&& s.stage==Stage::Sleeping ==> t.stage==Stage::Inspect
            } else {final(self).active@.is_none()},
    {
        proof {
            receipt.agree(self.notices.borrow());
            let k=receipt.key();
            self.notices.borrow_mut().delete_points_to(receipt);
            assert forall|i:nat| #[trigger] self.notices@@.contains_key(i) implies 0<i<=self.generation@ by {
                assert(old(self).notices@@.contains_key(i));
            }
            if let Some(s)=self.active@ {
                self.active=Ghost(Some(Park{
                    stage:if s.stage==Stage::Sleeping {Stage::Inspect} else {s.stage},
                    debt:s.debt && k!=self.generation@,..s
                }));
            }
        }
    }
}
}

verus! {
impl Cycles {
    fn check(&mut self)->(wait:bool)
        requires old(self).inv(),old(self).active@.is_some(),
            old(self).active@.unwrap().stage==Stage::Inspect,!old(self).active@.unwrap().expired,
        ensures cycle_step(*old(self),*final(self),Tick::Check),
            final(self).inv(),final(self).keeps(old(self)),wait==!old(self).token(),
            final(self).signal==old(self).signal,final(self).generation==old(self).generation,
            final(self).notices==old(self).notices,final(self).taken==old(self).taken,
            final(self).active@==if wait {Some(Park{stage:Stage::Armed,..old(self).active@.unwrap()})}
                else {old(self).active@},
    {
        let wait=inspect_cut(&self.signal,Ghost(self.active@.unwrap()));
        proof {
            if wait {self.active=Ghost(Some(Park{stage:Stage::Armed,..self.active@.unwrap()}));}
        }
        wait
    }

    // Condvar enrollment, timeout or spurious return. These steps
    // leave every atomic word and affine wake receipt untouched.
    fn consumer_step(&mut self,Ghost(t):Ghost<Park>)
        requires old(self).inv(),old(self).active@.is_some(),
            ({
                let s=old(self).active@.unwrap();
                ||| enroll()(s,t)
                ||| t==Park{expired:true,..s}
                ||| s.stage==Stage::Sleeping && t==Park{stage:Stage::Inspect,..s}
            }),
        ensures cycle_step(*old(self),*final(self),consumer_event(old(self).active@.unwrap(),t)),
            final(self).inv(),final(self).keeps(old(self)),final(self).active@==Some(t),
            next()(old(self).active@.unwrap(),t),final(self).signal==old(self).signal,
            final(self).notices==old(self).notices,final(self).taken==old(self).taken,
            final(self).generation==old(self).generation,
    {
        self.active=Ghost(Some(t));
    }
}

// The stale notification can run before or after the second release.
// In the latter case the second notifier still owns its own obligation.
fn stale_notification(early:bool,repeat:bool) {
    let mut p=Cycles::new();
    let got=p.claim();
    assert(!got);
    let (_,Tracked(first))=p.advertise();
    let got=p.finish();
    assert(got);
    let got=p.claim();
    assert(!got);
    let wait=p.check();
    assert(wait);
    p.consumer_step(Ghost(Park{stage:Stage::Sleeping,..p.active@.unwrap()}));
    let tracked mut old_wake=first;
    if early {
        p.deliver(Tracked(old_wake.tracked_take()));
        let wait=p.check();
        assert(wait);
        p.consumer_step(Ghost(Park{stage:Stage::Sleeping,..p.active@.unwrap()}));
    }
    let (_,Tracked(current))=p.advertise();
    if repeat {
        let (notify,_)=p.advertise();
        assert(!notify);
    }
    if !early {
        p.deliver(Tracked(old_wake.tracked_take()));
        assert(p.active@.unwrap().debt);
    }
    p.deliver(Tracked(current.tracked_unwrap()));
    assert(p.notices@@ =~= Map::empty());
    let got=p.finish();
    assert(got && p.taken@==2 && p.published@==2);
}
}

verus! {
enum Tick { Start, Publish, Finish, Deliver(nat), Check, Enroll, Resume, Expire, Idle }
struct Run { state:Cycles, event:Tick }

spec fn consumer_event(s:Park,t:Park)->Tick {
    if enroll()(s,t) {Tick::Enroll}
    else if s.stage==Stage::Sleeping && t.stage==Stage::Inspect {Tick::Resume}
    else {Tick::Expire}
}

spec fn cycle_step(s:Cycles,t:Cycles,e:Tick)->bool {
    &&& s.inv() && t.inv() && t.keeps(&s)
    &&& t.generation@==s.generation@+if e==Tick::Start {1nat}else{0nat}
    &&& t.taken@==s.taken@+if (e==Tick::Start || e==Tick::Finish) && s.token() {1nat}else{0nat}
    &&& t.published@==s.published@+if e==Tick::Publish && !s.token() {1nat}else{0nat}
    &&& match e {
        Tick::Deliver(id)=>s.notices@@.contains_key(id) && t.notices@@==s.notices@@.remove(id),
        Tick::Publish if s.active@.is_some() && !s.token()=>
            t.notices@@==s.notices@@.insert(s.generation@,()),
        _=>t.notices@@==s.notices@@,
    }
    &&& match e {
        Tick::Start=>s.active@.is_none() && t.active@.is_some()==!s.token(),
        Tick::Finish=>s.active@.is_some() && ready(Stage::Inspect)(s.active@.unwrap())
            && t.active@.is_none(),
        Tick::Idle=>s==t,
        _=>{
            &&& s.active@.is_some()==t.active@.is_some()
            &&& if let Some(a)=s.active@ {
                let b=t.active@.unwrap();
                match e {
                    Tick::Publish=>advertise(a,b),
                    Tick::Deliver(_)=>next()(a,b) && b.signal==a.signal && b.expired==a.expired
                        && (a.stage==Stage::Sleeping ==> b.stage==Stage::Inspect)
                        && (a.stage==Stage::Inspect ==> b.stage==Stage::Inspect)
                        && a.stage!=Stage::Armed,
                    Tick::Check=>a.stage==Stage::Inspect && !a.expired
                        && b==if a.signal {a}else{Park{stage:Stage::Armed,..a}},
                    Tick::Enroll=>enroll()(a,b),
                    Tick::Resume=>a.stage==Stage::Sleeping && b==Park{stage:Stage::Inspect,..a},
                    Tick::Expire=>b==Park{expired:true,..a},
                    _=>false,
                }
            } else {e==Tick::Publish || e is Deliver}
        },
    }
}

spec fn cycles()->ActionPred<Run> {
    |s:Run,t:Run|cycle_step(s.state,t.state,t.event)
}
}

verus! {
// Follow one ready generation. The lower bound is the count of
// publications that must have been consumed at the time it returns.
spec fn scheduled_at(g:nat,stage:Stage)->ActionPred<Run> {
    |s:Run,t:Run|s.state.generation@==g && s.state.active@.is_some()
        && ready(stage)(s.state.active@.unwrap()) && match stage {
            Stage::Armed=>t.event==Tick::Enroll,
            Stage::Sleeping=>t.event==Tick::Deliver(g) || t.event==Tick::Resume,
            Stage::Inspect=>t.event==Tick::Finish,
            Stage::Returned=>false,
        }
}
spec fn awaiting(g:nat,n:nat,stage:Stage)->StatePred<Run> {
    |s:Run|s.state.generation@==g && s.state.published@>=n &&
        s.state.active@.is_some() && ready(stage)(s.state.active@.unwrap())
}
spec fn returned(g:nat,n:nat)->StatePred<Run> {
    |s:Run|s.state.taken@>=n &&
        (s.state.generation@>g || (s.state.generation@==g && s.state.active@.is_none()))
}

proof fn advance_cycle(s:Run,t:Run,g:nat,n:nat)
    requires cycles()(s,t),
    ensures returned(g,n)(s) ==> returned(g,n)(t),
        awaiting(g,n,Stage::Armed)(s) ==> awaiting(g,n,Stage::Armed)(t) || awaiting(g,n,Stage::Sleeping)(t),
        awaiting(g,n,Stage::Sleeping)(s) ==> awaiting(g,n,Stage::Sleeping)(t) || awaiting(g,n,Stage::Inspect)(t),
        awaiting(g,n,Stage::Inspect)(s) ==> awaiting(g,n,Stage::Inspect)(t) || returned(g,n)(t),
        awaiting(g,n,Stage::Armed)(s) && scheduled_at(g,Stage::Armed)(s,t) ==> awaiting(g,n,Stage::Sleeping)(t),
        awaiting(g,n,Stage::Sleeping)(s) && scheduled_at(g,Stage::Sleeping)(s,t) ==> awaiting(g,n,Stage::Inspect)(t),
        awaiting(g,n,Stage::Inspect)(s) && scheduled_at(g,Stage::Inspect)(s,t) ==> returned(g,n)(t),
{
    match t.event {
        Tick::Deliver(id)=>{assert(s.state.notices@@.contains_key(id));},
        Tick::Finish=>{assert(t.state.taken@==s.state.published@);},
        _=>{},
    }
}

proof fn ready_cycle(model:TempPred<Run>,g:nat,n:nat)
    requires model.entails(always(lift_action(cycles()))),
        model.entails(weak_fairness(scheduled_at(g,Stage::Armed))),
        model.entails(weak_fairness(scheduled_at(g,Stage::Sleeping))),
        model.entails(weak_fairness(scheduled_at(g,Stage::Inspect))),
    ensures model.entails(lift_state(awaiting(g,n,Stage::Armed)).leads_to(always(lift_state(returned(g,n))))),
        model.entails(lift_state(awaiting(g,n,Stage::Sleeping)).leads_to(always(lift_state(returned(g,n))))),
        model.entails(lift_state(awaiting(g,n,Stage::Inspect)).leads_to(always(lift_state(returned(g,n))))),
{
    let a=awaiting(g,n,Stage::Armed);
    let b=awaiting(g,n,Stage::Sleeping);
    let c=awaiting(g,n,Stage::Inspect);
    let d=returned(g,n);
    let enroll=scheduled_at(g,Stage::Armed);
    let resume=scheduled_at(g,Stage::Sleeping);
    let finish=scheduled_at(g,Stage::Inspect);
    assert forall|s:Run| #[trigger] a(s) implies enabled(enroll)(s) by {
        assert(enroll(s,Run{event:Tick::Enroll,..s}));
    }
    assert forall|s:Run| #[trigger] b(s) implies enabled(resume)(s) by {
        assert(resume(s,Run{event:Tick::Resume,..s}));
    }
    assert forall|s:Run| #[trigger] c(s) implies enabled(finish)(s) by {
        assert(finish(s,Run{event:Tick::Finish,..s}));
    }
    assert forall|s:Run,t:Run| #[trigger] cycles()(s,t) implies {
        &&& a(s) ==> a(t) || b(t)
        &&& b(s) ==> b(t) || c(t)
        &&& c(s) ==> c(t) || d(t)
        &&& a(s) && enroll(s,t) ==> b(t)
        &&& b(s) && resume(s,t) ==> c(t)
        &&& c(s) && finish(s,t) ==> d(t)
        &&& d(s) ==> d(t)
    } by {advance_cycle(s,t,g,n);}
    wf1(model,cycles(),enroll,a,b);
    wf1(model,cycles(),resume,b,c);
    wf1(model,cycles(),finish,c,d);
    leads_to_stable(model,lift_action(cycles()),lift_state(c),lift_state(d));
    leads_to_trans(model,lift_state(b),lift_state(c),always(lift_state(d)));
    leads_to_trans(model,lift_state(a),lift_state(b),always(lift_state(d)));
}
}

verus! {
spec fn prepaid(g:nat,n:nat)->StatePred<Run> {
    |s:Run|s.state.generation@==g && s.state.published@==n &&
        s.state.active@.is_none() && s.state.token()
}
spec fn begin_wait()->ActionPred<Run> {
    |s:Run,t:Run|s.state.active@.is_none() && t.event==Tick::Start
}
proof fn prepaid_progress(model:TempPred<Run>,g:nat,n:nat)
    requires model.entails(always(lift_action(cycles()))),
        model.entails(weak_fairness(begin_wait())),
    ensures model.entails(lift_state(prepaid(g,n)).leads_to(always(lift_state(returned(g+1,n))))),
{
    let p=prepaid(g,n);
    let q=returned(g+1,n);
    assert forall|s:Run| #[trigger] p(s) implies enabled(begin_wait())(s) by {
        assert(begin_wait()(s,Run{event:Tick::Start,..s}));
    }
    assert forall|s:Run,t:Run| #[trigger] cycles()(s,t) implies {
        &&& p(s) ==> p(t) || q(t)
        &&& p(s) && begin_wait()(s,t) ==> q(t)
        &&& q(s) ==> q(t)
    } by {
        advance_cycle(s,t,g+1,n);
        if p(s) && t.event!=Tick::Start {assert(t.state.token());}
    }
    wf1(model,cycles(),begin_wait(),p,q);
    leads_to_stable(model,lift_action(cycles()),lift_state(p),lift_state(q));
}
}
