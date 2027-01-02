//! Handler lifetime accounting independent of protocol and driver rows.
use ritsu::sync::{CancellationToken, Notify};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        atomic::{
            fence, AtomicBool, AtomicU64,
            Ordering::{Relaxed, SeqCst},
        },
        Arc, Mutex,
    },
};

/// A request identity within a listener's report. It contains no HTTP fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct HandlerId {
    /// Number of the accepted TCP connection in this call to serve.
    pub connection: u64,
    /// Remote TCP address.
    pub peer: SocketAddr,
    /// Identity within the connection.
    pub stream: HandlerStream,
}

/// The request's identity in its protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum HandlerStream {
    /// One-based application request number on the HTTP/1 connection.
    Http1(u64),
    /// HTTP/2 wire stream identifier.
    Http2(u32),
}

#[derive(Default)]
struct State {
    sealed: bool,
    awaited: bool,
    // Only populated at the forced cut, by connection ID.
    cut: BTreeMap<u64, u64>,
    active: BTreeMap<(u64, HandlerStream), SocketAddr>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    sealed: AtomicBool,
    changed: Notify,
    forced: CancellationToken,
    panicked: AtomicU64,
    /// Connections that ended with an error. Here so that a connection holds
    /// one shared pointer for everything it reports.
    failed: AtomicU64,
}

/// Only the supervisor owns the seal; dropping it does not wait for handlers.
#[derive(Default)]
pub(crate) struct HandlerBook(Arc<Shared>);

impl HandlerBook {
    pub fn connection(&self, entry: Arc<ConnectionEntry>) -> ConnectionHandlers {
        ConnectionHandlers {
            entry,
            shared: self.0.clone(),
        }
    }

    pub fn seal<'a>(&self, entries: impl IntoIterator<Item = &'a Arc<ConnectionEntry>>) {
        {
            let mut state = self.0.state.lock().unwrap();
            if state.sealed {
                return;
            }
            state.sealed = true;
            self.0.sealed.store(true, SeqCst);
            for entry in entries {
                entry.capture(&mut state.cut);
            }
        }
        self.0.forced.cancel();
    }

    // Only H2 handlers can outlive their joined driver.
    pub async fn empty(&self) {
        loop {
            {
                let mut state = self.0.state.lock().unwrap();
                if state.active.is_empty() {
                    return;
                }
                state.awaited = true;
            }
            self.0.changed.notified().await;
        }
    }

    pub fn remaining<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a Arc<ConnectionEntry>>,
    ) -> Vec<HandlerId> {
        let state = self.0.state.lock().unwrap();
        let mut h1: Vec<_> = entries
            .into_iter()
            .filter_map(|entry| {
                state
                    .cut
                    .get(&entry.connection)
                    .map(|&phase| (entry, phase))
            })
            .collect();
        // After sealing, an H1 entry can only stop being reportable. A sweep
        // with no removal gives a common snapshot with the locked H2 rows.
        loop {
            let before = h1.len();
            h1.retain(|(entry, _)| entry.unfinished());
            if h1.len() == before {
                break;
            }
        }
        let mut ids: Vec<_> = state
            .active
            .iter()
            .map(|(&(connection, stream), &peer)| HandlerId {
                connection,
                peer,
                stream,
            })
            .collect();
        ids.extend(h1.into_iter().map(|(entry, phase)| HandlerId {
            connection: entry.connection,
            peer: entry.peer,
            stream: HandlerStream::Http1((phase >> 1) + 1),
        }));
        ids.sort_unstable();
        ids
    }

    pub fn panicked(&self) -> u64 {
        self.0.panicked.load(Relaxed)
    }

    pub fn failed(&self) -> u64 {
        self.0.failed.load(Relaxed)
    }
}

impl Drop for HandlerBook {
    fn drop(&mut self) {
        self.seal([]);
    }
}

// Even: completed request count times two. Odd: the next request is active.
// The supervisor temporarily replaces this word with CUT to capture admission.
const CUT: u64 = u64::MAX;

/// The driver peer row shared by the listener and its connection task. Socket
/// ownership may escape that task, so the socket's permit cannot own this row.
pub(crate) struct ConnectionEntry {
    connection: u64,
    pub peer: SocketAddr,
    phase: AtomicU64,
}

impl ConnectionEntry {
    pub fn new(connection: u64, peer: SocketAddr) -> Self {
        Self {
            connection,
            peer,
            phase: AtomicU64::new(0),
        }
    }

    fn capture(&self, cut: &mut BTreeMap<u64, u64>) {
        let phase = self.phase.swap(CUT, SeqCst);
        if phase & 1 != 0 {
            cut.insert(self.connection, phase);
        }
    }

    fn unfinished(&self) -> bool {
        // The cold snapshot reads the preceding write in modification order.
        self.phase.fetch_or(0, Relaxed) == CUT
    }
}

