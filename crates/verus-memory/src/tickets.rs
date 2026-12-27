use super::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
include!("queue_orders.rs");
ticket_orderings!(rust_ticket_orderings);
include!("word_steps.rs");
include!("commit.rs");

macro_rules! rust_items {
    ($($i:item)*) => { $( $i)* };
}
word_steps!(rust_items);
include!("word_reply.rs");
word_reply!(rust_items);
include!("packed_steps.rs");
packed_steps!(rust_items);

/// Maximum number of queued tickets.
pub const CAPACITY: usize = 7;
/// Why a ticket was not accepted. Both cases return it.
#[derive(Debug, PartialEq, Eq)]
pub enum SendError {
    /// The queue holds [`CAPACITY`] tickets.
    Full(u8),
    /// The queue is closed.
    Closed(u8),
}
/// Why no ticket was returned.
#[derive(Debug, PartialEq, Eq)]
pub enum RecvError {
    /// The queue is empty but still open.
    Empty,
    /// The queue is closed and drained.
    Closed,
}

/// A cloneable sending endpoint. Dropping the last one does not close the
/// queue.
#[derive(Clone)]
pub struct Sender(Arc<Word>);
/// The only receiving endpoint. Dropping it closes the queue.
pub struct Receiver {
    sender: Sender,
}

/// Create an empty, open queue.
pub fn channel() -> (Sender, Receiver) {
    let sender = Sender(Arc::new(Word::new()));
    (sender.clone(), Receiver { sender })
}

/// Inline ticket FIFO. Embedding several words in a single allocation
/// avoids a separate Arc per lane. No endpoint closes this word on drop.
pub struct Word(AtomicU64);

impl Default for Word {
    fn default() -> Self {
        Self::new()
    }
}

impl Word {
    /// Create an empty, open queue.
    pub fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    // No private reservation. A failed strong CAS implies the shared state
    // changed. A successful CAS publishes the complete new FIFO in one step.
    fn apply(&self, step: impl Fn(u64) -> u64) -> [u8; 8] {
        let mut current = self.0.load(SNAPSHOT);
        loop {
            let before = current.to_le_bytes();
            let next = step(current);
            let attempt = index_attempt!(
                current,
                next,
                before,
                self.0.compare_exchange(current, next, COMMIT, REFRESH)
            );
            if let Some(answer) = refresh_word!(current, attempt) {
                return answer;
            }
        }
    }

    /// A rejected producer retains its ticket.
    pub fn try_send(&self, ticket: u8) -> Result<(), SendError> {
        send_status(self.apply(|w| send_byte(w, ticket)), ticket)
    }

    /// Returns true only to the caller that first closed admission.
    /// Tickets already accepted remain available to the receiver.
    pub fn close(&self) -> bool {
        close_status(self.apply(close_word))
    }

    /// Whether no ticket was queued at the time of the call.
    pub fn is_empty(&self) -> bool {
        self.0.load(SNAPSHOT).to_le_bytes()[7] & 7 == 0
    }

    /// Atomically take the oldest ticket. Concurrent consumers race on
    /// the complete word. Close still permits draining accepted tickets.
    pub fn try_recv(&self) -> Result<u8, RecvError> {
        receive_status(self.apply(receive_byte))
    }
}

impl Sender {
    /// Append a ticket. The error returns it when the queue is full or closed.
    pub fn try_send(&self, ticket: u8) -> Result<(), SendError> {
        self.0.try_send(ticket)
    }
    /// Reject further tickets and leave accepted ones readable. Returns true only
    /// for the call that closed the queue.
    pub fn close(&self) -> bool {
        self.0.close()
    }
}

impl Receiver {
    /// Exclusive receiver. After close, drain accepted entries before Closed.
    pub fn try_recv(&mut self) -> Result<u8, RecvError> {
        self.sender.0.try_recv()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.sender.close();
    }
}
