//! Experimental bounded MPSC. A mutex protects generic payload ownership.
//! Only the underlying byte ticket primitive is lock-free.
use event_listener::Event;
use std::sync::{Arc, Mutex};
pub use tickets::{RecvError, CAPACITY};
use verus_memory::tickets;

#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError<T> {
    Full(T),
    Closed(T),
}

struct Slots<T> {
    values: [Option<T>; CAPACITY],
    closed: bool,
}

struct Inner<T> {
    slots: Mutex<Slots<T>>,
    tx: tickets::Sender,
    readable: Event,
    writable: Event,
}

impl<T> Inner<T> {
    fn close(&self) -> bool {
        {
            let mut slots = self.slots.lock().unwrap();
            if slots.closed {
                return false;
            }
            slots.closed = true;
            self.tx.close();
        }
        self.writable.notify(usize::MAX);
        self.readable.notify(usize::MAX);
        true
    }
}

// The receiver owns Inner independently, so last producer drop seals admission.
struct Producers<T>(Arc<Inner<T>>);
impl<T> Drop for Producers<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

pub struct Sender<T>(Arc<Producers<T>>);
impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
pub struct Receiver<T> {
    inner: Arc<Inner<T>>,
    rx: tickets::Receiver,
}

/// Creates a channel with seven slots and one exclusive receiver.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = tickets::channel();
    let inner = Arc::new(Inner {
        slots: Mutex::new(Slots {
            values: std::array::from_fn(|_| None),
            closed: false,
        }),
        tx,
        readable: Event::new(),
        writable: Event::new(),
    });
    (
        Sender(Arc::new(Producers(inner.clone()))),
        Receiver { inner, rx },
    )
}

impl<T> Sender<T> {
    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let inner = &self.0.as_ref().0;
        {
            let mut slots = inner.slots.lock().unwrap();
            if slots.closed {
                return Err(TrySendError::Closed(value));
            }
            let Some(id) = slots.values.iter().position(Option::is_none) else {
                return Err(TrySendError::Full(value));
            };
            // Each occupied slot has one live ticket. Neither close nor
            // receive can intervene between ticket commit and assignment.
            inner
                .tx
                .try_send(id as u8)
                .expect("free slot implies ticket capacity");
            slots.values[id] = Some(value);
        }
        inner.readable.notify(1);
        Ok(())
    }

    /// Returns the original value on closure. A pending send owns its value.
    pub async fn send(&self, mut value: T) -> Result<(), T> {
        let mut listener = None;
        loop {
            value = match self.try_send(value) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(v)) => return Err(v),
                Err(TrySendError::Full(v)) => v,
            };
            if let Some(wait) = listener.take() {
                wait.await;
            } else {
                listener = Some(self.0.as_ref().0.writable.listen());
            }
        }
    }
}

impl<T> Receiver<T> {
    /// Stop new sends. Existing values remain readable.
    pub fn close(&self) -> bool {
        self.inner.close()
    }

    pub fn try_recv(&mut self) -> Result<T, RecvError> {
        let value = {
            let mut slots = self.inner.slots.lock().unwrap();
            let id = self.rx.try_recv()?;
            slots.values[id as usize]
                .take()
                .expect("live ticket owns a slot")
        };
        // Cancellation of a notified sender cannot strand a free slot.
        self.inner.writable.notify(usize::MAX);
        Ok(value)
    }

    /// Returns None only after closure and draining.
    pub async fn recv(&mut self) -> Option<T> {
        let mut listener = None;
        loop {
            match self.try_recv() {
                Ok(v) => return Some(v),
                Err(RecvError::Closed) => return None,
                Err(RecvError::Empty) => {}
            }
            if let Some(wait) = listener.take() {
                wait.await;
            } else {
                listener = Some(self.inner.readable.listen());
            }
        }
    }
}
impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
        // Run user destructors outside the mutex even if senders survive.
        let discarded = std::mem::take(&mut self.inner.slots.lock().unwrap().values);
        drop(discarded);
    }
}
