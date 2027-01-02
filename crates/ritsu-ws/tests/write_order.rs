use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::TestClock,
    LocalExecutor,
};
use ritsu_ws::{frame::Role, Config, WebSocket};
use std::{
    future::{poll_fn, Future},
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
};

struct Observer;

#[allow(
    clippy::manual_noop_waker,
    reason = "the test observes the waker destructor"
)]
impl Wake for Observer {
    fn wake(self: Arc<Self>) {}
}

impl Drop for Observer {
    fn drop(&mut self) {
        panic!("retiring timer observer");
    }
}

#[derive(Default)]
struct Stream {
    attempted: bool,
    bytes: Vec<u8>,
}

impl AsyncRead for Stream {
    async fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        std::future::pending().await
    }
}

impl AsyncWrite for Stream {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        poll_fn(|_| {
            if !self.attempted {
                self.attempted = true;
                Poll::Pending
            } else {
                self.bytes.extend_from_slice(bytes);
                Poll::Ready(Ok(bytes.len()))
            }
        })
        .await
    }
}

#[test]
fn ready_output_precedes_retirement_of_the_outer_timer_observer() {
    let mut config = Config::default();
    config.send_timeout = None;
    let mut socket = WebSocket::new(Stream::default(), Role::Server, config, vec![]).unwrap();
    socket.queue("once").unwrap();
    let clock = TestClock::new();
    clock.enter(|| {
        let mut send = pin!(socket.flush());
        let waker = Waker::from(Arc::new(Observer));
        assert!(send
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        // Only the outer timer owns the old observer when the write becomes ready.
        drop(waker);
        let panic = catch_unwind(AssertUnwindSafe(|| {
            send.as_mut().poll(&mut Context::from_waker(Waker::noop()))
        }))
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"retiring timer observer")
        );
    });
    clock
        .run_until(&LocalExecutor::new(), socket.flush())
        .unwrap();
    assert_eq!(socket.get_ref().bytes, b"\x81\x04once");
}

#[derive(Clone, Default)]
struct CutWire(Arc<Mutex<Vec<u8>>>);

impl AsyncRead for CutWire {
    async fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        std::future::pending().await
    }
}

impl AsyncWrite for CutWire {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        ritsu::coop::yield_now().await;
        self.0.lock().unwrap().push(bytes[0]);
        Ok(1)
    }

    async fn flush(&mut self) -> io::Result<()> {
        ritsu::coop::yield_now().await;
        self.0.lock().unwrap().push(b'!'); // A flush marker, not a wire byte.
        Ok(())
    }
}

fn cut<T>(polls: usize, operation: impl Future<Output = T>) -> Option<T> {
    let mut operation = pin!(operation);
    let cx = &mut Context::from_waker(Waker::noop());
    for _ in 0..polls {
        if let Poll::Ready(result) = operation.as_mut().poll(cx) {
            return Some(result);
        }
    }
    None
}

#[test]
fn every_short_write_and_flush_cut_preserves_accepted_frames() {
    const EXPECTED: &[u8] = b"\x81\x03old!\x81\x03new!";
    let mut config = Config::default();
    config.send_timeout = None;
    config.write_buffer = 1; // The new send first has to flush the old frame.
    for split in [false, true] {
        let clock = TestClock::new();
        clock.enter(|| {
            for polls in 0..40 {
                let wire = CutWire::default();
                let mut ws =
                    WebSocket::new(wire.clone(), Role::Server, config.clone(), vec![]).unwrap();
                ws.queue("old").unwrap();
                let result = if split {
                    let (_rx, mut tx) = ws.into_split(|stream| (stream.clone(), stream));
                    let result = cut(polls, tx.send("new"));
                    assert!(EXPECTED.starts_with(&wire.0.lock().unwrap()));
                    if tx.accepted() == 1 {
                        cut(40, tx.send("new")).unwrap().unwrap();
                    } else {
                        cut(40, tx.flush()).unwrap().unwrap();
                    }
                    assert_eq!(tx.accepted(), 2);
                    result
                } else {
                    let result = cut(polls, ws.send("new"));
                    assert!(EXPECTED.starts_with(&wire.0.lock().unwrap()));
                    if ws.accepted() == 1 {
                        cut(40, ws.send("new")).unwrap().unwrap();
                    } else {
                        cut(40, ws.flush()).unwrap().unwrap();
                    }
                    assert_eq!(ws.accepted(), 2);
                    result
                };
                assert_eq!(
                    *wire.0.lock().unwrap(),
                    EXPECTED,
                    "split={split}, cut={polls}"
                );
                if let Some(result) = result {
                    result.unwrap();
                    assert!(polls > 10);
                    return;
                }
            }
            panic!("the cuts never completed a send, split={split}");
        });
    }
}
