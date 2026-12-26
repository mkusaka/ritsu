//! Admission runs on the same thread as the ticket executor. The thread
//! park token doubles as a notification for published tickets and rescans.
use super::{dispatch, Dispatch, Owner, Spawner};
use crate::ticket_executor::TicketExecutor;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Wake, Waker},
    thread::{self, Thread},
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

pub(super) fn drive(owner: Owner, id: usize, pool: Spawner) {
    let mut executor = TicketExecutor::with_capacity(pool.capacity);
    let signal = Arc::new(Rescan {
        requested: AtomicBool::new(false),
        owner: thread::current(),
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
            thread::park();
        }
    }
}
