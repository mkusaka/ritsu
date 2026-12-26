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

pub const CAPACITY: usize = 7;
#[derive(Debug, PartialEq, Eq)]
pub enum SendError {
    Full(u8),
    Closed(u8),
}
#[derive(Debug, PartialEq, Eq)]
pub enum RecvError {
    Empty,
    Closed,
}

#[derive(Clone)]
pub struct Sender(Arc<Word>);
pub struct Receiver {
    sender: Sender,
}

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

    /// Atomically take the oldest ticket. Concurrent consumers race on
    /// the complete word. Close still permits draining accepted tickets.
    pub fn try_recv(&self) -> Result<u8, RecvError> {
        receive_status(self.apply(receive_byte))
    }
}

impl Sender {
    pub fn try_send(&self, ticket: u8) -> Result<(), SendError> {
        self.0.try_send(ticket)
    }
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
