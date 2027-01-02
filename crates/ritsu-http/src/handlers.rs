//! Handler lifetime accounting independent of protocol and driver rows.
use ritsu::sync::{CancellationToken, Notify};
use std::{
    cell::Cell,
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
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
    /// The supervisor waits for the book to empty. Until then no removal
    /// signals it: a signal takes a lock, once for every HTTP/1.1 request.
    awaited: bool,
    active: BTreeMap<(u64, HandlerStream), SocketAddr>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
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
    pub fn connection(&self, connection: u64) -> ConnectionHandlers {
        ConnectionHandlers {
            connection,
            requests: 0,
            shared: self.0.clone(),
        }
    }

    pub fn seal(&self) {
        self.0.state.lock().unwrap().sealed = true;
        self.0.forced.cancel();
    }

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

    pub fn remaining(&self) -> Vec<HandlerId> {
        let state = self.0.state.lock().unwrap();
        let id = |(&(connection, stream), &peer): (&(u64, HandlerStream), &SocketAddr)| HandlerId {
            connection,
            peer,
            stream,
        };
        state.active.iter().map(id).collect()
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
        self.seal();
    }
}

/// What one connection has in the book. It is not a field of the connection's
/// future, which holds its locals more than once: the accept loop keeps it
/// beside that future and lends it to the thread for each poll.
pub(crate) struct ConnectionHandlers {
    connection: u64,
    requests: u64,
    shared: Arc<Shared>,
}

thread_local! {
    static CURRENT: Cell<Option<ConnectionHandlers>> = const { Cell::new(None) };
}

/// The connection that this thread polls, if the accept loop supervises it.
pub(crate) fn current<R>(f: impl FnOnce(&mut ConnectionHandlers) -> R) -> Option<R> {
    CURRENT.with(|slot| {
        let mut handlers = slot.take()?;
        let result = f(&mut handlers);
        slot.set(Some(handlers));
        Some(result)
    })
}

/// Lends the entry of a connection to the thread until dropped.
pub(crate) struct Scope<'a> {
    home: &'a mut Option<ConnectionHandlers>,
    outer: Option<ConnectionHandlers>,
}

impl<'a> Scope<'a> {
    pub fn enter(home: &'a mut Option<ConnectionHandlers>) -> Self {
        let outer = CURRENT.replace(home.take());
        Self { home, outer }
    }
}

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        *self.home = CURRENT.replace(self.outer.take());
    }
}

impl ConnectionHandlers {
    /// Count the connection as one that ended with an error.
    pub fn failed(&self) {
        self.shared.failed.fetch_add(1, Relaxed);
    }

    #[cfg(feature = "unstable-h2")]
    /// Another owner for the handler tasks of an HTTP/2 connection.
    pub fn share(&self) -> Self {
        Self {
            connection: self.connection,
            requests: 0,
            shared: self.shared.clone(),
        }
    }

    #[cfg(feature = "unstable-h2")]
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

/// An HTTP/1.1 handler in the book. It lives inside the boxed handler future,
/// so a connection keeps nothing for it between requests.
pub(crate) struct Registered(u64);

impl Registered {
    /// Register the next request of the connection that this thread polls.
    /// Without one, as for a connection served by hand, nothing is kept.
    /// None once the listener has cut its handlers off.
    pub fn enter(peer: Option<SocketAddr>) -> Option<Self> {
        let Some(peer) = peer else {
            return Some(Self(0));
        };
        current(|h| {
            h.requests += 1;
            let admitted = h.insert(peer, HandlerStream::Http1(h.requests));
            admitted.then_some(Self(h.requests))
        })
        .unwrap_or(Some(Self(0)))
    }
}

impl Drop for Registered {
    /// The handler returned or unwound. A future dropped between polls has no
    /// connection on this thread, and the entry goes with the connection.
    fn drop(&mut self) {
        if self.0 != 0 {
            current(|h| {
                if std::thread::panicking() {
                    h.shared.panicked.fetch_add(1, Relaxed);
                }
                h.shared
                    .remove(&(h.connection, HandlerStream::Http1(self.0)));
            });
        }
    }
}

impl Drop for ConnectionHandlers {
    /// Remove what the future of the connection left: it was dropped first.
    fn drop(&mut self) {
        if self.requests == 0 {
            return;
        }
        let first = (self.connection, HandlerStream::Http1(0));
        let last = (self.connection, HandlerStream::Http1(u64::MAX));
        loop {
            let state = self.shared.state.lock().unwrap();
            let next = state.active.range(first..=last).next().map(|(&key, _)| key);
            drop(state);
            let Some(key) = next else { break };
            self.shared.remove(&key);
        }
    }
}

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
