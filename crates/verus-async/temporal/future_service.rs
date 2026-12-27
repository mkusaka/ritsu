// One never-reused child key. Pop and budget deferral leave the same
// exclusive ready entry. Begin consumes it at the flag-clearing swap.
use vstd::prelude::*;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
enum Entry { Empty, Owed, Queued }
struct Child {
    live:bool,
    polling:bool,
    queued:bool,
    entry:Entry,
    requested:nat,
    covered:nat,
}

spec fn valid(s:Child)->bool {
    &&& s.covered<=s.requested
    &&& !s.live ==> !s.polling && s.queued
    &&& s.live ==> (s.queued==(s.entry!=Entry::Empty)
        && s.queued==(s.covered<s.requested))
}

enum Action { Wake, Publish, Begin, Pending, Finish, Remove, Skip }
spec fn allowed(s:Child,a:Action)->bool {
    match a {
        Action::Wake=>true,
        Action::Publish=>s.entry==Entry::Owed,
        Action::Begin=>s.entry==Entry::Queued && !s.polling
            && (s.live || cfg!(poll_removed_control)),
        Action::Pending|Action::Finish=>s.polling,
        Action::Remove=>s.live && !s.polling,
        Action::Skip=>!s.live && s.entry==Entry::Queued,
    }
}

spec fn update(s:Child,a:Action)->Child {
    match a {
        Action::Wake=>Child{queued:true,requested:s.requested+1,
            entry:if s.queued {s.entry}else{Entry::Owed},..s},
        Action::Publish=>Child{entry:Entry::Queued,..s},
        Action::Begin=>Child{entry:Entry::Empty,queued:false,polling:true,covered:s.requested,..s},
        Action::Pending=>Child{polling:false,..s},
        Action::Finish|Action::Remove=>Child{polling:false,live:false,queued:true,..s},
        Action::Skip=>Child{entry:Entry::Empty,..s},
    }
}

proof fn child_step(s:Child,a:Action)
    requires valid(s),allowed(s,a),
    ensures ({
        let t=update(s,a);
        &&& valid(t)
        &&& !s.live ==> !t.live && !t.polling && a!=Action::Begin
        &&& !s.live && a==Action::Wake ==> t.entry==s.entry && t.queued
        &&& a==Action::Wake && s.polling ==> t.requested>t.covered && t.queued
        &&& a==Action::Pending && s.queued ==> t.queued && t.entry==s.entry
        &&& a!=Action::Begin ==> t.covered==s.covered
        &&& a==Action::Begin ==> t.covered==s.requested && !t.queued
    }),
{}

proof fn inserted()
    ensures valid(Child{live:true,polling:false,queued:true,entry:Entry::Queued,
        covered:0,requested:1}),
{}

spec fn next()->ActionPred<Child> {
    |s:Child,t:Child|s==t || exists|a:Action| allowed(s,a) && t==#[trigger] update(s,a)
}
spec fn done(goal:nat)->StatePred<Child> {
    |s:Child|!s.live || s.covered>=goal
}
spec fn rank(s:Child)->nat {
    if s.polling {3} else if s.entry==Entry::Owed {2} else {1}
}
spec fn service()->ActionPred<Child> {
    |s:Child,t:Child|valid(s) && s.live && s.queued && (
        if s.polling { t==update(s,Action::Pending) || t==update(s,Action::Finish) }
        else if s.entry==Entry::Owed { t==update(s,Action::Publish) }
        else {t==update(s,Action::Begin)})
}
spec fn within(goal:nat,n:nat)->StatePred<Child> {
    |s:Child| done(goal)(s) || (valid(s) && s.requested>=goal && rank(s)<=n)
}

