#![feature(proc_macro_hygiene)]
include!("../../ritsu/proofs/inline_event.rs");
#[path = "../../ritsu-tls/src/stream/steps.rs"]
mod steps;
#[path = "../../ritsu-tls/src/stream/output.rs"]
mod output;
#[path = "../../ritsu-tls/src/stream/send_slot.rs"]
mod send_slot;
#[path = "shared/poll.rs"]
mod poll;
use poll::{Outcome, Reason, Sample};
use std::task::Poll;

verus! {
// A prefix outranks a later interruption. A zero-width read is not an EOF probe.
fn read_cut<E,S:steps::Source<E>>(s:&mut S, dst:&mut [u8], Ghost(action):Ghost<poll::Use>) {
    let (result,_) = steps::read(s,dst);
    proof {
        let (interrupted,registered) = steps::suspension(*s);
        let sample = if steps::history(*s).len() > steps::history(*old(s)).len() { Sample::Input }
            else if result is Pending {
                Sample::Pending(if interrupted { Reason::Interrupted } else { Reason::Waiting },registered)
            } else if (match result { Poll::Ready(Ok(_)) => true, _ => false }) && dst.len() > 0 && steps::confirmed(*s) {
                Sample::ConfirmedEmpty
            } else { Sample::Failed };
        let report = match result {
            Poll::Ready(Ok(n)) if n > 0 => Outcome::Input,
            Poll::Ready(Ok(_)) if dst.len() > 0 => Outcome::Empty,
            _ => Outcome::Unknown,
        };
        assert(poll::checked(steps::current(*old(s)),sample,report));
        poll::safety(steps::current(*old(s)),sample,report,action);
        assert(action != poll::Use::Retry && poll::permits(report,action) ==>
            dst.len() > 0 && steps::confirmed(*s) && steps::clean(*s));
    }
}

// Sending::drop closes a synchronous push loan before the poll can suspend.
fn return_loan<G:send_slot::Gate>(gate:&mut G, loan:&mut Option<G::Sender>)
    requires !send_slot::locked(*old(gate)), send_slot::state(*old(gate)).available.is_none(), old(loan).is_some(),
{
    send_slot::release(gate,loan);
    assert(poll::returned(*old(loan),send_slot::state(*gate).available,*loan));
}

// PollState owns the read registration, not the socket. A selected listener
// is already absent. An inline or overflow registration must be detached.
fn return_registration<W>(head:&mut Head<W>,tail:&mut Tail<W>,id:u128)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@), id < u128::MAX,
{
    let old_waker = cancel_event(head,tail,id);
    assert(poll::returned(members(*old(head),old(tail)@).get(id),old_waker,members(*head,tail@).get(id)));
}
}
