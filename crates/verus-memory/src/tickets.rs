use super::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
include!("ticket_steps.rs");

macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
ticket_steps!(rust_items);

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
pub struct Sender(Arc<AtomicU64>);
pub struct Receiver(Sender);

pub fn channel() -> (Sender, Receiver) {
    let tx = Sender(Arc::new(AtomicU64::new(0)));
    (tx.clone(), Receiver(tx))
}

impl Sender {
    // No private reservation. A failed strong CAS implies the shared state
    // changed. A successful CAS publishes the complete new FIFO in one step.
    fn apply(&self, step: impl Fn([u8; 8]) -> [u8; 8]) -> [u8; 8] {
        let mut current = self.0.load(Ordering::Acquire);
        loop {
            let before = current.to_le_bytes();
            let next = u64::from_le_bytes(step(before));
            if current == next {
                return before;
            }
            match self
                .0
                .compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return before,
                Err(actual) => current = actual,
            }
        }
    }

    /// A rejected producer retains its ticket.
    pub fn try_send(&self, ticket: u8) -> Result<(), SendError> {
        let before = self.apply(|b| append(b, ticket));
        match before[7] {
            0..=6 => Ok(()),
            7 => Err(SendError::Full(ticket)),
            _ => Err(SendError::Closed(ticket)),
        }
    }

    /// Returns true only to the caller that first closed admission.
    /// Tickets already accepted remain available to the receiver.
    pub fn close(&self) -> bool {
        self.apply(seal)[7] < 8
    }
}

impl Receiver {
    /// Exclusive receiver. After close, drain accepted entries before Closed.
    pub fn try_recv(&mut self) -> Result<u8, RecvError> {
        let before = self.0.apply(remove);
        match before[7] {
            0 => Err(RecvError::Empty),
            8 => Err(RecvError::Closed),
            _ => Ok(before[0]),
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.0.close();
    }
}