#[derive(Clone)]
pub(crate) struct ConnectionHandlers {
    entry: Arc<ConnectionEntry>,
    shared: Arc<Shared>,
}

impl ConnectionHandlers {
    pub fn peer(&self) -> SocketAddr {
        self.entry.peer
    }

    /// Count the connection as one that ended with an error.
    pub fn failed(&self) {
        self.shared.failed.fetch_add(1, Relaxed);
    }

    fn announce(&self) -> Option<u64> {
        let idle = self.entry.phase.load(Relaxed);
        if idle >= CUT - 1 {
            // shortcut: one bit is the active flag; close before a 2^63rd invocation.
            return None;
        }
        let phase = idle + 1;
        self.entry.phase.store(phase, Relaxed);
        Some(phase)
    }

    pub fn enter(&self) -> Option<Registered<'_>> {
        let phase = self.announce()?;
        // Store→load ordering against the seal's store and swap: if we see
        // the open book, our announcement cannot have missed the swap.
        fence(SeqCst);
        if self.shared.sealed.load(SeqCst) && !self.captured(phase) {
            return None;
        }
        Some(Registered {
            handlers: self,
            phase,
        })
    }

    #[cold]
    fn captured(&self, phase: u64) -> bool {
        self.shared
            .state
            .lock()
            .unwrap()
            .cut
            .get(&self.entry.connection)
            == Some(&phase)
    }

    #[cfg(feature = "unstable-h2")]
    pub fn streams(self) -> StreamHandlers {
        StreamHandlers {
            connection: self.entry.connection,
            shared: self.shared,
        }
    }
}

#[cfg(feature = "unstable-h2")]
#[derive(Clone)]
pub(crate) struct StreamHandlers {
    connection: u64,
    shared: Arc<Shared>,
}

#[cfg(feature = "unstable-h2")]
impl StreamHandlers {
    pub fn admit(&self, peer: SocketAddr, stream: HandlerStream) -> Option<ActiveHandler> {
        self.insert(peer, stream).then(|| ActiveHandler {
            key: (self.connection, stream),
            shared: self.shared.clone(),
        })
    }

    fn insert(&self, peer: SocketAddr, stream: HandlerStream) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        if state.sealed {
            return false;
        }
        let old = state.active.insert((self.connection, stream), peer);
        assert!(old.is_none(), "a handler identity is used only once");
        true
    }
}

/// Borrows the connection, not the exchange or the current thread.
pub(crate) struct Registered<'a> {
    handlers: &'a ConnectionHandlers,
    phase: u64,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.handlers.shared.panicked.fetch_add(1, Relaxed);
        }
        self.handlers.entry.phase.store(self.phase + 1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_unfinished_sequence_of_each_connection_survives_the_cut() {
        let book = HandlerBook::default();
        let peer = ([127, 0, 0, 1], 80).into();
        let entries = [1, 2, 3].map(|id| Arc::new(ConnectionEntry::new(id, peer)));
        let [a, b, late] = entries
            .each_ref()
            .map(|entry| book.connection(entry.clone()));
        drop(a.enter().unwrap());
        let active_a = a.enter().unwrap();
        let active_b = b.enter().unwrap();
        let late_idle = late.entry.phase.load(Relaxed);
        book.seal(&entries);
        // A worker read an idle word but published after its seat was cut.
        late.entry.phase.store(late_idle + 1, Relaxed);
        assert!(!late.captured(late_idle + 1));
        let b_id = HandlerId {
            connection: 2,
            peer,
            stream: HandlerStream::Http1(1),
        };
        assert_eq!(
            book.remaining(&entries),
            [
                HandlerId {
                    connection: 1,
                    peer,
                    stream: HandlerStream::Http1(2)
                },
                b_id
            ]
        );
        std::thread::scope(|scope| scope.spawn(move || drop(active_a)).join().unwrap());
        assert_eq!(book.remaining(&entries), [b_id]);
        drop(active_b);
        assert!(book.remaining(&entries).is_empty());
    }
}

#[cfg(feature = "unstable-h2")]
impl Shared {
    fn remove(&self, key: &(u64, HandlerStream)) {
        let empty = {
            let mut state = self.state.lock().unwrap();
            state.active.remove(key);
            state.awaited && state.active.is_empty()
        };
        if empty {
            self.changed.notify_one();
        }
    }
}

#[cfg(feature = "unstable-h2")]
pub(crate) struct ActiveHandler {
    key: (u64, HandlerStream),
    shared: Arc<Shared>,
}

#[cfg(feature = "unstable-h2")]
impl ActiveHandler {
    pub async fn cancelled(&self) {
        self.shared.forced.cancelled().await;
    }

    pub fn panicked(&self) {
        self.shared.panicked.fetch_add(1, Relaxed);
    }
}

#[cfg(feature = "unstable-h2")]
impl Drop for ActiveHandler {
    fn drop(&mut self) {
        self.shared.remove(&self.key);
    }
}
