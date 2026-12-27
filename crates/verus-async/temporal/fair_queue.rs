// Open bounded queue from first registration. Count live keys up to
// the target and follow the selection phase of the oldest live ticket.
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
        &&& q.live.contains(q.head)
        &&& forall|k:u128| #[trigger] q.live.contains(k) ==> q.head<=k<=q.target
        &&& covers(q.live.difference(q.selected),q.selected,demand(q.writer,q.available as nat))
    }
}

spec fn step(s:Prefix,t:Prefix,input:Event)->bool {
    &&& valid(s) && valid(t)
    &&& s.target==t.target && s.writer==t.writer
    // Surviving reservations persist. Selection can be consumed only by
    // that owner's poll or cancellation, including while quota defers it.
    &&& s.live.contains(s.target) && s.live==t.live ==> {
        &&& s.overdue.contains(s.head) ==> t.overdue.contains(s.head)
        &&& s.selected.contains(s.head) && input!=Event::Poll(s.head)
            ==> cfg!(forget_selection) || t.selected.contains(s.head)
    }
    &&& if !s.live.contains(s.target) {
        !t.live.contains(t.target)
    } else {
        match input {
            Event::Supply=>t.live==s.live && t.available>s.available,
            Event::Poll(k)=>s.selected.contains(k) && (
                if s.available>ahead(s.overdue,k).len() {
                    t.live==s.live.remove(k) && t.available+1==s.available
                } else {
                    &&& t.live==s.live && t.available==s.available
                    &&& cfg!(skip_reservation) || t.overdue.contains(k)
                }
            ),
            Event::Cancel(k)=>s.live.contains(k) && t.live==s.live.remove(k)
                && t.available==s.available,
            Event::Later=>t.live==s.live && t.available+1==s.available
                && (cfg!(steal_overdue) || s.available>s.overdue.len()),
            Event::Other=>t.live==s.live && t.available==s.available,
        }
    }
}

// These projections retain younger map entries. The finite prefix is
// fixed by the ticket, not by the current population of the queue.
fn first_loss<W>(waiting:&mut BTreeMap<u128,W>,id:u128,wake:W,
    Ghost(q):Ghost<Prefix>)->(after:Ghost<Prefix>)
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,q.selected.contains(id),q.available==0,
        !old(waiting)@.contains_key(id),
    ensures btree_map_wf(final(waiting)),
        final(waiting)@==old(waiting)@.insert(id,wake),
        step(q,after@,Event::Poll(id)),after@.overdue.contains(id),
        !after@.selected.contains(id),
{
    let (forward,marked)=restore_retry(waiting,id,wake,0,Ghost(q.overdue));
    assert(forward.is_none());
    let ghost t=Prefix{overdue:marked@,selected:q.selected.remove(id),..q};
    assert(t.overdue.subset_of(t.live));
    assert(t.selected.subset_of(t.live));
    assert(valid(t));
    Ghost(t)
}

fn first_supply<W>(waiting:&mut BTreeMap<u128,W>,id:u128,
    Ghost(q):Ghost<Prefix>)->(out:(W,Ghost<Prefix>))
    requires btree_map_wf(old(waiting)),valid(q),q.live.contains(q.target),
        q.head==id,!q.selected.contains(id),q.available==0,
        old(waiting)@.contains_key(id),
        forall|k:u128| #[trigger] old(waiting)@.contains_key(k) ==> id<=k,
    ensures btree_map_wf(final(waiting)),
        out.0==old(waiting)@[id],final(waiting)@==old(waiting)@.remove(id),
        step(q,out.1@,Event::Supply),out.1@.selected.contains(id),
{
    assert(!Map::<u128,W>::empty().contains_key(id));
    let (ticket,wake)=extract(waiting).unwrap();
    assert(ticket==id);
    let ghost t=Prefix{selected:q.selected.insert(id),available:1,..q};
    proof {
        assert(t.selected.subset_of(t.live));
        let sleepers=t.live.difference(t.selected);
        assert forall|k:u128| #[trigger] sleepers.contains(k) implies
            1<=ahead(t.selected,k).len() by {
            assert(q.live.contains(k));
            assert(id<k);
            assert(ahead(t.selected,k).contains(id));
        }
        assert(valid(t));
    }
    (wake,Ghost(t))
}

spec fn queue_next()->ActionPred<Turn> {
    |s:Turn,t:Turn|step(s.q,t.q,t.last)
}

spec fn done()->StatePred<Turn> {
    |s:Turn|!s.q.live.contains(s.q.target)
}

spec fn phase(q:Prefix)->nat {
    if q.overdue.contains(q.head) {
        if q.available==0 {1nat} else {0nat}
    } else if q.selected.contains(q.head) {2nat} else {3nat}
}

spec fn remaining(s:Turn)->nat {
    if done()(s) {0nat}
    else {4*s.q.live.len()+phase(s.q)}
}

spec fn role(s:Turn)->Role {
    if done()(s) {Role::Done}
    else if phase(s.q)==1 || phase(s.q)==3 {Role::Supply}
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

proof fn selected_head(q:Prefix)
    requires valid(q),q.live.contains(q.target),
    ensures q.available>0 ==> q.selected.contains(q.head),
{
    if q.available>0 {
        assert forall|k:u128| #[trigger] q.selected.contains(k) implies q.head<=k by {
            assert(q.live.contains(k));
        }
        oldest_selected(q.live.difference(q.selected),q.selected,q.head,q.writer,q.available as nat);
    }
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
        selected_head(s.q);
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
            selected_head(t.q);
            if s.q.overdue.contains(s.q.head) {
                assert(s.q.overdue.len()>0);
            }
        }
    }
    if !done()(t) {assert(t.q.live.len()>0);}
}

proof fn registered_ticket_resolves(model:TempPred<Turn>)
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
