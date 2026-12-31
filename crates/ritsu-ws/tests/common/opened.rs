//! A session as in session.rs behind an opening handshake, with frames in the
//! same read, waits that are dropped, and independent halves. Shared by a test
//! and /fuzz.
use super::{
    common::within,
    session::{own, Case},
};
use ritsu::io::{AsyncRead, AsyncWrite};
use ritsu_http::{ClientConnection, ConnectionConfig, Exchange, ServerConfig, ServerConnection};
use ritsu_ws::{
    accept, connect,
    frame::Role,
    handshake::{accept_key, ClientRequest, ServerOptions},
    http, Error, Message, WebSocket,
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    io,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
};

const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

struct Wire {
    input: VecDeque<Vec<u8>>,
    output: Vec<u8>,
    write_size: usize,
    /// Suspend and interrupt calls before they move something.
    hesitate: bool,
    calls: [usize; 2],
    /// A server that has not answered yet, and whether its answer and the first
    /// frames arrive together.
    answers: Option<bool>,
    waiting: Option<Waker>,
}

impl Wire {
    fn before(&mut self, head: String, joined: bool) {
        let mut head = head.into_bytes();
        if joined {
            head.extend(self.input.pop_front().unwrap_or_default());
            self.input.push_front(head);
        } else {
            let pieces = head.chunks(self.write_size).rev();
            pieces.for_each(|piece| self.input.push_front(piece.to_vec()));
        }
    }

    fn answer(&mut self) {
        let Some(joined) = self.answers else { return };
        if !self.output.ends_with(b"\r\n\r\n") {
            return;
        }
        let text = std::str::from_utf8(&self.output).unwrap();
        let mut lines = text.lines();
        let key = lines.find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            name.eq_ignore_ascii_case("sec-websocket-key")
                .then_some(value)
        });
        let accept = accept_key(key.unwrap());
        self.answers = None;
        self.before(
            format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            ),
            joined,
        );
        if let Some(waker) = self.waiting.take() {
            waker.wake();
        }
    }
}

type Shared = Arc<Mutex<Wire>>;
struct Reader(Shared);
struct Writer(Shared);
struct Stream(Reader, Writer);

/// Every third call goes through. Nothing has moved in the others.
async fn hesitate(wire: &Shared, side: usize) -> io::Result<()> {
    let call = {
        let mut wire = wire.lock().unwrap();
        wire.calls[side] += 1;
        if wire.hesitate {
            wire.calls[side] % 3
        } else {
            0
        }
    };
    match call {
        1 => ritsu::coop::yield_now().await,
        2 => return Err(io::ErrorKind::Interrupted.into()),
        _ => (),
    }
    Ok(())
}

impl AsyncRead for Reader {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        hesitate(&self.0, 0).await?;
        // The answer comes only after the whole request.
        poll_fn(|cx| {
            let mut wire = self.0.lock().unwrap();
            if wire.answers.is_none() {
                return Poll::Ready(());
            }
            wire.waiting = Some(cx.waker().clone());
            Poll::Pending
        })
        .await;
        let mut wire = self.0.lock().unwrap();
        let Some(piece) = wire.input.front_mut() else {
            return Ok(0);
        };
        let count = piece.len().min(dst.len());
        dst[..count].copy_from_slice(&piece[..count]);
        piece.drain(..count);
        if piece.is_empty() {
            wire.input.pop_front();
        }
        Ok(count)
    }
}
impl AsyncWrite for Writer {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        hesitate(&self.0, 1).await?;
        let mut wire = self.0.lock().unwrap();
        let count = src.len().min(wire.write_size);
        wire.output.extend_from_slice(&src[..count]);
        wire.answer();
        Ok(count)
    }
}
impl AsyncRead for Stream {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst).await
    }
}
impl AsyncWrite for Stream {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.1.write(src).await
    }
}

/// How the connection begins.
#[derive(Clone, Copy, PartialEq)]
enum Opening {
    /// After a handshake elsewhere, which has read the first frames.
    Done,
    Own,
    Http,
}

