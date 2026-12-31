//! The HTTP idle probe below the transport: the loop of `Transport::probe` over
//! the real append and cooperative retry. Keep the same read across polls.
#![cfg(not(miri))]
extern crate ritsu_shuttle as ritsu;

#[allow(dead_code)]
#[path = "../../ritsu-http/src/transport/futures.rs"]
mod futures;

use ritsu::{
    coop::{unconstrained, yield_now},
    io::{append_some, AsyncRead},
};
use shuttle::{
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc,
    },
    thread,
};
use std::{
    future::Future,
    io,
    pin::pin,
    task::{Context, Poll, Wake, Waker},
};

/// The real probe keeps its flag in one thread, so it is no scheduling point.
#[derive(Default)]
struct Woken(std::sync::atomic::AtomicBool);

impl Wake for Woken {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.store(true, SeqCst);
    }
}

struct Peer {
    interrupts: usize,
    closed: Arc<AtomicBool>,
    reads: usize,
}

impl AsyncRead for Peer {
    async fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        if self.reads <= self.interrupts {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.closed.load(SeqCst) {
            return Ok(0);
        }
        dst[0] = 42;
        Ok(1)
    }
}

fn probe(interrupts: usize, production: bool) {
    shuttle::check_dfs(
        move || {
            let closed = Arc::new(AtomicBool::new(false));
            let mut peer = Peer {
                interrupts,
                closed: closed.clone(),
                reads: 0,
            };
            let close = thread::spawn(move || closed.store(true, SeqCst));
            let mut bytes = Vec::new();
            let result = shuttle::future::block_on(async {
                if !production {
                    return futures::now(|| append_some(&mut peer, &mut bytes, 1)).await;
                }
                let mut read = pin!(unconstrained(append_some(&mut peer, &mut bytes, 1)));
                let woken = std::sync::Arc::new(Woken::default());
                let waker = Waker::from(woken.clone());
                for _ in 0..2 {
                    woken.0.store(false, SeqCst);
                    match read.as_mut().poll(&mut Context::from_waker(&waker)) {
                        Poll::Ready(result) => return Some(result),
                        Poll::Pending if !woken.0.load(SeqCst) => return None,
                        Poll::Pending => yield_now().await,
                    }
                }
                Some(Err(io::ErrorKind::Interrupted.into()))
            });
            close.join().unwrap();
            let result = result.expect("missed data or EOF");
            if interrupts < 2 {
                assert_eq!(peer.reads, interrupts + 1);
                assert_eq!(result.unwrap(), bytes.len());
            } else {
                // No answer after the second poll. This must not look like silence.
                assert_eq!(peer.reads, 2);
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
                assert!(bytes.is_empty());
            }
        },
        None,
    );
}

#[test]
fn two_interruptions_are_an_error_not_silence() {
    for interrupts in 0..=3 {
        probe(interrupts, true);
    }
}

#[test]
#[should_panic(expected = "missed data or EOF")]
fn dropping_the_read_after_one_poll_loses_the_observation() {
    probe(1, false);
}