proof fn repoll(model:TempPred<Child>,goal:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(|s:Child|valid(s) && s.requested>=goal)
        .leads_to(lift_state(done(goal)))),
{
    let p=|n:nat|lift_state(within(goal,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(goal,n);
        let b=within(goal,(n-1) as nat);
        assert forall|s:Child| #[trigger] a(s) && !b(s) implies enabled(service())(s) by {
            let action=if s.polling {Action::Pending} else if s.entry==Entry::Owed {
                Action::Publish
            } else {Action::Begin};
            assert(service()(s,update(s,action)));
        }
        let active=|s:Child|a(s) && !b(s);
        assert forall|s:Child,t:Child|active(s) && #[trigger] next()(s,t)
            implies (active(t) || b(t)) && (service()(s,t) ==> b(t)) by {
            if s!=t {
                let action=choose|a:Action|allowed(s,a) && t==#[trigger] update(s,a);
                child_step(s,action);
            }
        }
        wf1(model,next(),service(),active,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(active),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(active).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(active).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    let start=lift_state(|s:Child|valid(s) && s.requested>=goal);
    entails_implies_leads_to(model,start,p(3));
    leads_to_trans(model,start,p(3),p(0));
    entails_implies_leads_to(model,p(0),lift_state(done(goal)));
    leads_to_trans(model,start,p(0),lift_state(done(goal)));
}
}
fn main() {}

// Shared selects one observer. The driver registers before taking a wake,
// remains registered until selected and cannot withdraw during its own poll.
// Waiting excludes a detached selection. Done abstracts both terminal states
// and loss of the final clone. Callback delivery is a fairness premise.
verus! {
struct Relay {
    polling:bool,
    done:bool,
    notified:bool,
    requested:nat,
    covered:nat,
    waiting:nat,
    selected:bool,
}
enum Turn {
    Wake, Register, Refresh, Claim, ClaimNew, Pending, Finish,
    Withdraw, Pass, Abandon,
}
spec fn relay_ok(s:Relay)->bool {
    &&& s.covered<=s.requested
    &&& s.notified==(s.covered<s.requested)
    &&& s.waiting<=u64::MAX
    &&& s.done ==> !s.polling
    &&& s.selected ==> s.notified
    &&& s.notified && s.waiting>0 ==> s.selected
    &&& s.polling && s.notified ==> s.selected
    &&& s.polling && !s.notified ==> s.waiting>0
}
spec fn can(s:Relay,a:Turn)->bool {
    !s.done && match a {
        Turn::Wake=>true,
        Turn::Register=>(s.polling || !s.notified) && s.waiting<u64::MAX,
        Turn::Refresh=>(s.polling || !s.notified) && s.waiting>0,
        Turn::Claim=>!s.polling && s.notified && s.waiting>0,
        Turn::ClaimNew=>!s.polling && s.notified && s.waiting<u64::MAX,
        Turn::Pending|Turn::Finish=>s.polling,
        Turn::Withdraw=>s.waiting>0 && (!s.polling || s.selected || s.waiting>1),
        Turn::Pass=>!s.polling && s.selected,
        Turn::Abandon=>!s.polling,
    }
}
spec fn advance(s:Relay,a:Turn)->Relay {
    match a {
        Turn::Wake=>Relay{notified:true,requested:s.requested+1,
            selected:s.selected || s.waiting>0,
            waiting:if !s.notified && s.waiting>0 {(s.waiting-1) as nat}else{s.waiting},..s},
        Turn::Register=>Relay{waiting:s.waiting+1,..s},
        Turn::Refresh=>s,
        Turn::Claim|Turn::ClaimNew=>Relay{
            waiting:if a==Turn::ClaimNew {s.waiting+1}else{s.waiting},
            notified:false,selected:false,polling:true,covered:s.requested,..s},
        Turn::Pending=>Relay{polling:false,..s},
        Turn::Withdraw=>Relay{waiting:(s.waiting-1) as nat,..s},
        Turn::Pass=>Relay{selected:s.waiting>0 && !cfg!(skip_transfer_control),
            waiting:if s.waiting>0 {(s.waiting-1) as nat}else{0},..s},
        Turn::Finish|Turn::Abandon=>Relay{done:true,polling:false,..s},
    }
}
spec fn relay_rank(s:Relay)->nat {
    if s.polling {(u64::MAX as nat)+3}
    else if s.selected {s.waiting+2}
    else {1}
}
spec fn serves(a:Turn)->bool {
    match a {
        Turn::Pending|Turn::Finish|Turn::Abandon|Turn::Claim|Turn::ClaimNew|Turn::Pass=>true,
        _=>false,
    }
}
proof fn relay_initial()
    ensures relay_ok(Relay{polling:false,done:false,notified:true,requested:1,covered:0,
        waiting:0,selected:false}),
{}
proof fn relay_step(s:Relay,a:Turn)
    requires relay_ok(s),can(s,a),
    ensures ({
        let t=advance(s,a);
        &&& relay_ok(t)
        &&& t.requested>=s.requested
        &&& s.polling ==> a!=Turn::Claim && a!=Turn::ClaimNew
        &&& a==Turn::Wake && s.polling ==> t.covered<t.requested && t.selected
        &&& a==Turn::Pending && s.notified ==> t.selected && !t.polling
        &&& a==Turn::Pass ==> t.notified && (t.selected==(s.waiting>0))
        &&& a==Turn::Claim || a==Turn::ClaimNew ==> !t.notified && t.covered==s.requested
        &&& s.notified && !t.done && t.covered<s.requested ==> relay_rank(t)<=relay_rank(s)
            && (serves(a) ==> relay_rank(t)<relay_rank(s))
    }),
{
    match a {
        Turn::Wake=>{}, Turn::Register=>{}, Turn::Refresh=>{},
        Turn::Claim=>{}, Turn::ClaimNew=>{}, Turn::Pending=>{},
        Turn::Finish=>{}, Turn::Withdraw=>{}, Turn::Pass=>{}, Turn::Abandon=>{},
    }
}
spec fn relay_next()->ActionPred<Relay> {
    |s:Relay,t:Relay|s==t || exists|a:Turn|can(s,a) && t==#[trigger] advance(s,a)
}
spec fn service_turn(s:Relay)->Turn {
    if s.polling {Turn::Pending} else if s.waiting>0 {Turn::Claim} else {Turn::ClaimNew}
}
spec fn relay_service()->ActionPred<Relay> {
    |s:Relay,t:Relay|relay_ok(s) && s.notified &&
        exists|a:Turn|can(s,a) && serves(a) && t==#[trigger] advance(s,a)
}
spec fn received(goal:nat)->StatePred<Relay> {
    |s:Relay|s.done || s.covered>=goal
}

proof fn shared_repoll(model:TempPred<Relay>,goal:nat)
    requires model.entails(always(lift_action(relay_next()))),
        model.entails(weak_fairness(relay_service())),
    ensures model.entails(lift_state(|s:Relay|relay_ok(s) && s.requested>=goal)
        .leads_to(lift_state(received(goal)))),
{
    let within=|n:nat| |s:Relay| received(goal)(s)
        || (relay_ok(s) && s.requested>=goal && relay_rank(s)<=n);
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let b=within((n-1) as nat);
        let active=|s:Relay|within(n)(s) && !b(s);
        assert forall|s:Relay| #[trigger] active(s) implies enabled(relay_service())(s) by {
            assert(can(s,service_turn(s)));
            assert(serves(service_turn(s)));
            assert(relay_service()(s,advance(s,service_turn(s))));
        }
        assert forall|s:Relay,t:Relay|active(s) && #[trigger] relay_next()(s,t)
            implies (active(t) || b(t)) && (relay_service()(s,t) ==> b(t)) by {
            if relay_service()(s,t) {
                let a=choose|a:Turn|can(s,a) && serves(a) && t==#[trigger] advance(s,a);
                relay_step(s,a);
            } else if s!=t {
                let a=choose|a:Turn|can(s,a) && t==#[trigger] advance(s,a);
                relay_step(s,a);
            }
        }
        wf1(model,relay_next(),relay_service(),active,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(active),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(active).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(active).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    let start=lift_state(|s:Relay|relay_ok(s) && s.requested>=goal);
    entails_implies_leads_to(model,start,p((u64::MAX as nat)+3));
    leads_to_trans(model,start,p((u64::MAX as nat)+3),p(0));
    entails_implies_leads_to(model,p(0),lift_state(received(goal)));
    leads_to_trans(model,start,p(0),lift_state(received(goal)));
}
}

// One physical child queue at the owner cuts. The deque may contain
// unrelated keys and late wakes of removed children. The claim in the
// budget guard is still the first logical queue entry.
include!("../../ritsu/proofs/support/future_registry.rs");
include!("../../ritsu/src/future/shared_steps.rs");

macro_rules! check_relay_steps {
    (fn relay_swap<T>($slot:ident:&mut T,$next:ident:T)->T $swap:block
     fn relay_enroll<W>($a:ident:&mut BTreeMap<u64,W>,$i:ident:u64,$w:ident:W)->Option<W> $enroll:block
     fn relay_remove<W>($b:ident:&mut BTreeMap<u64,W>,$k:ident:u64)->Option<W> $remove:block) => {
        verus! {
            fn relay_swap<T>($slot:&mut T,$next:T)->(out:T)
                ensures out==*old($slot),*final($slot)==$next,
            $swap
            fn relay_enroll<W>($a:&mut BTreeMap<u64,W>,$i:u64,$w:W)->(out:Option<W>)
                requires btree_map_wf(old($a)),
                ensures btree_map_wf(final($a)),final($a)@==old($a)@.insert($i,$w),
                    out==if old($a)@.contains_key($i){Some(old($a)@[$i])}else{None},
            $enroll
            fn relay_remove<W>($b:&mut BTreeMap<u64,W>,$k:u64)->(out:Option<W>)
                requires btree_map_wf(old($b)),
                ensures btree_map_wf(final($b)),final($b)@==old($b)@.remove($k),
                    out==if old($b)@.contains_key($k){Some(old($b)@[$k])}else{None},
            $remove
        }
    }
}
relay_steps!(check_relay_steps);
use std::collections::VecDeque;
use vstd::atomic::{PAtomicBool,PermissionBool};

verus! {
struct ChildQueue {
    ready:VecDeque<u64>,
    guard:Option<u64>,
    key:u64,
    flag:PAtomicBool,
    right:Tracked<PermissionBool>,
    child:Ghost<Child>,
}

impl ChildQueue {
    spec fn logical(&self)->Seq<u64> {
        if let Some(k)=self.guard {seq![k]+self.ready@}else{self.ready@}
    }
    spec fn consistent(&self)->bool {
        let s=self.child@;
        let q=self.logical();
        &&& valid(s) && self.flag.id()==self.right@.id() && self.right@.value()==s.queued
        &&& (s.entry==Entry::Queued)==q.contains(self.key)
        &&& forall|i:int,j:int| #![trigger q[i],q[j]]
            0<=i<j<q.len() && q[i]==self.key ==> q[j]!=self.key
        &&& s.entry!=Entry::Empty ==> s.queued
    }
    spec fn same(&self,before:&Self)->bool {
        self.flag.id()==before.flag.id() && self.key==before.key
    }

    fn pop(&mut self)
        requires old(self).consistent(),old(self).guard.is_none(),
        ensures final(self).consistent(),final(self).same(old(self)),
            final(self).logical()==old(self).logical(),final(self).child==old(self).child,
            if old(self).ready@.len()>0 {
                final(self).guard==Some(old(self).ready@[0])
            } else {final(self).guard.is_none()},
    {
        self.guard=pop_child(&mut self.ready);
        assert(self.logical() =~= old(self).logical());
    }

    fn defer(&mut self)
        requires old(self).consistent(),
        ensures final(self).consistent(),final(self).same(old(self)),final(self).guard.is_none(),
            final(self).ready@==old(self).logical(),final(self).child==old(self).child,
    {
        if let Some(child)=self.guard.take() {
            if cfg!(defer_tail_control) {self.ready.push_back(child);}
            else {restore_child(&mut self.ready,child);}
        }
    }

    fn request(&mut self)->(already:bool)
        requires old(self).consistent(),
        ensures final(self).consistent(),final(self).same(old(self)),
            final(self).guard==old(self).guard,final(self).ready@==old(self).ready@,
            already==old(self).child@.queued,
            final(self).child@==update(old(self).child@,Action::Wake),
            final(self).child@.entry==if already {old(self).child@.entry}else{Entry::Owed},
            old(self).guard==Some(old(self).key) ==> already,
    {
        let already=self.flag.swap(Tracked(self.right.borrow_mut()),true);
        proof {
            child_step(self.child@,Action::Wake);
            self.child=Ghost(update(self.child@,Action::Wake));
            if self.guard==Some(self.key) {assert(self.logical()[0]==self.key);}
        }
        already
    }

    fn append(&mut self,k:u64)
        requires old(self).consistent(),k==old(self).key ==> old(self).child@.entry==Entry::Owed,
        ensures final(self).consistent(),final(self).same(old(self)),
            final(self).guard==old(self).guard,final(self).logical()==old(self).logical().push(k),
            final(self).child@==if k==old(self).key {update(old(self).child@,Action::Publish)}
                else {old(self).child@},
    {
        queue_child(&mut self.ready,k);
        proof {
            let q=old(self).logical();
            assert(self.logical() =~= q.push(k));
            if k==self.key {
                child_step(self.child@,Action::Publish);
                self.child=Ghost(update(self.child@,Action::Publish));
                assert(!q.contains(k));
                assert(self.logical()[q.len() as int]==k);
            } else {
                assert(self.logical().contains(self.key)==q.contains(self.key)) by {
                    if self.logical().contains(self.key) {
                        let i=choose|i:int|0<=i<self.logical().len() && self.logical()[i]==self.key;
                        assert(i<q.len() && q[i]==self.key);
                    }
                    if q.contains(self.key) {
                        let i=choose|i:int|0<=i<q.len() && q[i]==self.key;
                        assert(self.logical()[i]==self.key);
                    }
                }
            }
            assert forall|i:int,j:int| #![trigger self.logical()[i],self.logical()[j]]
                0<=i<j<self.logical().len() && self.logical()[i]==self.key implies self.logical()[j]!=self.key by {
                assert(q[i]==self.key);
                if j<q.len() {assert(q[j]!=self.key);}
            }
        }
    }
}
}

verus! {
impl ChildQueue {
    spec fn tracks<T>(&self,m:&BTreeMap<u64,T>)->bool {
        self.consistent() && btree_map_wf(m) &&
            m@.contains_key(self.key)==(self.child@.live && !self.child@.polling)
    }

    fn initial<T>(key:u64,v:T)->(out:(ChildQueue,BTreeMap<u64,T>))
        ensures out.0.tracks(&out.1),out.0.guard.is_none(),out.0.key==key,
            out.1@==Map::<u64,T>::empty().insert(key,v),
            out.0.ready@==seq![key],out.1@.contains_pair(key,v),out.0.child@.requested==1,
    {
        let mut children=BTreeMap::new();
        let mut ready=VecDeque::new();
        let (flag,right)=PAtomicBool::new(true);
        children.insert(key,v);
        assert(children@ =~= Map::<u64,T>::empty().insert(key,v));
        queue_child(&mut ready,key);
        let child=Ghost(Child{live:true,polling:false,queued:true,entry:Entry::Queued,
            requested:1,covered:0});
        assert(ready@ =~= seq![key]);
        assert(ready@[0]==key);
        assert(ready@.contains(key));
        (Self{ready,guard:None,key,flag,right,child},children)
    }

    // Membership is tested before clearing the queued bit. Stale
    // notifications of a removed key do not start another poll.
    fn claim_child<T>(&mut self,m:&mut BTreeMap<u64,T>)->(out:Option<T>)
        requires old(self).tracks(old(m)),old(self).guard==Some(old(self).key),!old(self).child@.polling,
        ensures final(self).tracks(final(m)),final(self).same(old(self)),
            final(self).guard.is_none(),final(self).ready@==old(self).ready@,
            final(m)@==old(m)@.remove(old(self).key),
            if old(self).child@.live {
                &&& out==Some(old(m)@[old(self).key])
                &&& final(self).child@==update(old(self).child@,Action::Begin)
                &&& final(self).child@.covered==old(self).child@.requested
            } else {
                out.is_none() && final(self).child@==update(old(self).child@,Action::Skip)
            },
    {
        let k=self.guard.take().unwrap();
        proof {
            let q=old(self).logical();
            assert(q[0]==k);
            assert(q.contains(k));
            assert(!self.ready@.contains(k)) by {
                if self.ready@.contains(k) {
                    let i=choose|i:int|0<=i<self.ready@.len() && self.ready@[i]==k;
                    assert(q[i+1]==k);
                }
            }
            assert forall|i:int,j:int| #![trigger self.ready@[i],self.ready@[j]]
                0<=i<j<self.ready@.len() && self.ready@[i]==k implies self.ready@[j]!=k by {}
        }
        if !m.contains_key(&k) {
            proof {
                child_step(self.child@,Action::Skip);
                self.child=Ghost(update(self.child@,Action::Skip));
                assert(m@.remove(k) =~= m@);
            }
            return None;
        }
        let was=self.flag.swap(Tracked(self.right.borrow_mut()),false);
        assert(was);
        proof {
            child_step(self.child@,Action::Begin);
            self.child=Ghost(update(self.child@,Action::Begin));
        }
        m.remove(&k)
    }

    fn complete_child<T>(&mut self,m:&mut BTreeMap<u64,T>,entry:Option<T>)
        requires old(self).tracks(old(m)),old(self).child@.polling,
        ensures final(self).tracks(final(m)),final(self).same(old(self)),
            final(self).logical()==old(self).logical(),final(self).guard==old(self).guard,
            if let Some(v)=entry {
                &&& final(m)@==old(m)@.insert(old(self).key,v)
                &&& final(self).child@==update(old(self).child@,Action::Pending)
                &&& old(self).child@.requested>old(self).child@.covered ==> final(self).child@.queued
            } else {final(m)@==old(m)@ && final(self).child@==update(old(self).child@,Action::Finish)},
    {
        if let Some(v)=entry {
            let prev=m.insert(self.key,v);
            assert(prev.is_none());
            proof {
                child_step(self.child@,Action::Pending);
                self.child=Ghost(update(self.child@,Action::Pending));
            }
        } else {
            let _=self.flag.swap(Tracked(self.right.borrow_mut()),true);
            proof {
                child_step(self.child@,Action::Finish);
                self.child=Ghost(update(self.child@,Action::Finish));
            }
        }
    }

    fn remove_child<T>(&mut self,m:&mut BTreeMap<u64,T>)->(out:T)
        requires old(self).tracks(old(m)),old(self).child@.live,!old(self).child@.polling,
        ensures final(self).tracks(final(m)),final(self).same(old(self)),out==old(m)@[old(self).key],
            final(m)@==old(m)@.remove(old(self).key),
            final(self).child@==update(old(self).child@,Action::Remove),
            final(self).logical()==old(self).logical(),final(self).guard==old(self).guard,
    {
        let removed=m.remove(&self.key).unwrap();
        let _=self.flag.swap(Tracked(self.right.borrow_mut()),true);
        proof {
            child_step(self.child@,Action::Remove);
            self.child=Ghost(update(self.child@,Action::Remove));
        }
        removed
    }
}
}

verus! {
impl ChildQueue {
    // An earlier child may complete, be removed or wake again. A new
    // publication by that child is represented separately by append.
    fn pass_peer(&mut self)->(out:u64)
        requires old(self).consistent(),old(self).guard.is_some(),old(self).guard!=Some(old(self).key),
        ensures final(self).consistent(),final(self).same(old(self)),final(self).guard.is_none(),
            out==old(self).guard.unwrap(),final(self).child==old(self).child,
            final(self).logical()==old(self).logical().drop_first(),
    {
        let other=self.guard.take().unwrap();
        proof {
            let a=old(self).logical();
            let b=self.logical();
            assert(a[0]==other);
            assert(b =~= a.drop_first());
            if a.contains(self.key) {
                let i=choose|i:int|0<=i<a.len() && a[i]==self.key;
                assert(i>0 && b[i-1]==self.key);
            }
            if b.contains(self.key) {
                let j=choose|j:int|0<=j<b.len() && b[j]==self.key;
                assert(a[j+1]==self.key);
            }
            assert forall|i:int,j:int| #![trigger b[i],b[j]] 0<=i<j<b.len() && b[i]==self.key
                implies b[j]!=self.key by {
                assert(a[i+1]==self.key && a[j+1]!=self.key);
            }
        }
        other
    }
}

// A peer appends after the first pop. The parent then unwinds at the
// checkpoint. The restored child is first, coalesces its wake and receives
// a second wake inside the poll. Either remove before repoll or consume
// the same pointer in a second poll. The stale key must be skipped.
fn through_deferral<T>(value:T,remove:bool)->(out:T)
    ensures out==value,
{
    let (ptr,owner)=vstd::simple_pptr::PPtr::new(value);
    let (mut queue,mut children)=ChildQueue::initial(1,ptr);
    queue.pop();
    queue.append(2);
    let already=queue.request();
    assert(already);
    queue.defer();
    assert(queue.ready@ =~= seq![1u64,2u64]);
    queue.pop();
    let entry=queue.claim_child(&mut children).unwrap();
    assert(entry==ptr);
    let again=queue.request();
    assert(!again);
    queue.complete_child(&mut children,Some(entry));
    queue.append(1);
    assert(queue.ready@ =~= seq![2u64,1u64]);
    queue.pop();
    let _=queue.pass_peer();
    assert(queue.ready@ =~= seq![1u64]);
    let result=if remove {
        let owned=queue.remove_child(&mut children);
        queue.pop();
        let stale=queue.claim_child(&mut children);
        assert(stale.is_none());
        owned
    } else {
        queue.pop();
        let owned=queue.claim_child(&mut children).unwrap();
        assert(queue.child@.covered==queue.child@.requested);
        queue.complete_child(&mut children,None);
        owned
    };
    assert(!queue.child@.live && !queue.child@.polling);
    result.into_inner(owner)
}
}

use vstd::std_specs::iter::IteratorSpec;


verus! {
// Active (non-terminal) map cuts. The selected clone's entry has
// already left the map. The unique active driver may not withdraw.
spec fn aligned<W>(q:Map<u64,W>,driver:Option<u64>,chosen:Option<u64>,s:Relay)->bool {
    &&& relay_ok(s) && !s.done && s.waiting==q.dom().len()
    &&& s.selected==chosen.is_some()
    &&& chosen.is_some() ==> !q.contains_key(chosen.unwrap())
    &&& s.polling ==> driver.is_some() && if s.notified {
        chosen==driver
    } else {q.contains_key(driver.unwrap())}
}

// first_key_value is projected to the first key of the same ordered map.
// Only membership and non-emptiness matter to this rank.
fn relay_first<W>(q:&BTreeMap<u64,W>)->(out:Option<u64>)
    requires btree_map_wf(q),
    ensures match out {
        Some(id)=>q@.contains_key(id),
        None=>q@==Map::<u64,W>::empty(),
    },
{
    let keys=q.keys();
    let ghost seq=keys.remaining();
    proof {
        assert(key_obeys_cmp_spec::<u64>());
        assert(seq.unref().to_set()==q@.dom());
        if seq.len()>0 {
            assert(seq.unref().to_set().contains(seq.unref()[0]));
        } else {
            assert(seq.unref() =~= Seq::<u64>::empty());
            assert(q@ =~= Map::<u64,W>::empty());
        }
    }
    let mut it=keys;
    match it.next() {Some(id)=>Some(*id),None=>None}
}

// On a fresh wake or a selected withdrawal, remove exactly one real
// observer if available. A repeated wake keeps the outstanding choice.
fn relay_detach<W>(q:&mut BTreeMap<u64,W>,driver:Option<u64>,chosen:&mut Option<u64>,
    pass:bool,notified:&mut bool,Ghost(s):Ghost<Relay>)->(out:Option<W>)
    requires btree_map_wf(old(q)),aligned(old(q)@,driver,*old(chosen),s),
        *old(notified)==s.notified,pass ==> can(s,Turn::Pass),
    ensures btree_map_wf(final(q)),*final(notified),
        aligned(final(q)@,driver,*final(chosen),advance(s,if pass {Turn::Pass}else{Turn::Wake})),
        match out {
            Some(w)=>final(chosen).is_some() && ({
                let id=final(chosen).unwrap();
                old(q)@.contains_key(id) && w==old(q)@[id] && final(q)@==old(q)@.remove(id)
                && (driver.is_some() && old(q)@.contains_key(driver.unwrap()) ==> *final(chosen)==driver)
            }),
            None=>final(q)@==old(q)@ && (s.notified && !pass || s.waiting==0),
        },
{
    proof {
        if pass {relay_step(s,Turn::Pass);} else {relay_step(s,Turn::Wake);}
    }
    if pass { *chosen=None; }
    else if relay_swap(notified,true) {return None;}
    let id=match driver {
        Some(k) if q.contains_key(&k)=>k,
        _=>match relay_first(q) {
            None=>{
                assert(q@.dom() =~= Set::<u64>::empty());
                return None;
            }
            Some(k)=>k,
        },
    };
    *chosen=Some(id);
    let out=relay_remove(q,id);
    assert(q@.dom() =~= old(q)@.dom().remove(id));
    out
}
}

verus! {
// Concurrent busy peers can only register. An idle claim installs its
// identity first, so the next Wake removes the driver's observation.
fn relay_register<W>(q:&mut BTreeMap<u64,W>,driver:&mut Option<u64>,chosen:&mut Option<u64>,
    id:u64,waker:W,busy:bool,notified:&mut bool,Ghost(s):Ghost<Relay>)->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),aligned(old(q)@,*old(driver),*old(chosen),s),
        *old(notified)==s.notified,busy==s.polling,busy ==> *old(driver)!=Some(id),
        !old(q)@.contains_key(id) ==> s.waiting<u64::MAX,
    ensures btree_map_wf(final(q)),out.0==(!busy && s.notified),
        out.0 ==> *final(driver)==Some(id) && final(chosen).is_none(),
        !out.0 ==> *final(driver)==*old(driver) && *final(chosen)==*old(chosen),
        final(q)@==old(q)@.insert(id,waker),
        out.1==if old(q)@.contains_key(id) {Some(old(q)@[id])}else{None},
        ({
            let prior=old(q)@.contains_key(id);
            let a=if out.0 {if prior {Turn::Claim}else{Turn::ClaimNew}}
                else {if prior {Turn::Refresh}else{Turn::Register}};
            &&& can(s,a)
            &&& *final(notified)==advance(s,a).notified
            &&& aligned(final(q)@,*final(driver),*final(chosen),advance(s,a))
        }),
{
    let old_waker=relay_enroll(q,id,waker);
    let began=!busy && relay_swap(notified,false);
    if began {
        *driver=Some(id);
        *chosen=None;
    }
    proof {
        let prior=old(q)@.contains_key(id);
        assert(q@.dom() =~= old(q)@.dom().insert(id));
        let a=if began {if prior {Turn::Claim}else{Turn::ClaimNew}}
            else {if prior {Turn::Refresh}else{Turn::Register}};
        if prior { assert(old(q)@.dom().len()>0); }
        relay_step(s,a);
    }
    (began,old_waker)
}

// Remove first, as in Relay::leave. On the forwarding path the clone is
// absent from waiting, hence there is no old waker destructor ahead of
// the successor's callback. Other withdrawals cannot lose the selection.
fn relay_leave<W>(q:&mut BTreeMap<u64,W>,driver:Option<u64>,chosen:&mut Option<u64>,id:u64,
    notified:&mut bool,Ghost(s):Ghost<Relay>)->(out:(Option<W>,Option<W>))
    requires btree_map_wf(old(q)),aligned(old(q)@,driver,*old(chosen),s),
        *old(notified)==s.notified,s.polling ==> driver!=Some(id),
    ensures btree_map_wf(final(q)),*final(notified)==s.notified,
        if *old(chosen)==Some(id) {
            out.0.is_none() && out.1.is_some()==(s.waiting>0) &&
            aligned(final(q)@,driver,*final(chosen),advance(s,Turn::Pass))
        } else {
            out.1.is_none() && *final(chosen)==*old(chosen) &&
            aligned(final(q)@,driver,*final(chosen),
                if old(q)@.contains_key(id) {advance(s,Turn::Withdraw)}else{s})
        },
{
    let prior=relay_remove(q,id);
    if *notified && *chosen==Some(id) {
        assert(q@ =~= old(q)@);
        if cfg!(lose_selection_control) {return (prior,None);}
        let next=relay_detach(q,driver,chosen,true,notified,Ghost(s));
        (prior,next)
    } else {
        proof {
            if old(q)@.contains_key(id) {
                assert(q@.dom() =~= old(q)@.dom().remove(id));
                if s.polling && !s.selected {
                    assert(q@.contains_key(driver.unwrap()));
                    assert(q@.dom().len()>0);
                }
                relay_step(s,Turn::Withdraw);
            } else {
                assert(q@ =~= old(q)@);
            }
        }
        (prior,None)
    }
}
}

