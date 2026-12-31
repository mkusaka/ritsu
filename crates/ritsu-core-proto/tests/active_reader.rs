//! Run under one-CPU affinity on Linux. The second worker cannot park or
//! run a helper: one worker blocks, the other keeps a compute turn ready.
#![cfg(all(feature = "few-cpus", target_os = "linux", not(miri)))]
use ritsu_core_proto::{
    runtime::{Builder, Spawner},
    unix::UnixStream,
};
use std::{
    future::{poll_fn, Future},
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, OnceLock,
    },
    task::{Context, Wake, Waker},
    thread::{self, ThreadId},
    time::Duration,
};

struct Record(Waker, Arc<OnceLock<ThreadId>>);
impl Wake for Record {
    fn wake(self: Arc<Self>) {
        self.1.get_or_init(|| thread::current().id());
        self.0.wake_by_ref();
    }
}

async fn read() {
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    let wake = Arc::new(OnceLock::new());
    let seen = wake.clone();
    let overtaken = Arc::new(AtomicBool::new(false));
    let ran = overtaken.clone();
    let busy = Spawner::current().unwrap().spawn(async move {
        writer.write_all(b"x").await.unwrap();
        loop {
            ritsu::coop::yield_now().await;
            if seen.get().is_some() {
                ran.store(true, Relaxed);
            }
        }
    });
    let mut byte = [0];
    {
        let mut read = pin!(reader.read_exact(&mut byte));
        poll_fn(|cx| {
            if let Some(by) = wake.get() {
                assert_eq!(*by, thread::current().id());
            }
            let waker = Waker::from(Arc::new(Record(cx.waker().clone(), wake.clone())));
            read.as_mut().poll(&mut Context::from_waker(&waker))
        })
        .await
        .unwrap();
    }
    assert_eq!(byte, *b"x");
    assert!(!overtaken.load(Relaxed), "another compute poll after wake");
    assert_eq!(wake.get(), Some(&thread::current().id()));
    drop(busy);
}

#[test]
fn active_worker_wakes_and_polls_each_reader() {
    if thread::available_parallelism().unwrap().get() != 1 {
        return;
    }
    let builder = Builder::new(2);
    #[cfg(feature = "replacement-candidate")]
    let builder = builder.replacement_candidate(
        std::env::var("RITSU_TEST_CANDIDATE_LAYOUT").as_deref() != Ok("shared"),
    );
    #[cfg(all(feature = "own-event-queues", not(feature = "replacement-candidate")))]
    let builder = builder.own_event_queues();
    let rt = builder.build().unwrap();
    let limit = Duration::from_secs(10);
    let (started, blocked) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let blocker = rt.spawn(async move {
        started.send(()).unwrap();
        wait.recv_timeout(limit).unwrap();
    });
    blocked.recv_timeout(limit).unwrap();
    let (done, result) = mpsc::channel();
    let reads = rt.spawn(async move {
        // Round-robin registration covers the blocked owner's shard too.
        read().await;
        read().await;
        done.send(()).unwrap();
    });
    let progress = result.recv_timeout(limit);
    release.send(()).unwrap();
    progress.unwrap();
    rt.block_on(reads).unwrap();
    rt.block_on(blocker).unwrap();
    rt.shutdown(limit).unwrap();
}
