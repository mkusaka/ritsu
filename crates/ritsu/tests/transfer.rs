use ritsu::{
    io::{read_some, AsyncRead, AsyncWrite, Transfer},
    LocalExecutor,
};
use std::{
    future::{pending, Future},
    io,
    task::{Context, Waker},
};
#[derive(Default)]
struct Sink(Vec<u8>, bool);
impl AsyncWrite for Sink {
    async fn write<'a>(&'a mut self, bytes: &'a [u8]) -> io::Result<usize> {
        if self.0.len() == 2 && !self.1 {
            self.1 = true;
            pending::<()>().await;
        }
        self.0.push(bytes[0]);
        Ok(1)
    }
}

#[test]
fn cancelled_writer_resumes_after_confirmed_prefix() {
    let mut sink = Sink::default();
    let mut cursor = Transfer::new(&b"abcd"[..]);
    {
        let mut op = std::pin::pin!(cursor.write_all(&mut sink));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(cursor.position(), 2);
    LocalExecutor::new()
        .run_until(cursor.write_all(&mut sink))
        .unwrap();
    assert_eq!(sink.0, b"abcd");
}

struct Count(usize);
impl AsyncRead for Count {
    async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
        Ok(self.0)
    }
}
impl AsyncWrite for Count {
    async fn write<'a>(&'a mut self, _: &'a [u8]) -> io::Result<usize> {
        Ok(self.0)
    }
}
#[test]
fn invalid_and_zero_counts_cannot_advance() {
    let ex = LocalExecutor::new();
    for (n, r, w) in [
        (
            usize::MAX,
            io::ErrorKind::InvalidData,
            io::ErrorKind::InvalidData,
        ),
        (0, io::ErrorKind::UnexpectedEof, io::ErrorKind::WriteZero),
    ] {
        let mut dst = [0; 4];
        let mut read = Transfer::new(&mut dst[..]);
        assert_eq!(
            ex.run_until(read.read_exact(&mut Count(n)))
                .unwrap_err()
                .kind(),
            r
        );
        assert_eq!(read.position(), 0);
        let mut write = Transfer::new(&dst[..]);
        assert_eq!(
            ex.run_until(write.write_all(&mut Count(n)))
                .unwrap_err()
                .kind(),
            w
        );
        assert_eq!(write.position(), 0);
    }
}
#[cfg(unix)]
#[test]
fn vectored_stream_and_eof_keep_exact_prefix() -> io::Result<()> {
    let (mut a, mut b) = ritsu::io::UnixStream::pair()?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(!ritsu::internal::shutdown_idle_reactor()?);
    LocalExecutor::new().run_until(async move {
        a.write_all(b"abcdef").await?;
        #[cfg(not(miri))]
        a.shutdown(std::net::Shutdown::Write)?;
        // Miri supports socketpair EOF on close but not shutdown(2).
        #[cfg(miri)]
        drop(a);
        let (mut first, mut second) = ([0; 1], [0; 2]);
        let n = b
            .read_vectored(&mut [
                io::IoSliceMut::new(&mut first),
                io::IoSliceMut::new(&mut second),
            ])
            .await?;
        assert!((1..=3).contains(&n));
        assert_eq!(&[first[0], second[0], second[1]][..n], &b"abc"[..n]);
        let mut bytes = [0; 7];
        let mut read = Transfer::new(&mut bytes[..]);
        assert_eq!(
            read.read_exact(&mut b).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(read.position(), 6 - n);
        assert_eq!(&read.into_inner()[..6 - n], &b"abcdef"[n..]);
        b.read_exact(&mut []).await
    })?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        assert!(ritsu::internal::shutdown_idle_reactor()?);
        assert!(!ritsu::internal::shutdown_idle_reactor()?);
        let next = ritsu::io::UnixStream::pair()?;
        drop(next);
        assert!(ritsu::internal::shutdown_idle_reactor()?);
    }
    Ok(())
}

