// Open bounded queue. Once the fixed ticket is overdue, newer traffic
// consumes only surplus capacity. Count only live keys up to that ticket.
include!("../../ritsu/proofs/fair_channel.rs");
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress { include!("role_progress.rs"); }

verus! {
struct Prefix {
    target:u128,
    writer:bool,
    live:Set<u128>,
    overdue:Set<u128>,
    selected:Set<u128>,
    available:usize,
    head:u128,
}
enum Event { Supply, Poll(u128), Cancel(u128), Later, Other }
struct Turn { q:Prefix,last:Event }
enum Role { Supply, Owner(u128), Done }

spec fn valid(q:Prefix)->bool {
    &&& q.overdue.subset_of(q.live)
    &&& q.selected.subset_of(q.live)
    &&& q.live.contains(q.target) ==> {
        &&& q.overdue.contains(q.target)
        &&& q.live.contains(q.head)
        &&& forall|k:u128| #[trigger] q.live.contains(k) ==> q.head<=k<=q.target
        &&& covers(q.live.difference(q.selected),q.selected,demand(q.writer,q.available as nat))
    }
}

spec fn step(s:Prefix,t:Prefix,input:Event)->bool {
    &&& valid(s) && valid(t)
    &&& s.target==t.target && s.writer==t.writer
    &&& if !s.live.contains(s.target) {
        !t.live.contains(t.target)
    } else {
        match input {
            Event::Supply=>t.live==s.live && t.available>s.available,
            Event::Poll(k)=>s.selected.contains(k) && (
                if s.available>ahead(s.overdue,k).len() {
                    t.live==s.live.remove(k) && t.available+1==s.available
                } else {t.live==s.live && t.available==s.available}
            ),
            Event::Cancel(k)=>s.live.contains(k) && t.live==s.live.remove(k)
                && t.available==s.available,
            Event::Later=>t.live==s.live && t.available+1==s.available
                && (cfg!(steal_overdue) || s.available>=ahead(s.overdue,s.target).len()+2),
            Event::Other=>t.live==s.live && t.available==s.available,
        }
    }
}

spec fn queue_next()->ActionPred<Turn> {
    |s:Turn,t:Turn|step(s.q,t.q,t.last)
}

spec fn done()->StatePred<Turn> {
    |s:Turn|!s.q.live.contains(s.q.target)
}

spec fn remaining(s:Turn)->nat {
    if done()(s) {0nat}
    else {2*s.q.live.len() + if s.q.available==0 {1nat} else {0nat}}
}

spec fn role(s:Turn)->Role {
    if done()(s) {Role::Done}
    else if s.q.available==0 {Role::Supply}
    else {Role::Owner(s.q.head)}
}

spec fn service()->ActionPred<Turn> {
    |s:Turn,t:Turn|match role(s) {
        Role::Supply=>t.last==Event::Supply,
        Role::Owner(k)=>t.last==Event::Poll(k) || (cfg!(ignore_retry) && t.last==Event::Other),
        Role::Done=>true,
    }
}

spec fn duties()->progress::Duties<Turn,Role> {
    progress::Duties{next:queue_next(),service:service(),
        role:|s:Turn|role(s),rank:|s:Turn|remaining(s)}
}

proof fn descent(s:Turn,t:Turn)
    requires queue_next()(s,t),
    ensures remaining(t)<=remaining(s),
        service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s),
        remaining(s)==remaining(t) ==> role(s)==role(t),
        done()(s)==(remaining(s)==0),done()(t)==(remaining(t)==0),
{
    if !done()(s) {
        assert(s.q.live.len()>0);
        if s.q.available>0 {
            let q=s.q;
            assert forall|k:u128| #[trigger] q.selected.contains(k) implies q.head<=k by {
                assert(q.live.contains(k));
            }
            oldest_selected(q.live.difference(q.selected),q.selected,q.head,q.writer,q.available as nat);
            assert(q.selected.contains(q.head));
        }
        assert(ahead(s.q.overdue,s.q.head) =~= Set::empty());
        match t.last {
            Event::Poll(k)=>{assert(s.q.live.contains(k));},
            Event::Cancel(k)=>{assert(s.q.live.contains(k));},
            _=>{},
        }
        if s.q.live==t.q.live {
            assert(s.q.live.contains(t.q.head));
            assert(t.q.live.contains(s.q.head));
            assert(s.q.head==t.q.head);
        }
    }
    if !done()(t) {assert(t.q.live.len()>0);}
}

proof fn overdue_ticket_resolves(model:TempPred<Turn>)
    requires model.entails(always(lift_action(queue_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(|s:Turn|!done()(s)).leads_to(always(lift_state(done())))),
{
    assert forall|s:Turn| #[trigger] enabled(service())(s) by {
        let last=match role(s) {
            Role::Owner(k)=>Event::Poll(k),
            Role::Supply=>Event::Supply,
            Role::Done=>Event::Other,
        };
        assert(service()(s,Turn{last,..s}));
    }
    assert forall|s:Turn,t:Turn| #[trigger] queue_next()(s,t) implies {
        &&& remaining(t)<=remaining(s)
        &&& service()(s,t) && remaining(s)>0 ==> remaining(t)<remaining(s)
        &&& remaining(s)==remaining(t) ==> role(s)==role(t)
        &&& done()(s)==(remaining(s)==0) && done()(t)==(remaining(t)==0)
    } by {descent(s,t);}
    duties().settle(model,|s:Turn|!done()(s),done());
}
}