verus! {
// At Ready or unwind the driver still holds its unique poll. If the
// final poll self-woke, only that driver's key can already be detached.
// All other registered keys owe a callback or an explicit withdrawal.
proof fn publish_relay<W>(q:Map<u64,W>,driver:u64,chosen:Option<u64>,s:Relay)
    requires aligned(q,Some(driver),chosen,s),s.polling,
    ensures advance(s,Turn::Finish).done,relay_ok(advance(s,Turn::Finish)),
        chosen.is_some() ==> chosen==Some(driver) && !q.contains_key(driver),
        q.contains_key(driver)==!s.notified,
        q.remove(driver).dom()==q.dom().remove(driver),
{
    relay_step(s,Turn::Finish);
    assert(q.remove(driver).dom() =~= q.dom().remove(driver));
}

// No new observer is inserted after publishing Done or Panicked. Before
// wake_all takes the map, a late wake can still remove the driver's key.
// A peer can also leave, subtracting only its own callback obligation.
fn terminal_remove<W>(q:&mut BTreeMap<u64,W>,driver:u64,id:u64,Ghost(owed):Ghost<Map<u64,W>>)
    ->(old_waker:Option<W>)
    requires btree_map_wf(old(q)),owed==old(q)@.remove(driver),
    ensures btree_map_wf(final(q)),final(q)@==old(q)@.remove(id),
        final(q)@.remove(driver)==owed.remove(id),
        id==driver ==> final(q)@.remove(driver)==owed,
        id!=driver ==> old_waker==if owed.contains_key(id){Some(owed[id])}else{None},
{
    let old_waker=relay_remove(q,id);
    assert(q@.remove(driver) =~= owed.remove(id));
    if id==driver { assert(owed.remove(id) =~= owed); }
    old_waker
}

fn terminal_batch<W>(q:&mut BTreeMap<u64,W>,driver:u64,Ghost(owed):Ghost<Map<u64,W>>)
    ->(batch:BTreeMap<u64,W>)
    requires btree_map_wf(old(q)),owed==old(q)@.remove(driver),
    ensures btree_map_wf(final(q)),btree_map_wf(&batch),final(q)@==Map::<u64,W>::empty(),
        batch@==old(q)@,batch@.remove(driver)==owed,
{
    relay_swap(q,BTreeMap::new())
}

// Project one visit of the consuming iterator. The driver registration
// is retired, every other returned registration is dispatched.
fn terminal_visit<W>(batch:&mut BTreeMap<u64,W>,driver:u64,Ghost(owed):Ghost<Map<u64,W>>)
    ->(item:Option<(u64,W,bool)>)
    requires btree_map_wf(old(batch)),owed==old(batch)@.remove(driver),
    ensures btree_map_wf(final(batch)),match item {
        None=>owed==Map::<u64,W>::empty() && final(batch)@==Map::<u64,W>::empty(),
        Some((id,wake,dispatch))=>old(batch)@.contains_key(id) && old(batch)@[id]==wake
            && final(batch)@==old(batch)@.remove(id)
            && final(batch)@.dom().len()+1==old(batch)@.dom().len()
            && dispatch==owed.contains_key(id)
            && final(batch)@.remove(driver)==owed.remove(id),
    },
{
    match relay_first(batch) {
        None=>{assert(owed =~= Map::<u64,W>::empty());None},
        Some(id)=>{
            let wake=batch.remove(&id).unwrap();
            assert(batch@.dom() =~= old(batch)@.dom().remove(id));
            assert(batch@.remove(driver) =~= owed.remove(id));
            Some((id,wake,id!=driver))
        }
    }
}
}