struct Source(&'static [u8], usize);
impl AsyncRead for Source {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.1 += 1;
        if self.1 == 1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = self.0.len().min(dst.len());
        dst[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn copy_cancellation_preserves_loan_suffix_and_terminal_state() {
    let pool = ritsu::io::BufferPool::new(1, 4).unwrap();
    let loan = pool.try_acquire().unwrap();
    let base = loan.as_ptr();
    let mut copy = ritsu::io::CopyState::new(loan).unwrap();
    let mut source = Source(b"abcdefg", 0);
    let mut sink = Sink::default();
    {
        let mut op = std::pin::pin!(copy.run(&mut source, &mut sink));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(copy.written(), 2);
    assert_eq!(copy.pending(), b"cd");
    assert_eq!(copy.pending().as_ptr(), base.wrapping_add(2));
    assert_eq!(source.0, b"efg");
    assert!(pool.try_acquire().is_none());
    let ex = LocalExecutor::new();
    for _ in 0..2 {
        assert_eq!(ex.run_until(copy.run(&mut source, &mut sink)).unwrap(), 7);
        assert_eq!(sink.0, b"abcdefg");
        assert!(copy.pending().is_empty());
        assert_eq!(source.1, 4);
    }
    drop(copy);
    let returned = pool.try_acquire().unwrap();
    assert_eq!(returned.as_ptr(), base);
    assert_eq!(&*returned, &[0; 4]);
}

#[test]
fn copy_rejects_oversized_and_zero_writes_before_next_read() {
    let pool = ritsu::io::BufferPool::new(1, 4).unwrap();
    let mut copy = ritsu::io::CopyState::new(pool.try_acquire().unwrap()).unwrap();
    let ex = LocalExecutor::new();
    let mut bad = Count(5);
    let mut sink = Sink::default();
    assert_eq!(
        ex.run_until(copy.run(&mut bad, &mut sink))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(copy.pending().is_empty());
    let mut source = Source(b"xyz", 0);
    for (n, kind) in [
        (0, io::ErrorKind::WriteZero),
        (4, io::ErrorKind::InvalidData),
    ] {
        assert_eq!(
            ex.run_until(copy.run(&mut source, &mut Count(n)))
                .unwrap_err()
                .kind(),
            kind
        );
        assert_eq!(copy.written(), 0);
        assert_eq!(copy.pending(), b"xyz");
        assert_eq!(source.1, 2);
    }
}

#[test]
fn buffer_cleanup_preserves_primary_panic_and_fifo_credit() {
    use std::{
        future::Future,
        panic::{catch_unwind, AssertUnwindSafe},
        sync::Arc,
        task::{Context, Wake, Waker},
    };
    struct BadWake;
    impl Wake for BadWake {
        fn wake(self: Arc<Self>) {
            panic!("secondary wake");
        }
    }
    struct BadDrop;
    impl Wake for BadDrop {
        fn wake(self: Arc<Self>) {
            drop(self);
        }
    }
    impl Drop for BadDrop {
        fn drop(&mut self) {
            panic!("secondary drop");
        }
    }
    fn primary(f: impl FnOnce()) {
        let error = catch_unwind(AssertUnwindSafe(f)).unwrap_err();
        assert_eq!(error.downcast_ref::<&str>(), Some(&"primary"));
    }
    let pool = ritsu::io::BufferPool::new(1, 8).unwrap();
    let mut held = pool.try_acquire().unwrap();
    held.fill(42);
    let address = held.as_ptr();
    primary(|| {
        let mut cancelled = std::pin::pin!(pool.acquire());
        let waker = Waker::from(Arc::new(BadDrop));
        assert!(cancelled
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        panic!("primary");
    });
    let mut next = std::pin::pin!(pool.acquire());
    primary(|| {
        let mut selected = std::pin::pin!(pool.acquire());
        assert!(selected
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let waker = Waker::from(Arc::new(BadWake));
        assert!(next
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(held);
        panic!("primary");
    });
    let returned = ritsu::LocalExecutor::new().run_until(next);
    assert_eq!(returned.as_ptr(), address);
    assert_eq!(&*returned, &[0; 8]);
    let mut pending = std::pin::pin!(pool.acquire());
    let waker = Waker::from(Arc::new(BadWake));
    assert!(pending
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    primary(move || {
        let _held = returned;
        panic!("primary");
    });
    let final_loan = ritsu::LocalExecutor::new().run_until(pending);
    assert_eq!(final_loan.as_ptr(), address);
    drop(final_loan);
    assert_eq!(pool.available(), 1);
}

#[test]
fn bounded_copy_resumes_without_reading_the_following_frame() {
    let pool = ritsu::io::BufferPool::new(1, 16).unwrap();
    let mut copy = ritsu::io::CopyState::new(pool.try_acquire().unwrap()).unwrap();
    let ex = LocalExecutor::new();
    let mut source = Source(b"hellonext", 0);
    let mut sink = Sink::default();
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut sink, 0))
            .unwrap(),
        0
    );
    assert_eq!(source.1, 0);
    {
        let mut op = std::pin::pin!(copy.run_to(&mut source, &mut sink, 5));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(source.0, b"next");
    assert_eq!(copy.written(), 2);
    assert_eq!(copy.pending(), b"llo");
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut Count(2), 3))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(copy.pending(), b"llo");
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut sink, 3))
            .unwrap(),
        3
    );
    assert_eq!(copy.pending(), b"lo");
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut sink, 2))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    for _ in 0..2 {
        assert_eq!(
            ex.run_until(copy.run_to(&mut source, &mut sink, 5))
                .unwrap(),
            5
        );
    }
    assert_eq!(source.1, 2);
    assert_eq!(sink.0, b"hello");
    assert_eq!(ex.run_until(copy.run(&mut source, &mut sink)).unwrap(), 9);
    assert_eq!(sink.0, b"hellonext");
}

