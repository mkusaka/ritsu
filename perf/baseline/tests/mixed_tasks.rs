//! Check scheduling boundaries in the locked reference runtimes, without timing them.
use std::{future::poll_fn, sync::mpsc, task::Poll, time::Duration};

#[test]
fn tokio_budget_yields_only_at_participating_operations() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::spawn(async {
            let (send, mut recv) = tokio::sync::mpsc::unbounded_channel();
            for n in 0..256 {
                send.send(n).unwrap();
            }
            let ready = poll_fn(|cx| {
                for n in 0..256 {
                    if recv.poll_recv(cx) == Poll::Pending {
                        return Poll::Ready(n);
                    }
                }
                Poll::Ready(256)
            })
            .await;
            assert_eq!(ready, 128);
            println!("Tokio: {ready} ready receives before Pending, still buffered");
        })
        .await
        .unwrap();
    });
}

#[test]
fn tokio_marked_block_lends_the_only_worker() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::spawn(async {
            let (send, recv) = mpsc::channel();
            let parent = std::thread::current().id();
            let child =
                tokio::spawn(async move { send.send(std::thread::current().id()).unwrap() });
            let other =
                tokio::task::block_in_place(|| recv.recv_timeout(Duration::from_secs(10))).unwrap();
            assert_ne!(other, parent);
            child.await.unwrap();
            println!("Tokio: queued child ran on another thread inside block_in_place");
        })
        .await
        .unwrap();
    });
}

#[test]
fn smol_ticks_a_whole_poll_but_a_peer_can_take_the_neighbour() {
    let executor = smol::Executor::new();
    let (started, wait) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let parent = executor.spawn(async move {
        started.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    std::thread::scope(|threads| {
        threads.spawn(|| assert!(executor.try_tick()));
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        let child = executor.spawn(async move { release.send(()).unwrap() });
        assert!(executor.try_tick());
        smol::block_on(child);
    });
    smol::block_on(parent);
    println!("smol: second ticker took the published child during a stopped poll");
}
