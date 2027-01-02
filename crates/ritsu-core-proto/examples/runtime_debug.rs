//! Fixed faults for reproducing the profiler output, including in a feature-off build.
use ritsu::{channel::oneshot, sync::Mutex};
use ritsu_core_proto::runtime::Builder;
use std::{
    future::{poll_fn, Future},
    pin::pin,
    sync::{mpsc, Arc},
    task::{Context, Waker},
    thread,
    time::Duration,
};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let case = args.next().expect("lost, lock, block or panic");
    let dir = args.next().expect("existing capture directory");
    #[cfg(not(feature = "runtime-debug"))]
    let _ = dir;
    #[cfg(feature = "runtime-debug")]
    ritsu_core_proto::debug::start();
    let runtime = Builder::new(1).build().unwrap();
    let (enter, entered) = mpsc::channel();
    let (release, held) = oneshot::channel::<()>();
    let (send, receive) = oneshot::channel::<()>();
    let task = match case.to_str().unwrap() {
        "lost" => runtime.spawn(async move {
            let mut receive = pin!(receive);
            let mut enter = Some(enter);
            poll_fn(|_| {
                // Plant the lost wake at registration without modifying the channel.
                let result = receive
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()));
                if let Some(enter) = enter.take() {
                    enter.send(()).unwrap();
                }
                result
            })
            .await
            .unwrap();
        }),
        "lock" => {
            let lock = Arc::new(Mutex::new(()));
            let first = lock.clone();
            let (taken, confirm) = mpsc::channel();
            runtime
                .spawn(async move {
                    let _guard = first.lock().await;
                    taken.send(()).unwrap();
                    held.await.unwrap();
                })
                .detach();
            confirm.recv_timeout(Duration::from_secs(2)).unwrap();
            runtime.spawn(async move {
                enter.send(()).unwrap();
                let _guard = lock.lock().await;
            })
        }
        "block" => runtime.spawn(async move {
            enter.send(()).unwrap();
            thread::sleep(Duration::from_millis(50));
        }),
        "panic" => runtime.spawn(async move {
            enter.send(()).unwrap();
            held.await.unwrap();
            panic!("fixture panic payload: not in artifacts");
        }),
        _ => panic!("expected lost, lock, block or panic"),
    };
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    #[cfg(feature = "runtime-debug")]
    let _deadline =
        ritsu_core_proto::debug::automatic(dir.into(), Duration::from_millis(25)).unwrap();
    if case == "lost" {
        send.send(()).unwrap();
    }
    let mut release = Some(release);
    if case == "panic" {
        release.take().unwrap().send(()).unwrap();
    }
    thread::sleep(Duration::from_millis(150));
    println!("after 150 ms: task finished={}", task.is_finished());
    if case == "lock" {
        release.take().unwrap().send(()).unwrap();
    }
    drop(task);
}
