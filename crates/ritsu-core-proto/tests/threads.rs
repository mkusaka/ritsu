//! Work on threads that are not workers: blocking jobs, files, names, standard streams and
//! io_uring. It needs only a waker, so the code is that of `ritsu`, and so are most tests.
#[cfg(not(miri))]
mod shim;

#[cfg(not(miri))]
macro_rules! cases {
    ($($(#[$attribute:meta])* $name:ident $file:literal,)*) => {$(
        $(#[$attribute])*
        mod $name {
            use crate::shim as ritsu;
            include!($file);
        }
    )*};
}
#[cfg(not(miri))]
cases! {
    pool "../../ritsu/tests/blocking.rs",
    files "../../ritsu/tests/files.rs",
    fs "../../ritsu/tests/fs.rs",
    stdio "../../ritsu/tests/cases/stdio.rs",
    #[cfg(all(target_os = "linux", feature = "uring"))]
    uring "../../ritsu/tests/cases/uring.rs",
}

use ritsu::blocking::{self, JobError};
use ritsu_core_proto::runtime::Builder;
use std::{
    panic::{panic_any, resume_unwind},
    sync::mpsc,
    thread,
    time::Duration,
};

const LONG: Duration = Duration::from_secs(60);

struct Hostile(mpsc::Sender<thread::ThreadId>);
impl Drop for Hostile {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
        panic!("payload cleanup");
    }
}

#[test]
fn a_task_gets_the_result_the_panic_or_leaves_the_job() {
    let rt = Builder::new(2).build().unwrap();
    let (retired, dropped) = mpsc::channel();
    let task = rt.spawn(async move {
        let error = blocking::spawn(|| -> u8 { resume_unwind(Box::new("lost")) }).await;
        let Err(JobError::Panicked(error)) = error else {
            panic!("wrong result");
        };
        assert_eq!(error.into_panic().downcast_ref(), Some(&"lost"));
        assert!(blocking::spawn(|| panic_any(7)).await.is_err());

        // Hold the result until the race has dropped its receiver.
        let (started, running) = ritsu::channel::oneshot::channel();
        let (release, gate) = mpsc::channel();
        let abandoned = async move {
            let job = blocking::spawn(move || {
                started.send(thread::current().id()).unwrap();
                gate.recv_timeout(LONG).unwrap();
                Hostile(retired)
            });
            job.await.unwrap();
            unreachable!("the job is still gated");
        };
        let thread = ritsu::future::race(abandoned, async { running.await.unwrap() }).await;
        release.send(()).unwrap();
        (thread, blocking::spawn(|| 42).await.unwrap())
    });
    let (thread, answer) = rt.block_on(task).unwrap();
    assert_eq!(answer, 42);
    assert_eq!(dropped.recv_timeout(LONG).unwrap(), thread);
    rt.shutdown(LONG).unwrap();
    #[cfg(miri)]
    wait_for_pool_exit();
}

#[test]
fn shutdown_does_not_wait_for_a_job_and_its_late_result_harms_nothing() {
    let rt = Builder::new(1).build().unwrap();
    let (started, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let (retired, dropped) = mpsc::channel();
    let task = rt.spawn(blocking::spawn(move || {
        started.send(thread::current().id()).unwrap();
        gate.recv_timeout(LONG).unwrap();
        Hostile(retired)
    }));
    let thread = wait.recv_timeout(LONG).unwrap();
    rt.shutdown(LONG).unwrap();
    // The waker of the job belongs to a task that has ended and to a runtime that is gone.
    release.send(()).unwrap();
    assert_eq!(dropped.recv_timeout(LONG).unwrap(), thread);
    let next = Builder::new(1).build().unwrap();
    assert!(next.block_on(task).err().unwrap().is_cancelled());
    next.shutdown(LONG).unwrap();
    #[cfg(miri)]
    wait_for_pool_exit();
}

// The process-wide pool retires idle threads after ten seconds of virtual time.
#[cfg(miri)]
fn wait_for_pool_exit() {
    thread::sleep(Duration::from_secs(11));
}
