//! What the author of a concurrent type writes.
use std::{fmt::Debug, hash::Hash};

/// The sequential behavior of a concurrent type.
///
/// The value is the abstract state. Keep it small, because the checker clones
/// and hashes it for every order that it tries.
pub trait Spec: Clone + Eq + Hash + Debug + Send + Sync + 'static {
    /// A call with its arguments. Give each payload a different value, so that
    /// a swapped or repeated one is visible.
    type Op: Clone + Debug + Send + Sync;
    /// What a call returns.
    type Ret: Clone + PartialEq + Debug + Send;

    /// Run a call alone. None means that it would wait, and then the state must
    /// be unchanged.
    fn step(&mut self, op: &Self::Op) -> Option<Self::Ret>;

    /// What the documentation promises about a call that was dropped while it
    /// was pending.
    fn dropped(&self, _op: &Self::Op) -> Dropped {
        Dropped::EitherWay
    }

    /// The line in which this call competes for units, if the type promises an
    /// order among waiting calls. None promises nothing about the order.
    fn line(&self, _op: &Self::Op) -> Option<Line> {
        None
    }

    /// What a call that never waits returns when every free unit is set aside
    /// for waiting calls. None means that the call has to wait. A call that
    /// ignores the line returns None from [`Spec::line`] instead.
    fn set_aside(&self, _op: &Self::Op) -> Option<Self::Ret> {
        None
    }
}

/// The effect of a call that was dropped before it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dropped {
    /// It took effect or did not. Both are accepted.
    EitherWay,
    /// Nothing happened. An effect is an error.
    NoEffect,
}

/// The state of one line of waiting calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    /// Calls with the same number wait in the same line.
    pub id: u8,
    /// Calls of this line that could finish now, one after the other. Use
    /// `usize::MAX` if waiting is over, for example after a close.
    pub units: usize,
    /// Who may pass whom.
    pub rule: Rule,
}

/// The order that a line promises.
///
/// A call joins the line in the poll that first returns pending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    /// No later call takes a unit while an earlier one waits for it. The unit
    /// can be handed over before the waiting call is polled again.
    Fifo,
    /// A call that was woken and found its unit gone is overdue. It keeps its
    /// place, and no later call takes the unit it needs again.
    OvertakenOnce,
}
