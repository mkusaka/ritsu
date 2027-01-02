//! Drop the real client futures after each pending poll of scripted exchanges.
mod common;
use common::{Output, Script, Step};
use ritsu::{
    coop::yield_now,
    io::{AsyncRead, AsyncWrite},
};
use ritsu_http::{
    proto::{Headers, Method},
    Body, Client, ClientConfig, ClientConnection, Connect, Origin,
};
use std::{
    future::{pending, Future},
    io,
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
};

const HEAD: &str = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
const NEXT: &str = "http://a/next";

// Each I/O call suspends before touching the wire.
struct Paused {
    script: Script,
    flushed: bool,
}

impl AsyncRead for Paused {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        if !self.flushed {
            return pending().await;
        }
        yield_now().await;
        self.script.read(dst).await
    }
}

impl AsyncWrite for Paused {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        yield_now().await;
        self.flushed = false;
        self.script.write(src).await
    }

    async fn flush(&mut self) -> io::Result<()> {
        yield_now().await;
        self.flushed = true;
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Open(Arc<Mutex<Vec<Output>>>);

impl Connect for Open {
    type Stream = Paused;

    async fn connect(&self, _: &Origin) -> io::Result<Paused> {
        yield_now().await;
        let (mut script, out) = Script::new([
            Step::After("GET /first HTTP/1.1", HEAD.into()),
            Step::Data(b"2\r\na".to_vec()),
            Step::Data(b"b\r\n0\r\nX-Trailer: seen\r\n".to_vec()),
            Step::Data(b"\r\n".to_vec()),
            Step::After(
                "GET /next HTTP/1.1",
                b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(),
            ),
            Step::Stall,
        ]);
        script.write_size = 5;
        self.0.lock().unwrap().push(out);
        Ok(Paused {
            script,
            flushed: false,
        })
    }
}

fn client() -> (Client<Open>, Open) {
    let connector = Open::default();
    let mut config = ClientConfig::default();
    config.max_connections = 1;
    config.max_connections_per_origin = 1;
    (Client::new(connector.clone(), config), connector)
}

fn cut<T>(polls: usize, op: impl Future<Output = T>) -> Option<T> {
    let mut op = pin!(op);
    let cx = &mut Context::from_waker(Waker::noop());
    for _ in 0..polls {
        if let Poll::Ready(value) = op.as_mut().poll(cx) {
            return Some(value);
        }
    }
    None
}

#[test]
fn cancelled_requests_destroy_the_stream_and_return_both_pool_places() {
    for polls in 0..80 {
        let (client, connector) = client();
        let result = cut(polls, client.get("http://a/first"));
        if let Some(response) = result {
            assert_eq!(response.unwrap().head().status.code(), 200);
            assert!(polls > 3);
            return;
        }
        assert_eq!(client.open_connections(), 0, "cut {polls}");
        assert_eq!(client.idle_connections(), 0, "cut {polls}");
        assert!(connector.0.lock().unwrap().iter().all(Output::sole_owner));
        // The same origin needs both permits; can get them without a timeout.
        let next = cut(80, client.get("http://a/first")).expect("leaked permit");
        assert_eq!(next.unwrap().head().status.code(), 200);
    }
    panic!("the cuts never completed a request");
}

#[test]
fn a_cancelled_checkout_destroys_the_borrowed_connection() {
    for polls in 1..80 {
        let (client, connector) = client();
        let mut response = cut(80, client.get("http://a/first")).unwrap().unwrap();
        assert_eq!(cut(40, response.read_to_end(16)).unwrap().unwrap(), b"ab");
        drop(response);
        assert_eq!(client.idle_connections(), 1);
        if let Some(next) = cut(polls, client.get(NEXT)) {
            assert_eq!(next.unwrap().head().status.code(), 204);
            assert_eq!(connector.0.lock().unwrap().len(), 1);
            assert!(polls > 3);
            return;
        }
        assert_eq!(client.open_connections(), 0, "cut {polls}");
        assert_eq!(client.idle_connections(), 0, "cut {polls}");
        assert!(connector.0.lock().unwrap()[0].sole_owner());
        let next = cut(80, client.get("http://a/first")).expect("leaked permit");
        assert_eq!(next.unwrap().head().status.code(), 200);
    }
    panic!("the cuts never completed a reused request");
}

#[test]
fn finishing_an_early_request_resumes_at_every_cut() {
    const DATA: &[u8] = b"late payload spanning several short writes";
    for polls in 0..80 {
        let (mut script, wire) = Script::text("HTTP/1.1 204 No Content\r\n\r\n");
        script.write_size = 3;
        let stream = Paused {
            script,
            flushed: false,
        };
        let mut connection = ClientConnection::new(stream, Default::default());
        let start = Arc::new(AtomicBool::new(false));
        let enabled = start.clone();
        let mut chunk = Some(DATA.to_vec());
        let mut yield_first = true;
        let source = ritsu::stream::poll_fn(move |cx| {
            if !enabled.load(Ordering::Relaxed) {
                return Poll::Pending;
            }
            if std::mem::take(&mut yield_first) {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(chunk.take().map(Ok))
        });
        let headers = Headers::from_pairs([("Host", "a")]).unwrap();
        let body = Body::stream(Some(DATA.len() as u64), source);
        let send = connection.send(&Method::Post, "/first", &headers, body);
        assert_eq!(cut(80, send).unwrap().unwrap().status.code(), 204);
        let head = wire.bytes();
        assert!(head.ends_with(b"\r\n\r\n"));
        start.store(true, Ordering::Relaxed);
        let result = cut(polls, connection.finish_request());
        let prefix = wire.bytes();
        assert!(DATA.starts_with(prefix.strip_prefix(head.as_slice()).unwrap()));
        if let Some(result) = &result {
            assert!(result.is_ok(), "{result:?}");
        } else {
            assert!(!connection.is_reusable(), "cut {polls}");
            cut(80, connection.finish_request()).unwrap().unwrap();
        }
        assert_eq!(wire.bytes(), [head.as_slice(), DATA].concat());
        assert!(connection.is_reusable());
        if result.is_some() {
            assert!(polls > 4);
            return;
        }
    }
    panic!("the cuts never completed the upload");
}

#[test]
fn cancelling_a_piece_keeps_the_response_readable() {
    for polls in 0..40 {
        let (client, _) = client();
        let mut response = cut(80, client.get("http://a/first")).unwrap().unwrap();
        let mut byte = [0];
        let result = cut(polls, response.read(&mut byte));
        let rest = cut(40, response.read_to_end(16)).unwrap().unwrap();
        if let Some(result) = result {
            assert_eq!(result.unwrap(), 1);
            assert_eq!(byte, [b'a']);
            assert_eq!(rest, b"b");
            assert!(polls > 1);
            return;
        }
        assert_eq!(byte, [0]);
        assert_eq!(rest, b"ab");
    }
    panic!("the cuts never completed a body piece");
}

#[test]
fn a_response_waiting_for_body_or_trailers_never_returns_to_idle() {
    for polls in 0..40 {
        let (client, connector) = client();
        let mut response = cut(80, client.get("http://a/first")).unwrap().unwrap();
        let result = cut(polls, response.read_to_end(16));
        let complete = result.is_some();
        if let Some(body) = result {
            assert_eq!(body.unwrap(), b"ab");
            assert_eq!(
                response.trailers().unwrap().get("x-trailer"),
                Some(&b"seen"[..])
            );
        }
        drop(response);
        assert_eq!(
            client.idle_connections(),
            usize::from(complete),
            "cut {polls}"
        );
        assert_eq!(
            client.open_connections(),
            usize::from(complete),
            "cut {polls}"
        );
        assert_eq!(connector.0.lock().unwrap()[0].sole_owner(), !complete);
        if complete {
            let next = cut(80, client.get(NEXT)).unwrap().unwrap();
            assert_eq!(next.head().status.code(), 204);
            assert_eq!(connector.0.lock().unwrap().len(), 1);
            assert!(polls > 2);
            return;
        }
    }
    panic!("the cuts never reached the end of the trailers");
}
