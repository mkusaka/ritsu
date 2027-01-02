/// Exercise the actual pump with a synthetic listener. Its second accept
/// is woken from inside a connection poll that immediately blocks its worker.
pub fn rescue(count: usize) {
    use ritsu_core_proto::runtime::Builder;
    use std::sync::{mpsc, Mutex};
    use std::task::Waker;
    use std::thread::{self, ThreadId};
    use std::time::Instant;

    struct Listener {
        first: Mutex<Option<mpsc::Receiver<Waker>>>,
        register: mpsc::Sender<Waker>,
        stamp: Mutex<mpsc::Receiver<(Instant, ThreadId)>>,
        stop: CancellationToken,
    }
    impl Accept for Listener {
        type Stream = mpsc::Receiver<Waker>;
        async fn accept(&self) -> io::Result<(Self::Stream, SocketAddr)> {
            if let Some(stream) = self.first.lock().unwrap().take() {
                return Ok((stream, ([127, 0, 0, 1], 1).into()));
            }
            let mut registered = false;
            std::future::poll_fn(|cx| {
                if !registered {
                    self.register.send(cx.waker().clone()).unwrap();
                    registered = true;
                } else if let Ok((start, held)) = self.stamp.lock().unwrap().try_recv() {
                    let us = start.elapsed().as_micros();
                    let other = usize::from(held != thread::current().id());
                    assert!(Spawner::current().is_some());
                    println!("{us} {other}");
                    self.stop.cancel();
                }
                Poll::Pending
            })
            .await
        }
    }

    assert!(matches!(count, 40 | 200));
    // No free peer. Abort from within the only handler and don't unblock it
    // until the caller has reported the still-running connection.
    if count == 200 {
        let rt = Builder::new(1)
            .replacement_candidate(false)
            .limit(1)
            .build()
            .unwrap();
        let (register, wait) = mpsc::channel();
        let (_start, stamp) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let blocked = Arc::new(Mutex::new(blocked));
        let stop = CancellationToken::new();
        let listener = Listener {
            first: Mutex::new(Some(wait)),
            register,
            stamp: Mutex::new(stamp),
            stop: stop.clone(),
        };
        let mut config = ServeConfig::default();
        config.grace = Duration::MAX;
        config.cleanup = Duration::from_millis(10);
        let abort = config.abort.clone();
        let connect = move |wait: mpsc::Receiver<Waker>, _, _| {
            let (abort, blocked) = (abort.clone(), blocked.clone());
            async move {
                let _waker = wait.recv_timeout(Duration::from_secs(1)).unwrap();
                abort.cancel();
                blocked
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
                Ok(())
            }
        };
        let report = rt
            .block_on(accept_loop(listener, rt.spawner(), config, stop, connect))
            .unwrap();
        release.send(()).unwrap();
        assert_eq!(
            (report.accepted, report.aborted, report.running.len()),
            (1, 1, 1)
        );
    }
    let mut builder = Builder::new(2).replacement_candidate(false).limit(1);
    if count == 40 {
        builder = builder.watch(None);
    }
    let rt = builder.build().unwrap();
    for n in 0..count {
        let (register, wait) = mpsc::channel();
        let (start, stamp) = mpsc::channel();
        let stop = CancellationToken::new();
        let listener = Listener {
            first: Mutex::new(Some(wait)),
            register,
            stamp: Mutex::new(stamp),
            stop: stop.clone(),
        };
        let connect = move |wait: mpsc::Receiver<Waker>, _, _| {
            let start = start.clone();
            async move {
                let waker = wait.recv_timeout(Duration::from_secs(1)).unwrap();
                thread::sleep(Duration::from_millis((n % 7) as u64));
                start
                    .send((Instant::now(), thread::current().id()))
                    .unwrap();
                waker.wake();
                thread::sleep(Duration::from_millis(50));
                Ok(())
            }
        };
        let serving = accept_loop(
            listener,
            rt.spawner(),
            ServeConfig::default(),
            stop,
            connect,
        );
        let report = rt.block_on(serving).unwrap();
        assert_eq!((report.accepted, report.aborted, report.failed), (1, 0, 0));
    }
}
