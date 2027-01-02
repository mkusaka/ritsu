//! Diagnostic-only driver windows. The hosted harness copies this beside driver.rs.
use super::{Driver, Endpoint, Server};
use crate::h2::{frame::PREFACE, mail::Piece, PAGE};
use ritsu::io::{PollRead, PollState, PollWrite};
use std::{
    borrow::Cow,
    future::{ready, Future},
    io::{self, IoSlice},
    pin::pin,
    sync::{mpsc, Arc},
    task::{Context, Poll, Waker},
};

const GET: &[u8] = b"\x82\x86\x84\x01\x01x";
const BODY: [u8; PAGE] = [42; PAGE];

struct Wire {
    input: Vec<u8>,
    at: usize,
    output: Vec<u8>,
}

impl Wire {
    fn frame(&mut self, kind: u8, flags: u8, id: u32, payload: &[u8]) {
        if self.at == self.input.len() {
            self.input.clear();
            self.at = 0;
        }
        self.input
            .extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        self.input.extend_from_slice(&[kind, flags]);
        self.input.extend_from_slice(&id.to_be_bytes());
        self.input.extend_from_slice(payload);
    }
}

impl PollRead for Wire {
    fn poll_read(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let len = (self.input.len() - self.at).min(dst.len());
        if len == 0 {
            return Poll::Pending;
        }
        dst[..len].copy_from_slice(&self.input[self.at..self.at + len]);
        self.at += len;
        Poll::Ready(Ok(len))
    }
}

impl PollWrite for Wire {
    fn poll_write(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.output.extend_from_slice(data);
        Poll::Ready(Ok(data.len()))
    }
    fn poll_write_vectored(
        &mut self,
        _: &mut PollState,
        _: &mut Context<'_>,
        data: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let before = self.output.len();
        for part in data {
            self.output.extend_from_slice(part);
        }
        Poll::Ready(Ok(self.output.len() - before))
    }
    fn poll_close_write(&mut self, _: &mut PollState, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Measure the fixed duplex or mixed turns, with setup and reply validation outside.
pub fn cost_window(mixed: bool, rounds: usize, measure: impl FnOnce(&mut dyn FnMut())) {
    let rt = crate::h2::scripted_peer::runtime();
    let mut io = Wire {
        input: Vec::with_capacity(3 * (PAGE + 9)),
        at: 0,
        output: Vec::with_capacity((rounds + 1) * (PAGE + 128)),
    };
    io.input.extend_from_slice(PREFACE);
    io.frame(4, 0, 0, &[]);
    let server = Arc::new(Server(Default::default(), usize::MAX));
    let mut driver = Driver::new(io, rt.spawner(), server, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    let handler = Arc::new(move |endpoint: Endpoint| {
        tx.send(endpoint).unwrap();
        ready(Ok(()))
    });
    let mut cx = Context::from_waker(Waker::noop());
    let mut step = |d: &mut Driver<Wire>| d.step(&mut cx, 0, &handler /* batch flag */).unwrap();
    step(&mut driver);
    driver.wire.io.frame(4, 1, 0, &[]);
    driver.wire.io.frame(1, 4, 1, GET);
    if mixed {
        driver.wire.io.frame(1, 4, 3, GET);
        for i in 0..rounds {
            driver.wire.io.frame(1, 5, 5 + 2 * i as u32, GET);
        }
    }
    for _ in 0..rounds + 2 {
        step(&mut driver);
        if driver.wire.io.at == driver.wire.io.input.len() && driver.wire.pos == driver.wire.end {
            break;
        }
    }
    let mut endpoints = Vec::new();
    while !driver.tasks.is_empty() {
        let (_, key) = rt.block_on(driver.tasks.join_next()).unwrap();
        driver.joined(key.unwrap());
        endpoints.push(rx.try_recv().unwrap());
    }
    endpoints.sort_by_key(|x| x.stream_id);
    assert_eq!(endpoints.len(), if mixed { rounds + 2 } else { 1 });
    let (upload, siblings) = endpoints.split_first_mut().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    if !mixed {
        upload.started = true;
        let head = pin!(upload.send(true, false, b"\x88"));
        assert_eq!(head.poll(&mut cx), Poll::Ready(Ok(())));
        step(&mut driver);
    }
    driver.wire.io.output.clear();
    let capacity = (
        driver.wire.io.input.capacity(),
        driver.wire.io.output.capacity(),
    );
    measure(&mut || {
        for i in 0..rounds {
            let last = i + 1 == rounds;
            let wire = &mut driver.wire.io;
            // A live sibling can hold its one page throughout the mixed window.
            if mixed && i == 0 {
                wire.frame(0, 0, 3, &BODY);
            }
            if !mixed && i > 0 {
                let credit = (PAGE as u32).to_be_bytes();
                wire.frame(8, 0, 0, &credit);
                wire.frame(8, 0, 1, &credit);
            }
            wire.frame(0, 0, 1, &BODY);
            wire.frame(0, u8::from(last), 1, &BODY);
            for _ in 0..8 {
                step(&mut driver);
                if driver.wire.io.at == driver.wire.io.input.len()
                    && driver.wire.pos == driver.wire.end
                {
                    break;
                }
            }
            assert_eq!(driver.wire.io.at, driver.wire.io.input.len());
            assert_eq!(driver.wire.pos, driver.wire.end);
            for _ in 0..2 {
                let read = pin!(upload.read_chunk());
                let Poll::Ready(Ok(bytes)) = read.poll(&mut cx) else {
                    panic!("missing upload page")
                };
                assert_eq!(bytes, BODY);
            }
            let mut reply = pin!(async {
                if mixed {
                    let reply = &mut siblings[i + 1];
                    reply.started = true;
                    reply.send(true, false, b"\x88").await?;
                    reply.body(Piece::Keep(Cow::Borrowed(b"test")), true).await
                } else {
                    upload.body(Piece::Keep(Cow::Borrowed(&BODY)), last).await
                }
            });
            let mut state = reply.as_mut().poll(&mut cx);
            for _ in 0..8 {
                step(&mut driver);
                if state.is_pending() {
                    state = reply.as_mut().poll(&mut cx);
                }
                if state.is_ready() {
                    break;
                }
            }
            assert_eq!(state, Poll::Ready(Ok(())));
        }
    });
    assert_eq!(
        capacity,
        (
            driver.wire.io.input.capacity(),
            driver.wire.io.output.capacity()
        )
    );
    let mut output = driver.wire.io.output.as_slice();
    let (mut heads, mut replies, mut closed) = (0, 0, 0);
    while !output.is_empty() {
        let len = u32::from_be_bytes([0, output[0], output[1], output[2]]) as usize;
        let id = u32::from_be_bytes(output[5..9].try_into().unwrap());
        let (payload, rest) = output[9..].split_at(len);
        match output[3] {
            0 => {
                if mixed {
                    assert_eq!(id, 5 + 2 * replies as u32);
                    assert_eq!(payload, b"test");
                } else {
                    assert_eq!(id, 1);
                    assert_eq!(payload, BODY);
                }
                replies += 1;
                closed += usize::from(output[4] & 1 != 0);
            }
            1 if mixed => {
                assert_eq!(id, 5 + 2 * heads as u32);
                assert_eq!(payload, b"\x88");
                heads += 1;
            }
            8 => assert!(len == 4 && payload != [0, 0, 0, 0]),
            kind => panic!("unexpected frame {kind}"),
        }
        output = rest;
    }
    assert_eq!(
        (heads, replies, closed),
        (
            if mixed { rounds } else { 0 },
            rounds,
            if mixed { rounds } else { 1 }
        )
    );
}
