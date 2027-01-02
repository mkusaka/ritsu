//! What a server is doing, for logs and metrics.
use crate::seat_steps::refusal;
use crate::Error;
use ritsu::channel::{self, mpsc};
use std::{
    fmt, io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
};

/// The part of a connection that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// The setup function of [serve_with](crate::serve_with), usually a TLS
    /// handshake. A timeout is [Error::Timeout], any other failure
    /// [Error::Io] with the error of the function.
    Setup,
    /// Receiving a request line and its fields. [Error::Parse] is a malformed
    /// request and [Error::Unsupported] a refused one.
    Head,
    /// The HTTP/2 connection failed outside an individual application exchange.
    #[cfg(feature = "unstable-h2")]
    Protocol,
    /// Receiving a request body, whether or not the handler returned that
    /// error unchanged.
    Body,
    /// The handler failed by itself. [Error::HandlerPanicked] is a panic.
    Handler,
    /// Sending a response. The client went away or did not read it.
    Response,
}

/// Something a server handled without telling the application otherwise.
#[derive(Debug)]
#[non_exhaustive]
pub enum Event {
    /// A connection ended with an error. The client got an error response if
    /// that was possible.
    Failed {
        /// Address of the client.
        peer: SocketAddr,
        /// What the connection was doing.
        stage: Stage,
        /// The reason.
        error: Error,
    },
    /// A connection was dropped before it ended, because the grace period
    /// was over or the server itself was dropped.
    Aborted {
        /// Address of the client.
        peer: SocketAddr,
    },
    /// An HTTP/2 header budget rejected a field block. No field values are included.
    /// With the REFUSED_STREAM code the request head did not fit beside the other
    /// open heads of its connection, which may hold 1 MiB; the client may retry.
    /// For a hard decoder budget this precedes the connection failure event.
    #[cfg(feature = "unstable-h2")]
    HeaderRejected {
        /// Address of the client.
        peer: SocketAddr,
        /// Stream that sent the field block.
        stream: u32,
        /// Configured limit, or the wire error for an exhausted HPACK budget.
        error: Error,
    },
    /// Every place of [ServeConfig::max_connections](crate::ServeConfig::max_connections)
    /// is taken, so further clients wait in the listen backlog. Sent once each
    /// time the server fills up. A socket that a handler handed on, such as a
    /// WebSocket, holds its place until it is closed: a program that keeps more
    /// than the default of 1,024 has to raise the limit.
    ConnectionLimit {
        /// The configured limit.
        limit: usize,
    },
    /// A recoverable accept error. The server can retry unless stopped.
    AcceptFailed {
        /// The reason.
        error: io::Error,
    },
}

/// A sample of the counters. Each one is exact, but they are not read at the
/// same instant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stats {
    /// Connection tasks, including those in the setup function. A socket that a
    /// handler handed on is not counted here, although it keeps its place in
    /// [ServeConfig::max_connections](crate::ServeConfig::max_connections).
    pub connections: usize,
    /// Handlers running, including those that upgraded their connection.
    pub requests: usize,
    /// Connections accepted so far.
    pub total_connections: u64,
    /// Requests given to a handler so far.
    pub total_requests: u64,
    /// Connections that ended with an error so far.
    pub failed: u64,
    /// Connections dropped so far.
    pub aborted: u64,
    /// Accept errors reported for retry, excluding a terminal listener error.
    pub accept_errors: u64,
    /// Field sections rejected by a reported size or count limit, the limit on the
    /// open heads of an HTTP/2 connection among them.
    pub header_limit_rejections: u64,
    /// Connections closed at once by
    /// [ServeConfig::max_connections_per_peer](crate::ServeConfig::max_connections_per_peer).
    /// They are in no other counter and send no event.
    pub peer_limit_rejections: u64,
    /// Times that [Event::ConnectionLimit] was reported.
    pub connection_limit_hits: u64,
    /// Events that found the queue full or the receiver gone.
    pub lost_events: u64,
}

#[derive(Default)]
struct Shared {
    connections: AtomicUsize,
    requests: AtomicUsize,
    total_connections: AtomicU64,
    total_requests: AtomicU64,
    failed: AtomicU64,
    aborted: AtomicU64,
    accept_errors: AtomicU64,
    header_limit_rejections: AtomicU64,
    peer_limit_rejections: AtomicU64,
    connection_limit_hits: AtomicU64,
    lost_events: AtomicU64,
    events: Option<channel::Sender<Event>>,
}

/// Live counters of one or more servers, and the source of their events.
///
/// Clones share everything. Give one to each server in its
/// [ServeConfig](crate::ServeConfig) and keep one to read. A single monitor
/// can serve several listeners.
#[derive(Clone, Default)]
pub struct Monitor(Arc<Shared>);

impl fmt::Debug for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.stats().fmt(f)
    }
}

impl Monitor {
    /// Only count.
    pub fn new() -> Self {
        Self::default()
    }

