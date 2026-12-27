use ritsu::{channel::oneshot, sync::RwLock, time::timeout, LocalExecutor, Runtime};
use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("no progress")
}
fn pending(future: std::pin::Pin<&mut impl Future>) -> bool {
    future
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending()
}

#[test]
fn a_shielded_section_keeps_its_lock_after_the_caller_left() {
    let runtime = Runtime::new(1, 4).unwrap();
    let lock = Arc::new(RwLock::new(0));
    let (release, gate) = oneshot::channel();
    let mut guard = lock.clone().try_write_owned().unwrap();
    let spawner = runtime.spawner();
    let mut call = Box::pin(spawner.shield(async move {
        *guard = 1;
        gate.await.unwrap();
        *guard = 2;
    }));
    assert!(pending(call.as_mut()));
    drop(call);
    assert!(lock.try_read().is_none());
    release.send(()).unwrap();
    assert_eq!(*within(lock.read()), 2);
    runtime.shutdown();
}

#[test]
fn a_section_waiting_for_capacity_is_dropped_with_its_caller() {
    let runtime = Runtime::new(1, 1).unwrap();
    let (release, gate) = oneshot::channel::<()>();
    let held = runtime.spawn(gate).unwrap();
    let spawner = runtime.spawner();
    let marker = Arc::new(());
    let owned = marker.clone();
    let mut call = Box::pin(spawner.shield(async move { drop(owned) }));
    assert!(pending(call.as_mut()));
    drop(call);
    assert_eq!(Arc::strong_count(&marker), 1);
    release.send(()).unwrap();
    within(held).unwrap().unwrap();
    assert_eq!(within(spawner.shield(async { 7 })), Ok(7));
    runtime.shutdown();
}

#[test]
fn panics_and_shutdown_reach_the_caller() {
    let runtime = Runtime::new(1, 4).unwrap();
    let spawner = runtime.spawner();
    let error = within(spawner.shield(async { panic!("section") })).unwrap_err();
    assert!(error.is_panic());
    let mut call = pin!(spawner.shield(std::future::pending::<()>()));
    assert!(pending(call.as_mut()));
    runtime.shutdown();
    assert!(within(call).unwrap_err().is_cancelled());
    let late = within(spawner.shield(async {}));
    assert!(late.unwrap_err().is_cancelled());
}

#[test]
fn detaching_handles_leave_the_task_running() {
    let runtime = Runtime::new(1, 4).unwrap();
    let (tx, rx) = oneshot::channel();
    let (release, gate) = oneshot::channel::<()>();
    let task = runtime.spawn(async move {
        gate.await.unwrap();
        tx.send(5).unwrap();
    });
    let mut handle = task.unwrap().detach_on_drop();
    assert!(pending(pin!(&mut handle)));
    drop(handle);
    release.send(()).unwrap();
    assert_eq!(within(rx), Ok(5));
    let done = runtime.spawn(async { 6 }).unwrap().detach_on_drop();
    assert_eq!(within(done), Ok(6));
    runtime.shutdown();
}
