//! What the author adds to a specification to run the real type.
use crate::{Rng, Spec};
use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// The highest number of clients in a run.
pub const CLIENTS: usize = 7;

/// Random starting points and operations.
pub trait Generate: Spec {
    /// An initial state, for example an empty queue with some capacity.
    fn initial(rng: &mut Rng) -> Self;
    /// A call on an object that started as `self`. `serial` is different for
    /// each operation of a run, so use it as the payload.
    fn op(&self, rng: &mut Rng, serial: u32) -> Self::Op;
    /// A call of one client. A client has one call at a time, so it can own an
    /// endpoint that a call borrows exclusively. There are [`CLIENTS`] at most.
    fn op_of(&self, rng: &mut Rng, serial: u32, _client: usize) -> Self::Op {
        self.op(rng, serial)
    }
    /// Clients that take part in every run on several threads, also if they have
    /// no other call than [`Generate::last`].
    fn clients(&self) -> usize {
        0
    }
    /// The last call of a client on its own thread. It is never dropped. If it
    /// makes every call of the others return, as the end of the last sender does, then
    /// a run may also contain calls that block their thread: a lost wake then ends
    /// in a deadlock, which Loom and Shuttle report.
    fn last(&self, _client: usize) -> Option<Self::Op> {
        None
    }
}

/// The real type behind the operations of a specification.
pub trait Subject<S: Spec>: Send + Sync + 'static {
    /// Create the real object for an initial state. Wrap payloads with
    /// [`Ledger::payload`] to have their drops counted.
    fn new(initial: &S, ledger: &Ledger) -> Self;
    /// Translate one call. The future is polled as the documentation of the
    /// type allows, and can be dropped at any time.
    fn start<'a>(&'a self, op: &'a S::Op) -> Call<'a, S::Ret>;
}

/// A call in progress.
pub type Call<'a, R> = Pin<Box<dyn Future<Output = R> + Send + 'a>>;

/// Counts the payloads that are alive, so that a leaked one is found.
#[derive(Clone, Debug, Default)]
pub struct Ledger(Arc<AtomicUsize>);

impl Ledger {
    /// A value that signs out when it is dropped.
    pub fn payload(&self, value: u32) -> Payload {
        self.0.fetch_add(1, Ordering::Relaxed);
        Payload {
            value,
            ledger: self.clone(),
        }
    }

    pub(crate) fn alive(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// See [`Ledger::payload`].
pub struct Payload {
    /// The value given at creation.
    pub value: u32,
    ledger: Ledger,
}

/// The copy counts as a value of its own.
impl Clone for Payload {
    fn clone(&self) -> Self {
        self.ledger.payload(self.value)
    }
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Payload({})", self.value)
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        self.ledger.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn judge<S: Spec>(
    initial: &S,
    history: &crate::History<S::Op, S::Ret>,
    ledger: &Ledger,
) -> Result<(), String> {
    crate::check(initial, history).map_err(|violation| violation.to_string())?;
    match ledger.alive() {
        0 => Ok(()),
        lost => Err(format!("{lost} payloads were never dropped\n{history}")),
    }
}