#[test]
fn bounded_copy_checks_short_frames_and_terminal_repolls() {
    let pool = ritsu::io::BufferPool::new(1, 2).unwrap();
    let mut copy = ritsu::io::CopyState::new(pool.try_acquire().unwrap()).unwrap();
    let mut source = Source(b"abc", 0);
    let mut sink = Sink(Vec::new(), true);
    let ex = LocalExecutor::new();
    for _ in 0..2 {
        assert_eq!(
            ex.run_until(copy.run_to(&mut source, &mut sink, u64::MAX))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(copy.written(), 3);
        assert_eq!(source.1, 4);
    }
    assert_eq!(sink.0, b"abc");
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut sink, 3))
            .unwrap(),
        3
    );
}

#[test]
fn bounded_copy_charges_every_short_write_across_a_budget_yield() {
    const LEN: usize = ritsu::coop::DEFAULT_BUDGET as usize + 3;
    let pool = ritsu::io::BufferPool::new(1, LEN).unwrap();
    let mut copy = ritsu::io::CopyState::new(pool.try_acquire().unwrap()).unwrap();
    let mut source = Source(&[42; LEN], 1);
    let mut sink = Sink(Vec::new(), true);
    let ex = LocalExecutor::new();
    ex.run_until(async {
        let mut op = std::pin::pin!(copy.run_to(&mut source, &mut sink, LEN as u64));
        assert!(op
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    });
    // One read consumed the first unit. Each write accepted one byte.
    assert_eq!(copy.written() + 1, u64::from(ritsu::coop::DEFAULT_BUDGET));
    assert_eq!(copy.pending(), &[42; 4]);
    assert_eq!(
        ex.run_until(copy.run_to(&mut source, &mut sink, LEN as u64))
            .unwrap(),
        LEN as u64
    );
    assert_eq!(sink.0, [42; LEN]);
    assert_eq!(source.1, 2);
}

#[test]
fn selected_pool_waiter_cancels_inside_its_own_callback() {
    use ritsu::io::{BufferPool, OwnedBuffer};
    use std::{
        pin::Pin,
        sync::{Arc, Mutex},
        task::{Poll, Wake},
    };

    type Waiting = Pin<Box<dyn Future<Output = OwnedBuffer> + Send>>;
    struct Cancel(Mutex<Option<Waiting>>);
    impl Wake for Cancel {
        fn wake(self: Arc<Self>) {
            let ticket = self.0.lock().unwrap().take().unwrap();
            drop(ticket);
        }
    }

    let pool = BufferPool::new_aligned(1, 17, 64).unwrap();
    let mut held = pool.try_acquire().unwrap();
    let address = held.as_ptr();
    held.fill(0xa5);
    let copy = pool.clone();
    let mut first: Waiting = Box::pin(async move { copy.acquire().await });
    let cancel = Arc::new(Cancel(Mutex::new(None)));
    let waker = Waker::from(cancel.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(first.as_mut().poll(&mut cx).is_pending());
    *cancel.0.lock().unwrap() = Some(first);
    let mut second = std::pin::pin!(pool.acquire());
    let mut third = std::pin::pin!(pool.acquire());
    let mut next = Context::from_waker(Waker::noop());
    assert!(second.as_mut().poll(&mut next).is_pending());
    assert!(third.as_mut().poll(&mut next).is_pending());

    // Returning the loan synchronously drops the first selected future.
    drop(held);
    assert!(cancel.0.lock().unwrap().is_none());
    assert!(pool.try_acquire().is_none());
    assert!(third.as_mut().poll(&mut next).is_pending());
    let Poll::Ready(buffer) = second.as_mut().poll(&mut next) else {
        panic!("the second waiter lost the reservation");
    };
    assert_eq!(buffer.as_ptr(), address);
    assert_eq!(&*buffer, &[0; 17]);
    drop(buffer);
    let Poll::Ready(last) = third.as_mut().poll(&mut next) else {
        panic!("the third waiter lost the next reservation");
    };
    assert_eq!(last.as_ptr(), address);
    drop(last);
    assert_eq!(pool.available(), 1);
}

#[test]
fn an_interrupted_unconstrained_read_returns_to_its_caller() {
    use ritsu::{coop::unconstrained, io::append_some};
    use std::{pin::pin, task::Poll};

    // A finite script proves the first poll returns control without hanging a test.
    let mut cx = Context::from_waker(Waker::noop());
    let mut source = Source(b"a", 0);
    let mut dst = [0];
    {
        let mut read = pin!(unconstrained(read_some(&mut source, &mut dst)));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(1))));
    }
    assert_eq!(&dst, b"a");

    let mut source = Source(b"b", 0);
    let mut dst = vec![];
    {
        let mut read = pin!(unconstrained(append_some(&mut source, &mut dst, 1)));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(1))));
    }
    assert_eq!(&dst, b"b");
}

