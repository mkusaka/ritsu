//! Admission runs on the same thread as the ticket executor. The thread
//! park token doubles as a notification for published tickets and rescans.
// The included handshake calls the type it unparks Thread.
use super::sleeper::{Sleeper, Unparker as Thread};
use super::{dispatch, Dispatch, Owner, Spawner};
use crate::{io::worker::Driver, ticket_executor::TicketExecutor};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Wake, Waker},
};

include!("rescan.rs");

impl Wake for Rescan {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.publish();
    }
}

pub(super) fn drive(owner: Owner, id: usize, pool: Spawner, driver: Option<Driver>) {
    let mut sleeper = Sleeper::new(driver);
    let mut executor = TicketExecutor::woken_by(pool.capacity, sleeper.unparker());
    let signal = Arc::new(Rescan {
        requested: AtomicBool::new(false),
        owner: sleeper.unparker(),
    });
    let waiter = Waker::from(signal.clone());
    let mut rescan = true;
    loop {
        // Atomic swap also consumes any notification preceding this scan.
        if signal.take() || rescan {
            rescan = false;
            match dispatch(&owner, id, Some(&pool), &waiter, executor.available() != 0) {
                Dispatch::Stop => break,
                Dispatch::Wait => {}
                Dispatch::Admit(entry, more) => {
                    // Sole owner. No other installer can race dispatch.
                    assert!(match entry.job {
                        super::Submission::Separate(job) =>
                            executor.try_spawn_pinned(Box::into_pin(job)),
                        super::Submission::Inline(job) => executor.try_spawn_inline(job),
                    });
                    rescan = more;
                }
            }
        }
        // A readiness callback may have blocked across shutdown.
        if sleeper.pass() && owner.0.lock().unwrap().closed {
            break;
        }
        let saturated = executor.available() == 0;
        if executor.try_tick() {
            // A reservation can be released while the physical slot is
            // quarantined. Draining that ticket must also retry admission.
            rescan |= saturated && executor.available() != 0;
            continue;
        }
        // No user code between the final checks and park. Both publishers
        // leave a park token if they race this transition.
        if !rescan {
            sleeper.park();
        }
    }
}
