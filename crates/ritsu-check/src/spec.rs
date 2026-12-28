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

    /// Whether this call reads memory without a lock, so that it can miss what
    /// another thread has just finished. C11 allows that if nothing else orders the
    /// two. Only Loom shows it. There the call can take effect at any moment
    /// after the previous call of its own thread did.
    fn may_be_stale(&self, _op: &Self::Op) -> bool {
        false
    }

    /// What this call may keep from others if its future was woken and is then only kept,
    /// neither polled nor dropped. A `select!` with a long branch and a busy task do that.
    ///
    /// The checks keep some futures and report every other call that then waits although it
    /// could return. A type for which that is right has to say so to its users as well.
    fn kept(&self, _op: &Self::Op) -> Kept {
        Kept::HoldsNobody
    }

    /// The number of calls that wait in a line is now `calls`. A type whose steps
    /// depend on it, such as a signal that is stored only if nobody waits, keeps the
    /// number in its state. If it matters which calls wait, as for a meeting point,
    /// it keeps them. False means that this change is impossible here.
    fn waiting(&mut self, _change: Change, _op: &Self::Op, _calls: usize) -> bool {
        true
    }

    /// As [`Spec::step`], for a call that returned `seen`. A type that promises only
    /// one of several answers, such as a read of any length, accepts it here.
    fn resolve(&mut self, op: &Self::Op, _seen: &Self::Ret) -> Option<Self::Ret> {
        self.step(op)
    }
}

/// Why the number of waiting calls changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// A call found nothing for it and waits.
    Joined,
    /// A waiting call returned. Its step ran before.
    Served,
    /// A waiting call was dropped.
    Left,
}

/// The effect of a call that was dropped before it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dropped {
    /// It took effect or did not. Both are accepted.
    EitherWay,
    /// Nothing happened. An effect is an error.
    NoEffect,
}

/// What a woken call that nobody polls keeps from the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kept {
    /// Nothing. The others go on as if it were not there.
    HoldsNobody,
    /// What it would take itself, such as one permit. The rest goes to others.
    HoldsItsShare,
    /// All that its line waits for, or everything if the type has no lines.
    HoldsAll,
}

/// The state of one line of waiting calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    /// Calls with the same number wait in the same line.
    pub id: u8,
    /// Free units. A call of this line can finish if they cover its needs. Use
    /// `usize::MAX` if waiting is over, for example after a close.
    pub units: usize,
    /// Units that this call takes, mostly one. A writer that excludes all readers
    /// takes as many as there are.
    pub needs: usize,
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
    /// As with [`Rule::Fifo`], and this call also takes nothing while anybody is in
    /// the line, even if the units cover all of them. A `try_read` can promise that.
    FifoAlone,
    /// A call that was woken and found its unit gone is overdue. It keeps its
    /// place, and no later call takes the unit it needs again.
    OvertakenOnce,
}
