//! The same hostile reader and self-waking task for both native drivers.
use std::{
    future::{poll_fn, Future},
    sync::{mpsc, Arc, Mutex},
    task::{Poll, Wake, Waker},
    thread::{self, ThreadId},
};

struct Reader {
    caller: ThreadId,
    retired: mpsc::Sender<ThreadId>,
    finish: mpsc::Sender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
}
impl Wake for Reader {
    fn wake(self: Arc<Self>) {
        drop(self);
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        let here = thread::current().id();
        let _ = self.retired.send(here);
        // Let the write callback return but stop teardown until the task runs again.
        // On the offending worker report the cycle instead of hanging the test.
        if here != self.caller {
            let _ = self.finish.send(());
            let _ = self.resume.lock().unwrap().recv();
        }
    }
}

pub(super) fn reader(finish: mpsc::Sender<()>) -> (Waker, impl Future<Output = ThreadId>) {
    let caller = thread::current().id();
    let (retired, drops) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let reader = Arc::new(Reader {
        caller,
        retired,
        finish,
        resume: Mutex::new(resume),
    });
    let mut turns = 0;
    let repoll = poll_fn(move |cx| {
        if let Ok(id) = drops.try_recv() {
            assert!(turns > 0);
            assert_eq!(thread::current().id(), caller);
            let _ = release.send(());
            return Poll::Ready(id);
        }
        turns += 1;
        assert!(turns <= 1024, "no write delivery");
        cx.waker().wake_by_ref();
        Poll::Pending
    });
    (reader.into(), repoll)
}