verus! {
impl ChildQueue {
    fn publish_parent<W>(&mut self,parent:&mut Option<W>)->(out:Option<W>)
        requires old(self).consistent(),old(self).child@.entry==Entry::Owed,
            old(self).guard.is_none(),
        ensures final(self).consistent(),final(self).same(old(self)),
            final(self).child@==update(old(self).child@,Action::Publish),
            final(self).guard.is_none(),
            final(self).ready@==old(self).ready@.push(old(self).key),
            out==*old(parent),final(parent).is_none(),
    {
        let key=self.key;
        self.append(key);
        take_parent(parent)
    }

    // Project VecDeque::clear to an empty logical deque. No live entry
    // remains, but the retiring child may still owe an earlier append.
    fn clear_parent<T,W>(&mut self,m:&BTreeMap<u64,T>,parent:&mut Option<W>)->(out:Option<W>)
        requires old(self).tracks(m),m@==Map::<u64,T>::empty(),
            !old(self).child@.live,old(self).guard.is_none(),
        ensures out==*old(parent),final(parent).is_none(),
            final(self).tracks(m),final(self).same(old(self)),final(self).guard.is_none(),
            final(self).ready@.len()==0,
            final(self).child@==if old(self).child@.entry==Entry::Queued {
                update(old(self).child@,Action::Skip)
            } else { old(self).child@ },
    {
        self.ready=VecDeque::new();
        proof {
            if self.child@.entry==Entry::Queued {
                child_step(self.child@,Action::Skip);
                self.child=Ghost(update(self.child@,Action::Skip));
            }
            assert(!self.ready@.contains(self.key));
        }
        take_parent(parent)
    }
}

// A publication started before retirement can reach the queue after
// clearing. It cannot poll a removed child. Later requests cannot start
// another publication, even if the original entry has already drained.
fn final_child<T,W>(child:T,waker:W,woke:bool,appended:bool)->(out:(T,W))
    ensures out==(child,waker),
{
    let (mut queue,mut registry)=ChildQueue::initial(1,child);
    queue.pop();
    let entry=queue.claim_child(&mut registry).unwrap();
    assert(registry@ =~= Map::<u64,T>::empty());
    let mut parent=None;
    let prior=register_parent(&mut parent,waker);
    assert(prior.is_none());
    let mut dispatched=None;
    if woke {
        let prior=queue.request();
        assert(!prior);
        if appended {dispatched=queue.publish_parent(&mut parent);}
    }
    queue.complete_child(&mut registry,None);
    let retired=queue.clear_parent(&registry,&mut parent);
    let late=queue.request();
    assert(late && parent.is_none());
    if woke && !appended {
        let stale_parent=queue.publish_parent(&mut parent);
        assert(stale_parent.is_none() && queue.ready@[0]==1);
        queue.pop();
        let stale=queue.claim_child(&mut registry);
        assert(stale.is_none());
    }
    match dispatched {
        Some(w)=>{assert(retired.is_none());(entry,w)}
        None=>(entry,retired.unwrap()),
    }
}
}

