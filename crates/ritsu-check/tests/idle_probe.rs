//! The HTTP idle read below the transport. Keep the same read across polls.
#![cfg(not(miri))]
extern crate ritsu_shuttle as ritsu;

#[allow(dead_code)]
#[path = "../../ritsu-http/src/transport/futures.rs"]
mod futures;

use ritsu::io::{append_some, AsyncRead};
use shuttle::{
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc,
    },
    thread,
};
use std::{io, pin::pin};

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

fn probe(interrupts: usize, polls: usize) {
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
                let mut read = pin!(append_some(&mut peer, &mut bytes, 1));
                for _ in 0..polls {
                    if let Some(n) = futures::now(|| read.as_mut()).await {
                        return Some(n.unwrap());
                    }
                }
                None
            });
            close.join().unwrap();
            assert_eq!(peer.reads, polls.min(interrupts + 1));
            if interrupts < 2 {
                assert_eq!(result, Some(bytes.len()), "missed data or EOF");
            } else {
                // A second interruption exhausts the probe. Pending is not proof of silence.
                assert_eq!(result, None);
                assert!(bytes.is_empty());
            }
        },
        None,
    );
}

#[test]
fn one_retry_not_an_unbounded_read() {
    for interrupts in 0..=2 {
        probe(interrupts, 2);
    }
}

#[test]
#[should_panic(expected = "missed data or EOF")]
fn dropping_the_read_after_one_poll_loses_the_observation() {
    probe(1, 1);
}
