// One slow-path park. The sleeping mutex excludes a notifier between
// the consumer's final WAITING check and atomic condvar enrollment.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/parker.rs");

verus! {
enum Stage { Inspect, Armed, Sleeping, Returned }
struct Park {
    stage:Stage,
    signal:bool,
    debt:bool,
    expired:bool,
}

spec fn valid(s:Park)->bool {
    &&& s.debt ==> s.signal
    &&& s.signal && (s.stage==Stage::Armed || s.stage==Stage::Sleeping) ==> s.debt
    &&& s.stage==Stage::Returned ==> !s.signal
}

spec fn advertise(s:Park,t:Park)->bool {
    s.stage!=Stage::Returned && t==Park{signal:true,debt:s.debt || !s.signal,..s}
}

// The consumer holds the sleeping mutex in Armed. Notification must
// wait until atomic enrollment releases it. A producer that observes
// SIGNAL can coalesce without notifying a second time.
spec fn notify(s:Park,t:Park)->bool {
    s.debt && s.stage!=Stage::Armed && t==Park{
        stage:if s.stage==Stage::Sleeping {Stage::Inspect} else {s.stage},
        debt:false,..s
    }
}
spec fn enroll()->ActionPred<Park>{
    |s:Park,t:Park|s.stage==Stage::Armed && t==Park{stage:Stage::Sleeping,..s}
}
spec fn finish()->ActionPred<Park>{
    |s:Park,t:Park|s.stage==Stage::Inspect && (s.signal || s.expired)
        && t==Park{stage:Stage::Returned,signal:false,debt:false,..s}
}
spec fn resume()->ActionPred<Park>{
    |s:Park,t:Park|s.stage==Stage::Sleeping &&
        (notify(s,t) || (s.expired && t==Park{stage:Stage::Inspect,..s}))
}
spec fn next()->ActionPred<Park>{
    |s:Park,t:Park| {
        ||| s==t
        ||| advertise(s,t)
        ||| notify(s,t)
        ||| t==Park{expired:true,..s}
        ||| s.stage==Stage::Inspect && !s.signal && !s.expired && t==Park{stage:Stage::Armed,..s}
        ||| enroll()(s,t)
        ||| s.stage==Stage::Sleeping && t==Park{stage:Stage::Inspect,..s}
        ||| finish()(s,t)
    }
}
spec fn ready(stage:Stage)->StatePred<Park>{
    |s:Park|valid(s) && s.stage==stage && (s.signal || s.expired)
}
spec fn done()->StatePred<Park>{
    |s:Park|valid(s) && s.stage==Stage::Returned
}

proof fn inductive(s:Park,t:Park)
    requires valid(s),next()(s,t),
    ensures valid(t),
{}

proof fn progress(model:TempPred<Park>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(enroll())),model.entails(weak_fairness(resume())),
        model.entails(weak_fairness(finish())),
    ensures model.entails(lift_state(ready(Stage::Armed)).leads_to(lift_state(done()))),
        model.entails(lift_state(ready(Stage::Sleeping)).leads_to(lift_state(done()))),
        model.entails(lift_state(ready(Stage::Inspect)).leads_to(lift_state(done()))),
{
    let a=ready(Stage::Armed);
    let b=ready(Stage::Sleeping);
    let c=ready(Stage::Inspect);
    assert forall|s:Park| #[trigger] a(s) implies enabled(enroll())(s) by {
        assert(enroll()(s,Park{stage:Stage::Sleeping,..s}));
    }
    assert forall|s:Park| #[trigger] b(s) implies enabled(resume())(s) by {
        let t=Park{stage:Stage::Inspect,debt:false,..s};
        assert(resume()(s,t));
    }
    assert forall|s:Park| #[trigger] c(s) implies enabled(finish())(s) by {
        assert(finish()(s,Park{stage:Stage::Returned,signal:false,debt:false,..s}));
    }
    wf1(model,next(),enroll(),a,b);
    wf1(model,next(),resume(),b,c);
    wf1(model,next(),finish(),c,done());
    leads_to_trans(model,lift_state(b),lift_state(c),lift_state(done()));
    leads_to_trans(model,lift_state(a),lift_state(b),lift_state(done()));
}

spec fn signal_word(s:Park)->u8 {
    if s.stage==Stage::Returned {IDLE} else if s.signal {SIGNAL} else {WAITING}
}

fn claim_cut(word:&PAtomicU8,Tracked(perm):Tracked<&mut vstd::atomic::PermissionU8>)->(ready:bool)
    requires word.id()==old(perm).id(),old(perm).value()==IDLE || old(perm).value()==SIGNAL,
    ensures word.id()==final(perm).id(),ready==(old(perm).value()==SIGNAL),
        final(perm).value()==if ready {IDLE} else {WAITING},
{
    let previous=word.fetch_sub_wrapping(Tracked(perm),1);
    consumed(previous)
}

fn publish_cut(word:&PAtomicU8,Tracked(perm):Tracked<&mut vstd::atomic::PermissionU8>,Ghost(s):Ghost<Park>)
    ->(owes:bool)
    requires word.id()==old(perm).id(),old(perm).value()==signal_word(s),valid(s),s.stage!=Stage::Returned,
    ensures word.id()==final(perm).id(),owes==!s.signal,
        ({
            let t=Park{signal:true,debt:s.debt || owes,..s};
            advertise(s,t) && valid(t) && final(perm).value()==signal_word(t) && ready(s.stage)(t)
        }),
{
    let previous=word.swap(Tracked(perm),SIGNAL);
    must_notify(previous)
}

fn finish_cut(word:&PAtomicU8,Tracked(perm):Tracked<&mut vstd::atomic::PermissionU8>,Ghost(s):Ghost<Park>)
    ->(got:bool)
    requires word.id()==old(perm).id(),old(perm).value()==signal_word(s),ready(Stage::Inspect)(s),
    ensures word.id()==final(perm).id(),got==s.signal,!got ==> s.expired,
        ({
            let t=Park{stage:Stage::Returned,signal:false,debt:false,..s};
            finish()(s,t) && done()(t) && final(perm).value()==signal_word(t)
        }),
{
    let previous=word.swap(Tracked(perm),IDLE);
    consumed(previous)
}
}

verus! {
// The sleeping mutex protects the load-to-enrollment interval. A wake
// after this load cannot retire its obligation until the wait releases
// that mutex. A timeout event can still race the final signal swap.
fn inspect_cut(word:&PAtomicU8,Tracked(perm):Tracked<&vstd::atomic::PermissionU8>,Ghost(s):Ghost<Park>)
    ->(wait:bool)
    requires word.id()==perm.id(),perm.value()==signal_word(s),
        valid(s),s.stage==Stage::Inspect,!s.expired,
    ensures wait==!s.signal, !wait ==> ready(Stage::Inspect)(s),
        wait ==> ({
            let t=Park{stage:Stage::Armed,..s};
            next()(s,t) && valid(t)
        }),
{
    word.load(Tracked(perm))==WAITING
}

proof fn notify_exclusion(s:Park,t:Park)
    requires valid(s),s.stage==Stage::Armed,s.debt,
    ensures !notify(s,t),
{}
}