verus! {
// The exclusive borrow of a single suspended wait prevents another
// registration. Publication and the cancellation destructor both take
// the parent under the same lock. Neither can consume the other's right.
fn cancel_parent_wait<T,W>(child:T,waker:W,first:bool)->(out:(T,W))
    ensures out==(child,waker),
{
    let (mut queue,mut registry)=ChildQueue::initial(4,child);
    queue.pop();
    let entry=queue.claim_child(&mut registry).unwrap();
    queue.complete_child(&mut registry,Some(entry));
    let mut parent=Some(waker);
    let already=queue.request();
    assert(!already);
    let retired=if first {take_parent(&mut parent)}else{None};
    let dispatched=queue.publish_parent(&mut parent);
    let retired=if first {retired}else{take_parent(&mut parent)};
    assert(parent.is_none() && queue.ready@[0]==4);
    queue.pop();
    let value=queue.claim_child(&mut registry).unwrap();
    match dispatched {
        Some(w)=>{assert(!first && retired.is_none());(value,w)}
        None=>{assert(first);(value,retired.unwrap())}
    }
}
}

verus! {
// F and V are the pinned child and cached output handles respectively.
// The driver can move F out only on a successful notification claim.
enum DriverSlot<F,V> { Idle(F), Polling, Done(V), Panicked }

fn claim_idle<F,V,W>(slot:&mut DriverSlot<F,V>,q:&mut BTreeMap<u64,W>,
    driver:&mut Option<u64>,chosen:&mut Option<u64>,id:u64,waker:W,notified:&mut bool,
    Ghost(s):Ghost<Relay>)->(out:(Option<F>,Option<W>))
    requires (*old(slot)) is Idle,!s.polling,
        btree_map_wf(old(q)),aligned(old(q)@,*old(driver),*old(chosen),s),
        *old(notified)==s.notified,!old(q)@.contains_key(id) ==> s.waiting<u64::MAX,
    ensures btree_map_wf(final(q)),final(q)@==old(q)@.insert(id,waker),
        out.1==if old(q)@.contains_key(id){Some(old(q)@[id])}else{None},
        !*final(notified),out.0.is_some()==s.notified,
        if s.notified {
            *old(slot)==DriverSlot::<F,V>::Idle(out.0.unwrap())
            && *final(slot)==DriverSlot::<F,V>::Polling
            && *final(driver)==Some(id) && final(chosen).is_none()
        } else { *final(slot)==*old(slot) },
{
    let (began,old_waker)=relay_register(q,driver,chosen,id,waker,false,notified,Ghost(s));
    let child=if began && !cfg!(skip_driver_claim_control) {
        match relay_swap(slot,DriverSlot::Polling) {
            DriverSlot::Idle(f)=>Some(f),
            _=>{assert(false);None}
        }
    } else {None};
    (child,old_waker)
}

// Wake, refresh and withdrawal may occur during a poll, so use the
// current relay alignment at publication rather than the claim snapshot.
fn publish_driver<F,V,W>(slot:&mut DriverSlot<F,V>,next:DriverSlot<F,V>,
    q:&BTreeMap<u64,W>,driver:u64,chosen:Option<u64>,Ghost(s):Ghost<Relay>)
    requires *old(slot)==DriverSlot::<F,V>::Polling,!(next is Polling),
        aligned(q@,Some(driver),chosen,s),s.polling,
    ensures *final(slot)==next,
        if (next is Idle) {
            aligned(q@,Some(driver),chosen,advance(s,Turn::Pending))
        } else {
            advance(s,Turn::Finish).done && relay_ok(advance(s,Turn::Finish))
            && (chosen.is_some() ==> chosen==Some(driver) && !q@.contains_key(driver))
        },
{
    let prior=relay_swap(slot,next);
    assert(prior is Polling);
    proof {
        if (next is Idle) {
            relay_step(s,Turn::Pending);
        } else {
            publish_relay(q@,driver,chosen,s);
        }
    }
}
}

