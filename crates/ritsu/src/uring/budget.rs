use super::{Driver, Progress, Staging};
use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

#[path = "../ring_budget_steps.rs"]
mod ring_budget_steps;
pub(super) use ring_budget_steps::valid_depth;
use ring_budget_steps::{refund_slots, settle_charge, take_slots};

/// A shared ceiling on outstanding request slots across native drivers.
/// Each driver reserves its full capacity. Closing a handle, timing out
/// or disconnecting a reply cannot return the reservation. A missing
/// terminal witness or owner unwind can consume it permanently.
///
/// This limits slots, not bytes, threads or the size of individual buffers.
/// Drivers created outside this budget are independent.
#[derive(Clone)]
pub struct RingBudget(Arc<Mutex<usize>>);

// Drop never restores credit. Only setup failure or a proven terminal
// cut can authorize refund. A lost owner therefore fails closed.
pub(super) struct Charge {
    budget: RingBudget,
    slots: usize,
}

impl Charge {
    fn refund(self) {
        refund_slots(&mut self.budget.0.lock().unwrap(), self.slots);
    }
}

impl RingBudget {
    /// Create a budget of this many request slots.
    pub fn new(slots: usize) -> Self {
        Self(Arc::new(Mutex::new(slots)))
    }

    /// Slots not reserved by a driver at the time of the call.
    pub fn available(&self) -> usize {
        *self.0.lock().unwrap()
    }

    pub(super) fn reserve(&self, slots: usize) -> io::Result<Charge> {
        if !valid_depth(slots) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if !take_slots(&mut self.0.lock().unwrap(), slots) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(Charge {
            budget: self.clone(),
            slots,
        })
    }

    /// Return WouldBlock before starting a worker if capacity is exhausted.
    /// Setup errors return all reserved slots. The stall timeout and
    /// staging policy follow [Driver::with_staging].
    pub fn open(
        &self,
        capacity: usize,
        timeout: Option<Duration>,
        staging: Staging,
    ) -> io::Result<Driver> {
        let charge = self.reserve(capacity)?;
        match Driver::with_staging(capacity, timeout, staging) {
            Err(e) => {
                charge.refund();
                Err(e)
            }
            Ok(driver) => {
                // No handle has escaped and no request can have been sent.
                driver.recovery.0.status.lock().unwrap().charge = Some(Box::new(charge));
                Ok(driver)
            }
        }
    }
}

