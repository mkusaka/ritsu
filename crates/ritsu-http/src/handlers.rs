//! Handler lifetime accounting independent of protocol and driver rows.
use ritsu::sync::{CancellationToken, Notify};
use std::{
    collections::BTreeSet,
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
    active: BTreeSet<HandlerId>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Notify,
    forced: CancellationToken,
    panicked: AtomicU64,
}

/// Only the supervisor owns the seal; dropping it does not wait for handlers.
#[derive(Default)]
pub(crate) struct HandlerBook(Arc<Shared>);

impl HandlerBook {
    pub fn connection(&self, connection: u64, peer: SocketAddr) -> ConnectionHandlers {
        ConnectionHandlers {
            connection,
            peer,
            shared: self.0.clone(),
        }
    }

    pub fn seal(&self) {
        self.0.state.lock().unwrap().sealed = true;
        self.0.forced.cancel();
    }

    pub async fn empty(&self) {
        while !self.0.state.lock().unwrap().active.is_empty() {
            self.0.changed.notified().await;
        }
    }

    pub fn remaining(&self) -> Vec<HandlerId> {
        self.0
            .state
            .lock()
            .unwrap()
            .active
            .iter()
            .copied()
            .collect()
    }

    pub fn panicked(&self) -> u64 {
        self.0.panicked.load(Relaxed)
    }
}

impl Drop for HandlerBook {
    fn drop(&mut self) {
        self.seal();
    }
}

#[derive(Clone)]
pub(crate) struct ConnectionHandlers {
    connection: u64,
    peer: SocketAddr,
    shared: Arc<Shared>,
}

impl ConnectionHandlers {
    pub fn admit(&self, stream: HandlerStream) -> Option<ActiveHandler> {
        let mut state = self.shared.state.lock().unwrap();
        if state.sealed {
            return None;
        }
        let id = HandlerId {
            connection: self.connection,
            peer: self.peer,
            stream,
        };
        assert!(
            state.active.insert(id),
            "a handler identity is used only once"
        );
        Some(ActiveHandler {
            id,
            shared: self.shared.clone(),
        })
    }
}

pub(crate) struct ActiveHandler {
    id: HandlerId,
    shared: Arc<Shared>,
}

impl ActiveHandler {
    #[cfg(feature = "unstable-h2")]
    pub async fn cancelled(&self) {
        self.shared.forced.cancelled().await;
    }

    pub fn panicked(&self) {
        self.shared.panicked.fetch_add(1, Relaxed);
    }
}

impl Drop for ActiveHandler {
    fn drop(&mut self) {
        let empty = {
            let mut state = self.shared.state.lock().unwrap();
            state.active.remove(&self.id);
            state.active.is_empty()
        };
        if empty {
            self.shared.changed.notify_one();
        }
    }
}
