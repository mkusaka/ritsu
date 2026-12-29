#[test]
fn interrupted_polls_and_exhausted_budget_retry_with_a_wake() {
    let (a, _b) = UnixStream::pair().unwrap();
    let a = Async::new(a).unwrap();
    let count = Arc::new(Count::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut state = PollState::new();
    let mut attempts = 0;
    let mut poll = || {
        coop::scoped(|| {
            a.poll_read_with(&mut state, &mut cx, |_| {
                attempts += 1;
                if attempts <= coop::DEFAULT_BUDGET {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(attempts)
            })
        })
    };
    assert!(poll().is_pending());
    assert_eq!(count.get(), 1);
    assert!(matches!(poll(), Poll::Ready(Ok(n)) if n == coop::DEFAULT_BUDGET + 1));
}

#[test]
fn into_inner_releases_the_registration_and_keeps_the_descriptor() {
    let (a, mut b) = UnixStream::pair().unwrap();
    let a = Async::new(a).unwrap();
    let number = a.as_raw_fd();
    let mut a = a.into_inner().unwrap();
    assert_eq!(a.as_raw_fd(), number);
    b.write_all(b"k").unwrap();
    assert_eq!(byte(&a).unwrap(), b'k');
    a.write_all(b"r").unwrap();
    // The same descriptor can register again.
    let a = Async::new(a).unwrap();
    b.write_all(b"n").unwrap();
    let read = LocalExecutor::new().run_until(timeout(LIMIT, a.read_with(byte)));
    assert_eq!(read.unwrap().unwrap(), b'n');
}
