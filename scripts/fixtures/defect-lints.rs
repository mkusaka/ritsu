//! Compile-only source controls. Tests compare the complete set of marked diagnostics.
#![allow(dead_code, unused_variables)]
use std::{
    io::{self, ErrorKind},
    sync::Mutex,
    task::{Context, Poll, Waker},
};

pub fn cloned(lock: &Mutex<()>, observer: &Waker) {
    let guard = lock.lock().unwrap();
    let copy = observer.clone(); // guarded-waker
    drop(guard);
    copy.wake();
}

fn wakes_on_one_branch(lock: &Mutex<()>, cx: &Context<'_>, release: bool) {
    let guard = lock.lock().unwrap();
    if release {
        drop(guard);
        cx.waker().wake_by_ref();
    } else {
        cx.waker().wake_by_ref(); // guarded-waker
    }
}

fn wakes_under_outer_lock(first: &Mutex<()>, second: &Mutex<()>, observer: Waker) {
    let first = first.lock().unwrap();
    let second = second.lock().expect("lock");
    drop(second);
    observer.wake(); // guarded-waker
    drop(first);
}

fn shadowing_does_not_unlock(lock: &Mutex<()>, observer: Waker) {
    let guard = lock.lock().unwrap();
    let guard = String::new();
    drop(guard);
    observer.wake(); // guarded-waker
}

pub fn scope_then_wake(lock: &Mutex<Option<Waker>>) {
    let observer = {
        let mut guard = lock.lock().unwrap();
        guard.take()
    };
    if let Some(observer) = observer {
        observer.wake();
    }
}

pub fn noise(lock: &Mutex<()>, cx: &Context<'_>) {
    let guard = lock.lock().unwrap();
    let _literal = r#"cx.waker().clone(); ErrorKind::Interrupted => Ok(())"#;
    // cx.waker().wake_by_ref();
    let _ = cx.waker().will_wake(cx.waker());
    drop(guard);
}

fn interrupted_write(result: Option<io::Result<()>>) -> io::Result<()> {
    match result {
        Some(Err(error)) if error.kind() == io::ErrorKind::Interrupted => return Ok(()), // interrupted-success
        Some(result) => result,
        None => Err(ErrorKind::TimedOut.into()),
    }
}

fn interrupted_read(kind: ErrorKind) -> Poll<io::Result<usize>> {
    match kind {
        ErrorKind::Interrupted => Poll::Ready(Ok(0)), // interrupted-success
        kind => Poll::Ready(Err(kind.into())),
    }
}

fn retries(mut read: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
    for _ in 0..2 {
        match read() {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
    Err(ErrorKind::Interrupted.into())
}

fn propagates(kind: ErrorKind) -> io::Result<()> {
    match kind {
        ErrorKind::Interrupted => Err(kind.into()),
        _ => Ok(()),
    }
}
