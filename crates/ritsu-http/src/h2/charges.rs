//! Shared by the driver and the bounded atomic model.
use super::{ledger, settlement, AtomicUsize, Budget, Relaxed};
use ledger::Counter;
use std::sync::Arc;

pub(super) struct Tally<'a>(pub(super) &'a AtomicUsize);
impl Counter for Tally<'_> {
    fn claim(&mut self, n: usize, limit: usize) -> bool {
        self.0
            .try_update(Relaxed, Relaxed, |used| ledger::add(used, n, limit))
            .is_ok()
    }
    fn release(&mut self, n: usize) {
        self.0.fetch_sub(n, Relaxed);
    }
}

impl Budget {
    pub(crate) fn reserve(self: &Arc<Self>, n: usize, output: bool) -> Option<Charge> {
        let amount = self.charge(n, output).ok()?;
        Some(Charge {
            budget: self.clone(),
            amount,
        })
    }
    fn charge(&self, n: usize, output: bool) -> Result<ledger::Amount, ledger::Full> {
        ledger::reserve(
            &mut Tally(&self.server.0),
            &mut Tally(&self.used),
            &mut Tally(&self.output),
            self.server.1,
            n,
            output,
        )
    }
    /// None if the siblings hold all the output. Signal the driver, then wait.
    pub(super) fn queue(self: &Arc<Self>, n: usize) -> Result<Option<Charge>, ()> {
        match settlement::grant(self.charge(n, true))? {
            Some(amount) => Ok(Some(Charge {
                budget: self.clone(),
                amount,
            })),
            None => {
                self.starved.store(true, Relaxed);
                Ok(None)
            }
        }
    }
}

pub(crate) struct Charge {
    pub(super) budget: Arc<Budget>,
    amount: ledger::Amount,
}
impl Charge {
    pub(super) fn shrink(&mut self, n: usize) {
        ledger::shrink(
            &mut Tally(&self.budget.server.0),
            &mut Tally(&self.budget.used),
            &mut Tally(&self.budget.output),
            &mut self.amount,
            n,
        );
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        settlement::refund(
            &mut Tally(&self.budget.server.0),
            &mut Tally(&self.budget.used),
            &mut Tally(&self.budget.output),
            &mut self.amount,
        );
    }
}