async fn open(stream: Stream, opening: Opening, case: &mut Case) -> WebSocket<Stream> {
    let config = case.config.clone();
    let options = ServerOptions::default();
    let request = ClientRequest::new("a", "/");
    match (opening, case.role) {
        (Opening::Done, role) => {
            let early = stream.0 .0.lock().unwrap().input.pop_front();
            WebSocket::new(stream, role, config, early.unwrap_or_default()).unwrap()
        }
        (Opening::Own, Role::Server) => accept(stream, &options, config).await.unwrap(),
        (Opening::Own, Role::Client) => connect(stream, &request, config).await.unwrap(),
        (Opening::Http, Role::Client) => {
            let connection = ClientConnection::new(stream, ConnectionConfig::default());
            let opened = http::connect(connection, &request, config).await.unwrap();
            opened.expect("the server agreed")
        }
        (Opening::Http, Role::Server) => {
            let opened = Mutex::new(None);
            let handler = |exchange: Exchange<Stream>| async {
                let socket = http::accept(exchange, &options, config.clone()).await?;
                *opened.lock().unwrap() = Some(socket.expect("a valid request"));
                Ok(())
            };
            let connection = ServerConnection::new(stream, ServerConfig::default());
            connection.run(&handler).await.unwrap();
            opened.into_inner().unwrap().unwrap()
        }
    }
}

/// Echo until the end, through a socket or its two halves.
macro_rules! session {
    ($case:expr, $cancel:expr, $receiver:expr, $sender:expr) => {{
        let mut received = Vec::new();
        let result = loop {
            if $case.leave == Some(received.len()) {
                $receiver.start_close(own());
            }
            match finish!($cancel, $receiver.recv()) {
                Ok(Some(message)) => {
                    let sent = async {
                        finish!($cancel, $sender.ready())?;
                        $sender.queue(&message)?;
                        finish!($cancel, $sender.flush())
                    };
                    let sent: Result<(), Error> = sent.await;
                    let closing = $case.closing(received.len());
                    assert_eq!(matches!(sent, Err(Error::Closed)), closing);
                    assert_eq!(sent.is_err(), closing);
                    received.push(message);
                }
                end => break end,
            }
        };
        (received, result)
    }};
}

/// The first byte tells how the connection begins, whether frames arrive with
/// the handshake, whether the stream hesitates, whether waits are dropped and
/// whether the halves are separate. The rest is an input of ws_session.
pub fn exercise(data: &[u8]) -> Vec<&'static str> {
    let Some((&first, data)) = data.split_first() else {
        return Vec::new();
    };
    let Some(mut case) = Case::new(data) else {
        return Vec::new();
    };
    let opening = match first & 3 {
        0 | 1 => Opening::Done,
        2 => Opening::Own,
        _ => Opening::Http,
    };
    let bit = |n: u8| first >> n & 1 != 0;
    let (joined, cancel, divide) = (bit(2), bit(4), bit(5));
    let mut wire = Wire {
        input: std::mem::take(&mut case.pieces).into(),
        output: Vec::new(),
        write_size: case.write_size,
        hesitate: bit(3),
        calls: [0; 2],
        answers: None,
        waiting: None,
    };
    match (opening, case.role) {
        (Opening::Done, _) => (),
        (_, Role::Client) => wire.answers = Some(joined),
        (_, Role::Server) => wire.before(
            format!(
                "GET / HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {KEY}\r\n\r\n"
            ),
            joined,
        ),
    }
    let wire = Arc::new(Mutex::new(wire));
    let stream = Stream(Reader(wire.clone()), Writer(wire.clone()));

    let (received, end): (Vec<Message>, _) = within(async {
        let mut socket = open(stream, opening, &mut case).await;
        if divide {
            let (mut receiver, mut sender) = socket.into_split(|stream| (stream.0, stream.1));
            let (received, result) = session!(case, cancel, receiver, sender);
            let status = receiver.peer_close();
            (received, (result, status))
        } else {
            let (received, result) = session!(case, cancel, socket, socket);
            let status = socket.peer_close().cloned();
            (received, (result, status))
        }
    });
    let output = std::mem::take(&mut wire.lock().unwrap().output);
    let mut frames = &output[..];
    if opening != Opening::Done {
        let head = output.windows(4).position(|part| part == b"\r\n\r\n");
        let (head, rest) = output.split_at(head.unwrap() + 4);
        if case.role == Role::Server {
            let head = std::str::from_utf8(head).unwrap();
            assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
            assert!(head.contains(&accept_key(KEY)), "{head}");
        }
        frames = rest;
    }
    let mut seen = case.check(received, end, frames);
    seen.push(match opening {
        Opening::Done => "early",
        Opening::Own => "own",
        Opening::Http => "http",
    });
    seen.push(if divide { "halves" } else { "whole" });
    seen
}