impl Progress {
    pub(super) fn settle(&mut self) {
        let pending = self.details.map(|d| d.status.unresolved);
        let _ = settle_charge(&mut self.charge, self.exited, pending, |charge| {
            charge.refund()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uring::{ExitGuard, Recovery, RecoveryStatus};
    use std::thread;

    fn pending(budget: &RingBudget) -> (Recovery, ExitGuard, RecoveryStatus) {
        let recovery = Recovery::default();
        recovery.0.status.lock().unwrap().charge = Some(Box::new(budget.reserve(3).unwrap()));
        let guard = ExitGuard {
            recovery: recovery.clone(),
            result: Err(io::ErrorKind::TimedOut),
        };
        let status = RecoveryStatus {
            batch: 3,
            consumed: 1,
            unresolved: 1,
            deferred: true,
            drain_armed: true,
            retired_by_drain: 0,
        };
        recovery.report(status);
        (
            recovery,
            guard,
            RecoveryStatus {
                unresolved: 0,
                retired_by_drain: 1,
                ..status
            },
        )
    }

    #[test]
    fn exit_and_failed_setup_between_retirement_callbacks() {
        use std::future::Future;
        use std::task::{Context, Wake, Waker};

        struct Attempt {
            budget: RingBudget,
            exit: Mutex<Option<ExitGuard>>,
            depth: usize,
            fail: bool,
            log: Arc<Mutex<Vec<(usize, bool)>>>,
            kept: Mutex<Option<Charge>>,
        }

        impl Wake for Attempt {
            fn wake(self: Arc<Self>) {
                let exit = self.exit.lock().unwrap().take();
                drop(exit);
                let charge = self.budget.reserve(self.depth).ok();
                self.log
                    .lock()
                    .unwrap()
                    .push((self.depth, charge.is_some()));
                if self.fail {
                    charge.unwrap().refund();
                    panic!("observer failed after setup rollback");
                }
                *self.kept.lock().unwrap() = charge;
            }
        }

        let budget = RingBudget::new(4);
        let other = budget.reserve(1).unwrap();
        let (recovery, guard, done) = pending(&budget);
        let mut exit = Some(guard);
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut callbacks = Vec::new();
        let mut waits = Vec::new();
        for (i, depth) in [3, 3, 2, 2, 1].into_iter().enumerate() {
            let callback = Arc::new(Attempt {
                budget: budget.clone(),
                exit: Mutex::new(if i == 1 { exit.take() } else { None }),
                depth,
                fail: i == 1,
                log: log.clone(),
                kept: Mutex::new(None),
            });
            let waker = Waker::from(callback.clone());
            let mut cx = Context::from_waker(&waker);
            let mut wait = Box::pin(recovery.wait_for_retirement());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            callbacks.push(callback);
            waits.push(wait);
        }
        recovery.report(done);
        recovery.report(done);
        let expected = [(3, false), (3, true), (2, true), (2, false), (1, true)];
        assert_eq!(*log.lock().unwrap(), expected);
        assert_eq!(budget.available(), 0);
        for wait in &mut waits {
            let mut cx = Context::from_waker(Waker::noop());
            assert!(wait.as_mut().poll(&mut cx).is_ready());
        }
        for callback in callbacks {
            let kept = callback.kept.lock().unwrap().take();
            if let Some(charge) = kept {
                charge.refund();
            }
        }
        assert_eq!(budget.available(), 3);
        other.refund();
        assert_eq!(budget.available(), 4);
    }

    #[test]
    fn retirement_callback_can_reuse_only_exited_capacity() {
        use std::future::Future;
        use std::task::{Context, Wake, Waker};

        struct Replace(RingBudget, Mutex<Option<Charge>>);
        impl Wake for Replace {
            fn wake(self: Arc<Self>) {
                *self.1.lock().unwrap() = self.0.reserve(3).ok();
            }
        }

        for early_exit in [false, true] {
            let budget = RingBudget::new(4);
            let other = budget.reserve(1).unwrap();
            let (recovery, guard, done) = pending(&budget);
            let mut exit = Some(guard);
            let callback = Arc::new(Replace(budget.clone(), Mutex::new(None)));
            let waker = Waker::from(callback.clone());
            let mut cx = Context::from_waker(&waker);
            let mut wait = std::pin::pin!(recovery.wait_for_retirement());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            if early_exit {
                drop(exit.take());
            }
            assert_eq!(budget.available(), 0);
            recovery.report(done);
            assert!(wait.as_mut().poll(&mut cx).is_ready());
            let replacement = callback.1.lock().unwrap().take();
            assert_eq!(replacement.is_some(), early_exit);
            assert_eq!(budget.available(), 0);
            drop(exit);
            recovery.report(done);
            if let Some(charge) = replacement {
                assert_eq!(budget.available(), 0);
                charge.refund();
            }
            assert_eq!(budget.available(), 3);
            other.refund();
            assert_eq!(budget.available(), 4);
        }
    }

    #[test]
    fn terminal_and_exit_must_both_arrive() {
        for first in [false, true] {
            let budget = RingBudget::new(4);
            let other = budget.clone();
            let (recovery, guard, terminal) = pending(&budget);
            if first {
                recovery.report(terminal);
            }
            assert_eq!(other.available(), 1);
            assert!(
                matches!(other.open(2,None,Staging::Eager),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
            );
            drop(guard);
            if !first {
                assert_eq!(other.available(), 1);
                recovery.report(terminal);
            }
            assert_eq!(budget.available(), 4);
            recovery.report(terminal);
            assert_eq!(budget.available(), 4);
        }
    }

    #[test]
    fn every_exit_cut_preserves_other_reservations_and_refunds_once() {
        // Include duplicate reports both before and after retirement.
        for exit_at in 0..=6 {
            let budget = RingBudget::new(5);
            let other = budget.reserve(2).unwrap();
            let (recovery, guard, terminal) = pending(&budget);
            let mut owner = Some(guard);
            for i in 0..=6 {
                if exit_at == i {
                    drop(owner.take());
                }
                let done = i >= 3;
                let status = if done {
                    terminal
                } else {
                    RecoveryStatus {
                        unresolved: 1,
                        retired_by_drain: 0,
                        ..terminal
                    }
                };
                recovery.observe(status, Some(i > 0));
                let released = done && i >= exit_at;
                assert_eq!(budget.available(), if released { 3 } else { 0 });
                assert_eq!(recovery.snapshot(), Some(status));
            }
            let replacement = budget.reserve(3).unwrap();
            recovery.report(terminal);
            assert_eq!(budget.available(), 0);
            other.refund();
            assert_eq!(budget.available(), 2);
            replacement.refund();
            assert_eq!(budget.available(), 5);
        }
    }

    #[test]
    fn racing_retirement_and_exit_refund_once() {
        let budget = RingBudget::new(3);
        let (recovery, guard, terminal) = pending(&budget);
        let worker = thread::spawn(move || drop(guard));
        recovery.report(terminal);
        worker.join().unwrap();
        assert_eq!(budget.available(), 3);
    }

    #[test]
    fn lost_witness_and_owner_unwind_fail_closed() {
        let budget = RingBudget::new(6);
        let (recovery, guard, _) = pending(&budget);
        drop(guard);
        drop(recovery);
        assert_eq!(budget.available(), 3);
        let (recovery, guard, terminal) = pending(&budget);
        assert!(thread::spawn(move || {
            let _guard = guard;
            panic!("owner failed")
        })
        .join()
        .is_err());
        recovery.report(terminal);
        drop(recovery);
        assert_eq!(budget.available(), 0);
    }

    #[test]
    fn invalid_depth_precedes_exhaustion_and_never_debits() {
        for available in [0, 256, usize::MAX] {
            let budget = RingBudget::new(available);
            for slots in [0, 257, usize::MAX] {
                let error = budget.reserve(slots).err().unwrap();
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
                assert_eq!(budget.available(), available);
            }
            for slots in [1, 256] {
                match budget.reserve(slots) {
                    Ok(charge) => {
                        assert_eq!(budget.available(), available - slots);
                        charge.refund();
                    }
                    Err(error) => {
                        assert!(available < slots);
                        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                    }
                }
                assert_eq!(budget.available(), available);
            }
        }
    }

    #[test]
    fn invalid_setup_refunds_capacity() {
        let budget = RingBudget::new(3);
        assert!(budget.open(0, None, Staging::Eager).is_err());
        assert!(budget
            .open(3, Some(Duration::ZERO), Staging::OnDemand)
            .is_err());
        assert_eq!(budget.available(), 3);
    }
}
