//! The process-wide blocking pool and its users.
use ritsu::{
    blocking::{self, JobError},
    fs::FileSystem,
    io, JoinError, LocalExecutor,
};
use std::{
    panic::{panic_any, resume_unwind},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[path = "support/runtimes.rs"]
mod runtimes;

const LONG: Duration = Duration::from_secs(60);

struct Hostile(mpsc::Sender<thread::ThreadId>);
impl Drop for Hostile {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
        panic!("payload cleanup");
    }
}

#[test]
fn it_serves_every_executor_and_returns_panics() {
    let ex = LocalExecutor::new();
    let caller = thread::current().id();
    let other = ex.run_until(blocking::spawn(|| thread::current().id()));
    assert_ne!(other.unwrap(), caller);
    let error = ex
        .run_until(blocking::spawn(|| -> u8 {
            resume_unwind(Box::new("lost"))
        }))
        .unwrap_err();
    assert_eq!(error.to_string(), "blocking task panicked: lost");
    let JobError::Panicked(error) = error else {
        panic!("wrong error");
    };
    assert_eq!(error.into_panic().downcast_ref(), Some(&"lost"));
    let error = ex.run_until(blocking::spawn(|| panic_any(7))).unwrap_err();
    let error = std::io::Error::from(error);
    let inner = error.into_inner().unwrap();
    assert!(inner.downcast::<JoinError>().unwrap().is_panic());

    for start in runtimes::ALL {
        let rt = start(2, 4).unwrap();
        let (retired, dropped) = mpsc::channel();
        let task = rt.spawn(async move {
            // Hold the result until the race has dropped its receiver.
            let (started, running) = ritsu::channel::oneshot::channel();
            let (release, gate) = mpsc::channel();
            let abandoned = async move {
                blocking::spawn(move || {
                    started.send(thread::current().id()).unwrap();
                    gate.recv_timeout(LONG).unwrap();
                    Hostile(retired)
                })
                .await
                .unwrap();
                unreachable!("the producer is still gated");
            };
            let worker = ritsu::future::race(abandoned, async { running.await.unwrap() }).await;
            release.send(()).unwrap();
            (worker, blocking::spawn(|| 42).await.unwrap())
        });
        let (worker, answer) = rt.block_on(task.unwrap()).unwrap();
        assert_eq!(answer, 42);
        assert_eq!(dropped.recv_timeout(LONG).unwrap(), worker);
    }
}

#[test]
fn dropping_a_published_but_unobserved_result_runs_its_destructor_here() {
    use std::{
        future::Future,
        sync::Arc,
        task::{Context, Wake, Waker},
    };

    struct Published(mpsc::Sender<()>);
    impl Wake for Published {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
        }
    }
    struct Output(mpsc::Sender<thread::ThreadId>);
    impl Drop for Output {
        fn drop(&mut self) {
            self.0.send(thread::current().id()).unwrap();
        }
    }

    let (release, gate) = mpsc::channel();
    let (published, ready) = mpsc::channel();
    let (retired, dropped) = mpsc::channel();
    let mut wait = Box::pin(blocking::spawn(move || {
        gate.recv_timeout(LONG).unwrap();
        Output(retired)
    }));
    let waker = Waker::from(Arc::new(Published(published)));
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    release.send(()).unwrap();
    ready.recv_timeout(LONG).unwrap();
    drop(wait);
    assert_eq!(dropped.recv_timeout(LONG).unwrap(), thread::current().id());
}

#[test]
fn a_runtime_does_not_wait_for_the_shared_pool() {
    for start in runtimes::ALL {
        let rt = start(1, 1).unwrap();
        let (started, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let task = rt.spawn(blocking::spawn(move || {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap_err()
        }));
        wait.recv_timeout(LONG).unwrap();
        rt.shutdown_timeout(LONG).unwrap();
        let error = LocalExecutor::new().run_until(task.unwrap()).err();
        assert!(error.unwrap().is_cancelled());
        drop(release);
    }
}

#[test]
fn files_and_names_need_no_private_pool() {
    let rt = ritsu::Runtime::new(2, 4).unwrap();
    let path = std::env::temp_dir().join(format!("ritsu-shared-{}", std::process::id()));
    let name = path.clone();
    let task = rt.spawn(async move {
        // The file borrows a static, so a spawned task can own it.
        let fs = FileSystem::shared();
        let file = fs.create(&name).await?;
        file.write_all(b"shared".to_vec()).await?;
        let owned = file.write_owned(b"!".to_vec()).await?;
        assert_eq!((owned.0, owned.1?), (b"!".to_vec(), 1));
        file.close().await?;
        let bytes = fs.read(&name).await?;
        fs.remove_file(&name).await?;
        let missing = fs.read(&name).await.unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        let refused = fs.drain().await.unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
        fs.metadata(std::env::temp_dir()).await?;
        Ok::<_, std::io::Error>(bytes)
    });
    assert_eq!(rt.block_on(task.unwrap()).unwrap().unwrap(), b"shared!");

    let listener = io::TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let port = listener.local_addr().unwrap().port();
    rt.block_on(async {
        let fs = FileSystem::shared();
        let peer = io::TcpStream::connect_host(fs, "127.0.0.1", port, LONG).await;
        assert_eq!(peer.unwrap().peer_addr().unwrap().port(), port);
        listener.accept().await.unwrap();
    });
}

// Runs in a child process, which ends with one job blocked and one idle thread.
#[test]
#[ignore = "started by the_process_exits_with_a_job_still_blocked"]
fn leave_a_job_blocked() {
    let ex = LocalExecutor::new();
    ex.run_until(blocking::spawn(|| ())).unwrap();
    let (started, wait) = mpsc::channel();
    let stuck = blocking::spawn(move || {
        started.send(()).unwrap();
        loop {
            thread::park();
        }
    });
    let stuck = ex.spawn_local(async move {
        let _: Result<(), _> = stuck.await;
    });
    while wait.try_recv().is_err() {
        ex.run_until(ritsu::coop::yield_now());
    }
    drop(stuck);
}

#[test]
fn the_process_exits_with_a_job_still_blocked() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "leave_a_job_blocked", "--ignored"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + LONG;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            child.kill().unwrap();
            panic!("the pool kept the process alive");
        }
        thread::sleep(Duration::from_millis(5));
    };
    assert!(status.success());
}
