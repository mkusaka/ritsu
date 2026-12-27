//! One admission publisher, one ticket publisher and a common park token.
//! Publish through the same queue and rescan latch used by the workers.
#![forbid(unsafe_code)]
use loom::sync;
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, Thread},
};

include!("../../src/runtime/rescan.rs");

#[allow(dead_code)]
mod tickets {
    include!("../../../verus-memory/src/tickets.rs");
}

#[test]
fn admission_and_ticket_can_share_one_park_token() {
    loom::model(|| {
        let signal = Arc::new(Rescan {
            owner: thread::current(),
            requested: AtomicBool::new(false),
        });
        let (ready, mut ticket) = tickets::channel();
        let sender = signal.clone();
        let submit = thread::spawn(move || sender.publish());
        let sender = signal.clone();
        let wake = thread::spawn(move || {
            ready.try_send((tickets::CAPACITY - 1) as u8).unwrap();
            sender.owner.unpark();
        });
        let mut admitted = false;
        loop {
            admitted |= signal.take();
            if ticket.try_recv().is_ok() {
                // After any tick, poll both sources again before parking.
                if admitted {
                    break;
                }
                while !signal.take() {
                    thread::park();
                }
                break;
            }
            thread::park();
        }
        submit.join().unwrap();
        wake.join().unwrap();
    });
}
