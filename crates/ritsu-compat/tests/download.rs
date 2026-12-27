//! What a download holds while its consumer is slow, and after it is dropped.
//! Bytes are counted where the server makes them and where the client takes them.
mod common;
#[path = "common/tls.rs"]
mod tls;
use bytes::Bytes;
use common::*;
use http_body_util::{BodyExt, Empty};
use hyper::{
    body::{Body, Frame, Incoming},
    client::conn::http2,
    rt::Executor,
    service::service_fn,
    Request, Response,
};
use ritsu::Runtime;
use ritsu_compat::{Compat, HyperExecutor, HyperTimer};
use std::{
    convert::Infallible,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Context, Poll},
};
use tls::secure;

const PIECE: usize = 16 * 1024;
const WINDOW: usize = 256 * 1024;
/// Both sides together may hold the window of the stream, what the server queues
/// for sending, and the piece that it has just made. hyper asks for a piece
/// while there is any room in the queue, so one more fits.
const QUEUE: usize = 64 * 1024;
const BOUND: usize = WINDOW + QUEUE + 2 * PIECE;

#[derive(Default)]
struct Counts {
    made: AtomicUsize,
    /// Bodies that exist on the server.
    bodies: AtomicUsize,
}

/// A body without an end.
struct Endless(Arc<Counts>);
impl Endless {
    fn new(counts: Arc<Counts>) -> Self {
        counts.bodies.fetch_add(1, SeqCst);
        Self(counts)
    }
}
impl Drop for Endless {
    fn drop(&mut self) {
        self.0.bodies.fetch_sub(1, SeqCst);
    }
}
impl Body for Endless {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.made.fetch_add(PIECE, SeqCst);
        Poll::Ready(Some(Ok(Frame::data(Bytes::from(vec![1; PIECE])))))
    }
}

type Sender = http2::SendRequest<Empty<Bytes>>;

/// The connection has room for the windows of two streams.
async fn start(executor: &HyperExecutor, counts: &Arc<Counts>) -> Sender {
    let (client, server) = secure().await;
    let counts = counts.clone();
    let service = service_fn(move |_: Request<Incoming>| {
        let body = Endless::new(counts.clone());
        async { Ok::<_, Infallible>(Response::new(body)) }
    });
    let connection = builder(executor)
        .max_send_buf_size(QUEUE)
        .serve_connection(Compat::new(server), service);
    executor.execute(async move {
        let _ = connection.await;
    });
    let (sender, connection) = http2::Builder::new(executor.clone())
        .timer(HyperTimer)
        .initial_stream_window_size(WINDOW as u32)
        .initial_connection_window_size(2 * WINDOW as u32)
        .handshake(Compat::new(client))
        .await
        .unwrap();
    executor.execute(async move {
        let _ = connection.await;
    });
    sender
}

async fn download(sender: &mut Sender) -> Incoming {
    sender.ready().await.unwrap();
    let request = Request::get("https://localhost/").body(Empty::new());
    let response = sender.send_request(request.unwrap()).await.unwrap();
    response.into_body()
}

#[test]
fn a_slow_consumer_bounds_what_the_server_makes() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let counts = Arc::new(Counts::default());
    within(async {
        let mut sender = start(&executor, &counts).await;
        let mut body = download(&mut sender).await;
        let mut taken = 0;
        let made = || counts.made.load(SeqCst);
        for _ in 0..20 {
            // The server never makes more than fits. h2 announces room only once
            // half of the window is free, so the other half has to fill.
            until("the window stayed empty", || made() - taken >= WINDOW / 2).await;
            assert!(made() - taken <= BOUND, "{} held", made() - taken);
            let goal = taken + 2 * WINDOW;
            while taken < goal {
                let frame = body.frame().await.unwrap().unwrap();
                taken += frame.data_ref().unwrap().len();
                assert!(made() - taken <= BOUND, "{} held", made() - taken);
            }
        }
    });
}

/// Every dropped download had filled its window. If one of them kept its bytes
/// or its share of the connection, a later one could not fill its own.
#[test]
fn dropped_downloads_give_everything_back() {
    let runtime = Runtime::new(2, 64).unwrap();
    let executor = HyperExecutor::new(runtime.spawner());
    let counts = Arc::new(Counts::default());
    within(async {
        let mut sender = start(&executor, &counts).await;
        for number in 0..20 {
            let before = counts.made.load(SeqCst);
            let mut body = download(&mut sender).await;
            until("the window stayed empty", || {
                counts.made.load(SeqCst) - before >= WINDOW
            })
            .await;
            if number % 2 == 0 {
                body.frame().await.unwrap().unwrap();
            }
            drop(body);
            until("the server kept a body", || counts.bodies.load(SeqCst) == 0).await;
        }
        // The connection goes with its last user, also during a download.
        let body = download(&mut sender).await;
        drop((body, sender));
        until("a task stayed", || executor.active() == 0).await;
        assert_eq!(counts.bodies.load(SeqCst), 0);
    });
}
