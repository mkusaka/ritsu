// The two lock intervals of Acquire::poll_grant and the drop cut. The
// second starts afresh: even cloning a waker may have run user code.
include!("../../ritsu/proofs/credit.rs");
#[path = "shared/poll.rs"]
mod poll;
use poll::{Outcome, Reason, Sample};

verus! {
fn first_lock<W>(free:&mut usize,wake:W,exhausted:bool) {
    if needs_budget(None,*free) && exhausted {
        assert(*free > 0 && *free == *old(free));
        assert(poll::checked(wake,Sample::Pending(Reason::Interrupted,Some(wake)),Outcome::Unknown));
    } else if take_signal(free) {
        assert(*free+1 == *old(free) && !exhausted);
        assert(poll::checked(wake,Sample::Input,Outcome::Input));
    } else {
        assert(*free == 0); // Fall through to cloning, not Pending.
    }
}

fn acquire<W>(q:&mut BTreeMap<u128,W>, next:&mut u128, ticket:&mut Option<u128>,
    free:&mut usize, wake:W, exhausted:bool, Ghost(live):Ghost<Set<u128>>, Ghost(held):Ghost<nat>,
    cap:usize, Ghost(action):Ghost<poll::Use>)
    requires btree_map_wf(old(q)), *old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
{
    let ghost available = if ticket.is_some() { !in_queue(q@,*ticket) } else { *free > 0 };
    if exhausted && needs_budget(*ticket,*free) {
        // defer commits this self-wake after unlocking, not a queue registration.
        assert(available && ticket.is_none());
        assert(poll::checked(wake,Sample::Pending(Reason::Interrupted,Some(wake)),Outcome::Unknown));
        return;
    }
    let (ready,_) = attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap);
    proof {
        let sample = if available { Sample::Input }
            else { Sample::Pending(Reason::Waiting,q@.get(ticket.unwrap())) };
        let report = if ready { Outcome::Input } else { Outcome::Unknown };
        assert(poll::checked(wake,sample,report));
        assert(report == Outcome::Unknown ==> *free == *old(free));
        poll::safety(wake,sample,report,action);
        assert(action != poll::Use::Retry ==> !poll::permits(report,action));
    }
}

// Selection may have raced any suspension. The ticket identifies the
// reserved permit: cancellation must refund it or hand it to a successor.
fn abandon_acquire<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,next:u128,
    cap:usize,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>)
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
{
    let ghost reserved = if in_queue(q@,*ticket) { None } else { *ticket };
    if ticket.is_some() {
        let (_,forward) = drop_credit(q,ticket,free,next,cap,Ghost(live),Ghost(held));
        proof {
            let refund = if *free == *old(free)+1 || forward.is_some() { *old(ticket) } else { None };
            assert(poll::returned(reserved,refund,*ticket));
        }
    } else {
        assert(poll::returned(reserved,None,*ticket));
    }
}
}
