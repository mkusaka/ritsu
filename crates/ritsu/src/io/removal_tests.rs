use super::*;
use std::thread::ThreadId;

#[derive(Clone, Copy, Debug)]
enum Removal {
    Drop,
    Extract,
    Promote,
    Exit,
    Close,
}

#[path = "removal_probe.rs"]
mod probe;

// Dispatch holds the upgraded Interest until this write callback returns.
struct Writer {
    start: mpsc::Sender<ThreadId>,
    done: Mutex<mpsc::Receiver<()>>,
}
impl Wake for Writer {
    fn wake(self: Arc<Self>) {
        self.start.send(thread::current().id()).unwrap();
        self.done.lock().unwrap().recv().unwrap();
    }
}

fn replay(removal: Removal, abandoned: bool) {
    // Only the task's owner may take this batch, not the watchdog.
    let driver = Driver::new().unwrap();
    driver
        .shared
        .watch
        .owners
        .lock()
        .unwrap()
        .retain(|(p, _)| !Arc::ptr_eq(p, &driver.parker));
    let queue = driver.queue.clone();
    let owner = LocalExecutor::with_driver(Some(driver));
    let caller = thread::current().id();
    let task = owner.spawn_local(async move {
        let (socket, _peer) = pair();
        let (finish, done) = mpsc::channel();
        let (reader, repoll) = probe::reader(finish.clone());
        let mut state = PollState::new();
        let blocked = |_: &UnixStream| Err::<(), _>(io::ErrorKind::WouldBlock.into());
        let mut cx = Context::from_waker(&reader);
        if abandoned {
            socket.interest().readers.abandon(&mut cx);
        } else {
            assert!(socket
                .poll_read_with(&mut state, &mut cx, blocked)
                .is_pending());
        }
        drop(reader);
        let (start, edge) = mpsc::channel();
        let writer = Waker::from(Arc::new(Writer {
            start,
            done: Mutex::new(done),
        }));
        assert!(socket
            .poll_write_with(&mut state, &mut Context::from_waker(&writer), blocked)
            .is_pending());
        drop(writer);
        let remover = thread::spawn(move || {
            let delivering = edge.recv().unwrap();
            match removal {
                Removal::Drop => drop(socket),
                Removal::Extract => drop(socket.into_inner().unwrap()),
                Removal::Promote => {
                    assert!(socket
                        .poll_read_with(
                            &mut PollState::new(),
                            &mut Context::from_waker(Waker::noop()),
                            blocked
                        )
                        .is_pending());
                    assert_eq!(place(&socket), SETTLED);
                    drop(socket);
                }
                Removal::Exit => {
                    queue.evict();
                    drop(socket);
                }
                Removal::Close => {
                    queue.fail(rustix::io::Errno::IO);
                    drop(socket);
                }
            }
            assert!(queue.interests().is_empty());
            drop(state);
            let _ = finish.send(());
            (delivering, thread::current().id())
        });
        // Pending is committed after the look. A destructor on the owner here
        // could stop this very task before it returns to the local FIFO.
        let dropped = repoll.await;
        let (delivering, removing) = remover.join().unwrap();
        assert_eq!(delivering, caller);
        assert_eq!(
            dropped, removing,
            "{removal:?}, abandoned={abandoned}: reader dropped on dispatcher"
        );
    });
    owner.run_until(task).unwrap();
}

#[test]
fn final_removal_unlists_the_socket_before_retiring_abandoned_reads() {
    struct Observe(Arc<Reactor>, mpsc::Sender<bool>);
    impl Wake for Observe {
        fn wake(self: Arc<Self>) {
            self.1.send(false).unwrap();
        }
    }
    impl Drop for Observe {
        fn drop(&mut self) {
            self.1.send(self.0.interests().is_empty()).unwrap();
        }
    }
    let driver = Driver::new().unwrap();
    let queue = driver.queue.clone();
    let owner = LocalExecutor::with_driver(Some(driver));
    owner.run_until(async {
        let (socket, _peer) = pair();
        // Model a dispatch already holding an upgraded Interest.
        let _in_flight = queue.interests().pop().unwrap();
        let (send, seen) = mpsc::channel();
        let waker = Waker::from(Arc::new(Observe(queue.clone(), send)));
        socket
            .interest()
            .readers
            .abandon(&mut Context::from_waker(&waker));
        drop(waker);
        drop(socket);
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [true]);
    });
}

#[test]
fn removal_during_delivery() {
    for removal in [
        Removal::Drop,
        Removal::Extract,
        Removal::Promote,
        Removal::Exit,
        Removal::Close,
    ] {
        replay(removal, false);
        replay(removal, true);
    }
}
