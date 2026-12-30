use ritsu::io::{Async, PollState};
use std::{
    future::poll_fn,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn state_replaces_wakers_and_cancels_both_directions() {
    within(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let old = Arc::new(Count::default());
        let current = Arc::new(Count::default());
        let read = |mut s: &UnixStream| s.read(&mut [0]);
        for count in [&old, &current] {
            let waker = Waker::from(count.clone());
            let mut cx = Context::from_waker(&waker);
            assert!(a.poll_read_with(&mut state, &mut cx, read).is_pending());
            assert_eq!(Arc::strong_count(count), 3);
        }
        assert_eq!(Arc::strong_count(&old), 1);
        let mut sender = a.get_ref();
        loop {
            match sender.write(&[1; 8192]) {
                Ok(n) => assert!(n > 0),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        let writer = Arc::new(Count::default());
        let waker = Waker::from(writer.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(a
            .poll_write_with(&mut state, &mut cx, |mut s| s.write(b"x"))
            .is_pending());
        drop(state);
        assert_eq!(Arc::strong_count(&current), 1);
        // A write edge can already be in flight, but the registration
        // must not keep its waker while the peer is idle.
        poll_fn(|cx| {
            if Arc::strong_count(&writer) == 2 {
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        })
        .await;
        b.write_all(b"r").unwrap();
        assert_eq!(old.0.load(SeqCst), 0);
        assert_eq!(current.0.load(SeqCst), 0);
        let mut next = PollState::new();
        assert_eq!(
            poll_fn(|cx| a.poll_read_with(&mut next, cx, read))
                .await
                .unwrap(),
            1
        );
    });
}

#[test]
fn data_arriving_before_subscription_is_read_in_the_same_poll() {
    within(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let mut cx = Context::from_waker(Waker::noop());
        let mut attempts = 0;
        let result = a.poll_read_with(&mut state, &mut cx, |mut fd| {
            attempts += 1;
            if attempts == 1 {
                b.write_all(b"e")?;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let mut byte = [0];
            fd.read_exact(&mut byte)?;
            Ok(byte[0])
        });
        assert!(matches!(result, std::task::Poll::Ready(Ok(b'e'))));
        assert_eq!(attempts, 2);
    });
}

#[test]
fn removal_ends_both_pending_polls() {
    within(async {
        for extract in [true, false] {
            let (mut fd, _peer) = UnixStream::pair().unwrap();
            fd.set_nonblocking(true).unwrap();
            let bytes = [0; 4096];
            loop {
                if let Err(e) = fd.write_all(&bytes) {
                    assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                    break;
                }
            }
            let mut owner = Some(Async::new(fd).unwrap());
            let mut state = PollState::new();
            let reader = Arc::<Count>::default();
            let writer = Arc::<Count>::default();
            let read =
                |owner: &Option<Async<UnixStream>>, state: &mut PollState, cx: &mut Context<'_>| {
                    let Some(socket) = owner else {
                        return std::task::Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
                    };
                    socket.poll_read_with(state, cx, |mut s| s.read(&mut [0]))
                };
            let r = Waker::from(reader.clone());
            let w = Waker::from(writer.clone());
            let mut cx = Context::from_waker(&r);
            assert!(read(&owner, &mut state, &mut cx).is_pending());
            let mut write_cx = Context::from_waker(&w);
            assert!(owner
                .as_ref()
                .unwrap()
                .poll_write_with(&mut state, &mut write_cx, |mut s| s.write(&bytes))
                .is_pending());
            assert_eq!((reader.0.load(SeqCst), writer.0.load(SeqCst)), (0, 0));
            let socket = owner.take().unwrap();
            let _open = if extract {
                Some(socket.into_inner().unwrap())
            } else {
                drop(socket);
                None
            };
            assert_eq!((reader.0.load(SeqCst), writer.0.load(SeqCst)), (1, 1));
            assert!(
                matches!(read(&owner, &mut state, &mut cx), std::task::Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::NotConnected)
            );
        }
    });
}

#[test]
fn an_old_state_cannot_cancel_a_reused_descriptor() {
    within(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut old = PollState::new();
        let mut cx = Context::from_waker(Waker::noop());
        let read = |mut s: &UnixStream| s.read(&mut [0]);
        assert!(a.poll_read_with(&mut old, &mut cx, read).is_pending());
        let a = Async::new(a.into_inner().unwrap()).unwrap();
        let mut next = PollState::new();
        assert!(a.poll_read_with(&mut next, &mut cx, read).is_pending());
        drop(old);
        b.write_all(b"x").unwrap();
        assert_eq!(
            poll_fn(|cx| a.poll_read_with(&mut next, cx, read))
                .await
                .unwrap(),
            1
        );
    });
}
