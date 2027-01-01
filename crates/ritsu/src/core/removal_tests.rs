use super::*;
use crate::moving_core::{
    runtime,
    source::{Io, Side},
    LocalExecutor,
};
use std::{
    cell::Cell,
    future::Future,
    os::unix::net::UnixStream,
    pin::Pin,
    sync::mpsc,
    task::{Context, Wake},
    thread::{self, ThreadId},
};

type Cut = Box<dyn FnOnce(&Arc<Readiness>)>;
thread_local! {
    static LOOKUP: Cell<Option<Cut>> = const { Cell::new(None) };
}

pub(super) fn after_lookup(source: &Arc<Readiness>) {
    if let Some(cut) = LOOKUP.take() {
        cut(source);
    }
}

#[path = "../io/removal_probe.rs"]
mod probe;

struct Writer {
    removed: Mutex<mpsc::Receiver<()>>,
    retained: Mutex<Option<Arc<Readiness>>>,
}
impl Wake for Writer {
    fn wake(self: Arc<Self>) {
        // Don't leave delivery until the other thread has retired the socket.
        self.removed.lock().unwrap().recv().unwrap();
    }
}

#[derive(Clone, Copy, Debug)]
enum Removal {
    Drop,
    Extract,
    Promote,
    Close,
}

async fn replay(removal: Removal, clone_source: bool) -> (ThreadId, ThreadId) {
    let caller = thread::current().id();
    let local = crate::moving_core::executor::current();
    let home = runtime::nearest().ok().map(|(home, _)| home);
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let mut socket = Io::own(fd);
    let (finish, removed) = mpsc::channel();
    let (reader, repoll) = probe::reader(finish.clone());
    let writer = Arc::new(Writer {
        removed: Mutex::new(removed),
        retained: Mutex::new(None),
    });
    let blocked = |_: &UnixStream| Err(io::ErrorKind::WouldBlock.into());
    for (side, waker) in [(Side::Read, reader), (Side::Write, writer.clone().into())] {
        assert!(socket
            .poll_io(&mut Context::from_waker(&waker), side, None, blocked)
            .is_pending());
    }
    let (start, edge) = mpsc::channel();
    let (attempted, resume) = mpsc::channel();
    LOOKUP.set(Some(Box::new(move |source| {
        // Control: let a reference escape the source lock as in the old fetch.
        if clone_source {
            *writer.retained.lock().unwrap() = Some(source.clone());
        }
        start
            .send((thread::current().id(), runtime::queued_on_caller()))
            .unwrap();
        resume.recv().unwrap();
    })));
    let remover = thread::spawn(move || {
        let (delivering, queued) = edge.recv().unwrap();
        let driver = local.as_deref().unwrap_or_else(|| home.as_ref().unwrap());
        let excluded = driver.sources.try_lock().is_err();
        attempted.send(()).unwrap();
        match removal {
            Removal::Drop => drop(socket),
            Removal::Extract => drop(socket.into_inner().unwrap()),
            Removal::Promote => {
                let mut read = socket.read_with(blocked);
                assert!(Pin::new(&mut read)
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
                assert_eq!(driver.count_sources(), 0);
                drop(read);
                drop(socket);
            }
            Removal::Close => {
                driver.close().run();
                drop(socket);
            }
        }
        assert_eq!(driver.count_sources(), 0);
        let _ = finish.send(());
        assert!(excluded, "removal could pass lookup before set");
        assert_eq!(delivering, caller);
        assert_eq!(queued, home.map(|_| 1), "self-wake hidden at lookup");
        thread::current().id()
    });
    let dropped = repoll.await;
    (dropped, remover.join().unwrap())
}

fn worker(removal: Removal, clone_source: bool) {
    let rt = runtime::Builder::new(1).build().unwrap();
    let (dropped, removing) = rt
        .block_on(rt.spawn(replay(removal, clone_source)))
        .unwrap();
    assert_eq!(dropped, removing, "reader dropped on dispatcher");
}

#[test]
fn removal_during_delivery() {
    for removal in [Removal::Drop, Removal::Extract, Removal::Close] {
        worker(removal, false);
    }
    // Only private local watches promote to the process queue.
    for removal in [
        Removal::Drop,
        Removal::Extract,
        Removal::Promote,
        Removal::Close,
    ] {
        let owner = LocalExecutor::new();
        let (dropped, removing) = owner
            .run_until(owner.spawn_local(replay(removal, false)))
            .unwrap();
        assert_eq!(dropped, removing);
    }
}

#[test]
fn removal_during_delivery_with_an_escaped_clone() {
    // Final withdrawal now takes the reader even if the dispatcher pins the row.
    worker(Removal::Drop, true);
    worker(Removal::Extract, true);
}