#[test]
fn a_polled_read_spends_its_budget_on_interruptions() {
    use ritsu::{
        coop::DEFAULT_BUDGET,
        io::{poll_read_some, PollRead, PollState},
    };
    use std::{future::poll_fn, task::Poll};

    struct Reader(u32);
    impl PollRead for Reader {
        fn poll_read(
            &mut self,
            _: &mut PollState,
            _: &mut Context<'_>,
            dst: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            if self.0 == 0 {
                dst[0] = b'a';
                return Poll::Ready(Ok(1));
            }
            self.0 -= 1;
            Poll::Ready(Err(io::ErrorKind::Interrupted.into()))
        }
    }

    let mut state = PollState::new();
    let mut dst = [0];
    let mut source = Reader(1);
    let cx = &mut Context::from_waker(Waker::noop());
    assert!(poll_read_some(&mut source, &mut state, cx, &mut dst).is_pending());
    assert!(matches!(
        poll_read_some(&mut source, &mut state, cx, &mut dst),
        Poll::Ready(Ok(1))
    ));

    let mut source = Reader(2 * DEFAULT_BUDGET);
    let mut yielded = false;
    let count = LocalExecutor::new().run_until(poll_fn(|cx| {
        let result = poll_read_some(&mut source, &mut state, cx, &mut dst);
        yielded |= result.is_pending();
        result
    }));
    assert!(yielded);
    assert_eq!(count.unwrap(), 1);
    assert_eq!(&dst, b"a");
}

#[test]
fn one_checked_read_repeats_interruptions_and_refuses_impossible_counts() {
    struct Script(Vec<io::Result<usize>>);
    impl AsyncRead for Script {
        async fn read<'a>(&'a mut self, _: &'a mut [u8]) -> io::Result<usize> {
            self.0.remove(0)
        }
    }
    let interrupted = || Err(io::ErrorKind::Interrupted.into());
    let run = |script| {
        let mut source = Script(script);
        let result = LocalExecutor::new().run_until(read_some(&mut source, &mut [0; 4]));
        assert!(source.0.is_empty());
        result.map_err(|error| error.kind())
    };
    assert_eq!(run(vec![interrupted(), interrupted(), Ok(4)]), Ok(4));
    assert_eq!(run(vec![Ok(0)]), Ok(0));
    assert_eq!(run(vec![Ok(5)]), Err(io::ErrorKind::InvalidData));
    let reset = io::ErrorKind::ConnectionReset;
    assert_eq!(run(vec![interrupted(), Err(reset.into())]), Err(reset));
}
