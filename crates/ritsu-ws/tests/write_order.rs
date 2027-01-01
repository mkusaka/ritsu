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
    sync::Arc,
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