verus! {
// Stable retain is projected onto the key sequence. Compare the input
// and output after restricting both to two arbitrary surviving keys.
// Equality for every pair preserves multiplicity and relative order.
spec fn restrict_ready(ids:Seq<u64>,live:Set<u64>)->Seq<u64>
    decreases ids.len(),
{
    if ids.len()==0 {Seq::<u64>::empty()}
    else {
        let tail=restrict_ready(ids.drop_first(),live);
        if live.contains(ids[0]) {seq![ids[0]]+tail} else {tail}
    }
}

proof fn retain_order(ids:Seq<u64>,live:Set<u64>,keys:Set<u64>)
    requires keys.subset_of(live),
    ensures restrict_ready(restrict_ready(ids,live),keys)==restrict_ready(ids,keys),
        live.is_empty() ==> restrict_ready(ids,live)==Seq::<u64>::empty(),
    decreases ids.len(),
{
    reveal_with_fuel(restrict_ready,2);
    if ids.len()>0 {
        let tail=ids.drop_first();
        retain_order(tail,live,keys);
        if live.contains(ids[0]) {
            let rest=restrict_ready(tail,live);
            let kept=seq![ids[0]]+rest;
            assert(kept[0]==ids[0]);
            assert(kept.drop_first() =~= rest);
            assert(restrict_ready(kept,keys)==if keys.contains(ids[0]) {
                seq![ids[0]]+restrict_ready(rest,keys)
            }else{restrict_ready(rest,keys)});
        } else {
            assert(!keys.contains(ids[0]));
        }
    }
}
}