    /// Count, and queue up to this many events, at least one.
    ///
    /// The server does not wait for queue space. An event without a free
    /// place is dropped and counted. Sending can call the waiting receiver's
    /// waker, so it must not block. Clients cause events, so expect bursts
    /// and limit what is logged.
    ///
    /// # Panics
    /// Panics for `usize::MAX`, as does the underlying bounded channel.
    pub fn with_events(capacity: usize) -> (Self, Events) {
        let (sender, receiver) = mpsc::bounded(capacity.max(1));
        let shared = Shared {
            events: Some(sender),
            ..Shared::default()
        };
        (Self(Arc::new(shared)), Events(receiver))
    }

    /// Read every counter.
    pub fn stats(&self) -> Stats {
        let shared = &*self.0;
        Stats {
            connections: shared.connections.load(Relaxed),
            requests: shared.requests.load(Relaxed),
            total_connections: shared.total_connections.load(Relaxed),
            total_requests: shared.total_requests.load(Relaxed),
            failed: shared.failed.load(Relaxed),
            aborted: shared.aborted.load(Relaxed),
            accept_errors: shared.accept_errors.load(Relaxed),
            header_limit_rejections: shared.header_limit_rejections.load(Relaxed),
            peer_limit_rejections: shared.peer_limit_rejections.load(Relaxed),
            connection_limit_hits: shared.connection_limit_hits.load(Relaxed),
            lost_events: shared.lost_events.load(Relaxed),
        }
    }

    pub(crate) fn peer_limit_rejected(&self) {
        self.0.peer_limit_rejections.fetch_add(refusal(), Relaxed);
    }

    pub(crate) fn connected(&self) {
        self.0.connections.fetch_add(1, Relaxed);
        self.0.total_connections.fetch_add(1, Relaxed);
    }

    pub(crate) fn disconnected(&self) {
        self.0.connections.fetch_sub(1, Relaxed);
    }

    /// Count a request until the guard is dropped.
    pub(crate) fn request(&self) -> Request {
        self.0.requests.fetch_add(1, Relaxed);
        self.0.total_requests.fetch_add(1, Relaxed);
        Request(self.0.clone())
    }

    pub(crate) fn report(&self, event: Event) {
        let counter = match &event {
            Event::Failed { error, .. } => {
                use crate::proto::ParseError::*;
                if matches!(
                    error,
                    Error::Parse(
                        StartLineTooLong
                            | HeaderTooLong
                            | TooManyHeaders
                            | HeadTooLarge
                            | TrailersTooLarge
                    )
                ) {
                    self.0.header_limit_rejections.fetch_add(1, Relaxed);
                }
                &self.0.failed
            }
            #[cfg(feature = "unstable-h2")]
            Event::HeaderRejected { .. } => &self.0.header_limit_rejections,
            Event::Aborted { .. } => &self.0.aborted,
            Event::ConnectionLimit { .. } => &self.0.connection_limit_hits,
            Event::AcceptFailed { .. } => &self.0.accept_errors,
        };
        counter.fetch_add(1, Relaxed);
        if let Some(events) = &self.0.events {
            if events.try_send(event).is_err() {
                self.0.lost_events.fetch_add(1, Relaxed);
            }
        }
    }
}

pub(crate) struct Request(Arc<Shared>);
impl Drop for Request {
    fn drop(&mut self) {
        self.0.requests.fetch_sub(1, Relaxed);
    }
}

/// Receives the events of a [Monitor]. Dropping it only stops the delivery.
pub struct Events(mpsc::Receiver<Event>);

impl fmt::Debug for Events {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Events")
    }
}

impl Events {
    /// Wait for the next event. None means that every clone of the monitor is
    /// gone, including the one in the configuration. Dropping the future
    /// loses no event.
    pub async fn recv(&mut self) -> Option<Event> {
        self.0.recv().await.ok()
    }

    /// Take an event that is already queued.
    pub fn try_recv(&mut self) -> Option<Event> {
        self.0.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Wake, Waker},
    };

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Relaxed);
        }
    }

    #[test]
    fn a_zero_capacity_monitor_keeps_one_event_and_wakes_the_waiter() {
        let (monitor, mut events) = Monitor::with_events(0);
        let count = Arc::<Count>::default();
        let waker = Waker::from(count.clone());
        let mut wait = Box::pin(events.recv());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let peer = ([127, 0, 0, 1], 80).into();
        monitor.report(Event::Aborted { peer });
        assert_eq!(count.0.load(Relaxed), 1);
        drop(wait);
        monitor.report(Event::Aborted { peer });
        assert_eq!(monitor.stats().lost_events, 1);
        assert!(matches!(events.try_recv(), Some(Event::Aborted { .. })));
        assert!(events.try_recv().is_none());
        assert!(std::panic::catch_unwind(|| Monitor::with_events(usize::MAX)).is_err());
    }
}
