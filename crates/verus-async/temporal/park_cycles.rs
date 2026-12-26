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
        ensures final(self).inv(),final(self).keeps(old(self)),got==old(self).token(),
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
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).token(),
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
        ensures final(self).inv(),final(self).keeps(old(self)),got==old(self).token(),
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
        ensures final(self).inv(),final(self).keeps(old(self)),wait==!old(self).token(),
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
        ensures final(self).inv(),final(self).keeps(old(self)),final(self).active@==Some(t),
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
