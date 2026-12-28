// Every call of the lock for readers and writers that waits and is not dropped gets its share
// in the end, also a writer among endless readers. This takes the rank of proofs/rwlock.rs,
// which every critical section of the lock keeps or lowers.
include!("../../ritsu/proofs/rwlock.rs");
mod progress { include!("role_progress.rs"); }
use progress::Duties;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
// One call, from its first pending poll on.
enum Call {
    Waiting(nat),
    // It holds its share, and nobody has polled it since.
    Served,
    Entered,
}
enum Role {
    // Somebody who holds a share. waiting_has_a_holder shows that there is one.
    Holder,
    Caller,
}

spec fn view<W,V>(l:Lock<W,V>,id:u128)->Call {
    if l.queue@.contains_key(id) {Call::Waiting(rank(l,id))} else {Call::Served}
}
// The end of a share of another call, or the poll of a call that was served.
spec fn service()->ActionPred<Call> {
    |s:Call,t:Call|match (s,t) {
        (Call::Waiting(n),Call::Waiting(m))=>m<n,
        (Call::Waiting(_),Call::Served)=>true,
        (Call::Served,Call::Entered)=>true,
        (Call::Entered,Call::Entered)=>true,
        _=>false,
    }
}
// What all others do, such as a new call, a poll, or a call that gives up.
spec fn step()->ActionPred<Call> {
    |s:Call,t:Call|s==t || service()(s,t) || match (s,t) {
        (Call::Waiting(n),Call::Waiting(m))=>m<=n,
        _=>false,
    }
}
spec fn left(s:Call)->nat {
    match s {Call::Waiting(n)=>n+2,Call::Served=>1,Call::Entered=>0}
}
spec fn duties()->Duties<Call,Role> {
    Duties{
        next:step(),service:service(),rank:|s:Call|left(s),
        role:|s:Call|if s is Served {Role::Caller} else {Role::Holder},
    }
}

// Fairness asks that a holder returns its share again and again, and that a call that was
// woken is polled. Nobody has to be fair to this call in particular.
proof fn eventually_entered(model:TempPred<Call>)
    requires model.entails(always(lift_action(step()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(|s:Call|true).leads_to(always(lift_state(|s:Call|s is Entered)))),
{
    let d=duties();
    assert forall|s:Call| #[trigger] enabled(d.service)(s) by {
        let t=match s {Call::Waiting(_)=>Call::Served,_=>Call::Entered};
        assert(service()(s,t));
    }
    assert(d.valid());
    d.settle(model,|s:Call|true,|s:Call|s is Entered);
}

// The critical sections of the lock are such steps.
fn holder_returns<W,V>(l:&mut Lock<W,V>,write:bool,guard:&mut Option<V>,Ghost(name):Ghost<int>,
    Ghost(target):Ghost<u128>)->(woken:Vec<W>)
    requires old(l).valid(),old(l).held@.contains_key(name),old(l).held@[name]==write,
        !old(l).cloned@.contains(name),
        write ==> old(l).value.is_none() && old(guard).is_some(),
    ensures final(l).valid(),step()(view(*old(l),target),view(*final(l),target)),
        old(l).queue@.contains_key(target) ==> service()(view(*old(l),target),view(*final(l),target)),
{
    let woken=release(l,write,guard,Ghost(name));
    proof {
        if l.queue@.contains_key(target) {assert(old(l).queue@.contains_key(target));}
    }
    woken
}

fn other_gives_up<W,V>(l:&mut Lock<W,V>,ticket:&mut Option<u128>,write:bool,Ghost(target):Ghost<u128>)
    ->(out:(Vec<W>,Option<W>))
    requires old(l).valid(),owns(*old(l),*old(ticket),write),old(ticket).is_some(),
        *old(ticket)!=Some(target),
        !old(l).queue@.contains_key(old(ticket).unwrap()) && write ==> old(l).value.is_some(),
    ensures final(l).valid(),step()(view(*old(l),target),view(*final(l),target)),
{
    let ghost before=*l;
    let out=cancel(l,ticket,write);
    proof {
        if l.queue@.contains_key(target) {assert(before.queue@.contains_key(target));}
    }
    out
}

fn other_polls<W,V>(l:&mut Lock<W,V>,ticket:&mut Option<u128>,write:bool,observer:W,
    Ghost(target):Ghost<u128>)->(out:(bool,Option<W>,Ghost<int>))
    requires old(l).valid(),owns(*old(l),*old(ticket),write),
        old(ticket).is_none() ==> old(l).next<u128::MAX,target<old(l).next,
    ensures final(l).valid(),step()(view(*old(l),target),view(*final(l),target)),
{
    poll(l,ticket,write,observer)
}

// A call that was served enters with its next poll. Before that, a poll does nothing.
fn caller_polls<W,V>(l:&mut Lock<W,V>,ticket:&mut Option<u128>,write:bool,observer:W)
    ->(out:(bool,Option<W>,Ghost<int>))
    requires old(l).valid(),owns(*old(l),*old(ticket),write),old(ticket).is_some(),
    ensures final(l).valid(),
        view(*old(l),old(ticket).unwrap()) is Served ==> out.0,
        !out.0 ==> view(*old(l),old(ticket).unwrap())==view(*final(l),old(ticket).unwrap()),
{
    poll(l,ticket,write,observer)
}
}
