//! The steps of the lock for readers and writers, with an Arc whose count Loom sees.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[path = "../../src/sync/share_steps.rs"]
mod share_steps;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use share_steps::{admit, cancel_share, poll_share, return_share, try_share};

struct Lock {
    value: Option<Arc<u8>>,
    readers: usize,
    writer: bool,
    queue: BTreeMap<u128, (bool, u8)>,
    next: u128,
}
impl Lock {
    fn new() -> Self {
        Self {
            value: Some(Arc::new(42)),
            readers: 0,
            writer: false,
            queue: BTreeMap::new(),
            next: 0,
        }
    }
    fn read(&mut self) -> Arc<u8> {
        assert!(try_share(
            &self.queue,
            &mut self.readers,
            &mut self.writer,
            false
        ));
        self.value.clone().unwrap()
    }
    fn poll(&mut self, ticket: &mut Option<u128>, write: bool, observer: u8) -> bool {
        poll_share(
            &mut self.queue,
            &mut self.next,
            ticket,
            &mut self.readers,
            &mut self.writer,
            write,
            observer,
        )
        .0
    }
    fn admit(&mut self) -> Vec<u8> {
        std::iter::from_fn(|| admit(&mut self.queue, &mut self.readers, &mut self.writer)).collect()
    }
    fn leave(&mut self, write: bool) -> Vec<u8> {
        return_share(write, &mut self.readers, &mut self.writer);
        self.admit()
    }
    fn cancel(&mut self, ticket: &mut Option<u128>, write: bool) -> (Option<u8>, Vec<u8>) {
        let own = cancel_share(
            &mut self.queue,
            ticket,
            &mut self.readers,
            &mut self.writer,
            write,
        );
        (own, self.admit())
    }
}

/// A reader drops its handle without the lock and returns its share after that. So whoever
/// has the only share finds the only handle.
#[test]
fn a_writer_with_a_share_has_the_only_handle() {
    loom::model(|| {
        let mut lock = Lock::new();
        let readers = [lock.read(), lock.read()];
        let lock = Arc::new(Mutex::new(lock));
        let workers = readers.map(|reader| {
            let lock = lock.clone();
            thread::spawn(move || {
                drop(reader);
                lock.lock().unwrap().leave(false)
            })
        });
        let mut ticket = None;
        let ready = {
            let mut lock = lock.lock().unwrap();
            let ready = lock.poll(&mut ticket, true, 7);
            if ready {
                assert_eq!(Arc::strong_count(lock.value.as_ref().unwrap()), 1);
            }
            ready
        };
        let mut woken = Vec::new();
        for worker in workers {
            woken.extend(worker.join().unwrap());
        }
        assert_eq!(woken, if ready { vec![] } else { vec![7] });
        let mut lock = lock.lock().unwrap();
        assert!(ready || lock.poll(&mut ticket, true, 8));
        assert_eq!(Arc::strong_count(lock.value.as_ref().unwrap()), 1);
        assert!(lock.leave(true).is_empty());
    });
}

/// The last writer leaves while one of two waiting readers gives up. The other one gets its
/// share, and no observer is called and dropped as well.
#[test]
fn readers_get_their_shares_while_one_of_them_gives_up() {
    loom::model(|| {
        let mut lock = Lock::new();
        assert!(lock.poll(&mut None, true, 0));
        let (mut first, mut second, mut writer) = (None, None, None);
        assert!(!lock.poll(&mut first, false, 1));
        assert!(!lock.poll(&mut second, false, 2));
        assert!(!lock.poll(&mut writer, true, 3));
        let lock = Arc::new(Mutex::new(lock));
        let other = lock.clone();
        let leaves = thread::spawn(move || other.lock().unwrap().leave(true));
        let (own, let_in) = lock.lock().unwrap().cancel(&mut first, false);
        let woken = leaves.join().unwrap();
        assert!(let_in.is_empty());
        assert_eq!(woken, if own.is_some() { vec![2] } else { vec![1, 2] });
        let mut lock = lock.lock().unwrap();
        assert!(lock.poll(&mut second, false, 4));
        assert_eq!(lock.leave(false), [3]);
        assert!(lock.poll(&mut writer, true, 5));
        assert!(lock.leave(true).is_empty());
        assert_eq!((lock.readers, lock.writer), (0, false));
    });
}

/// A writer that waits for a reader gives up while the reader leaves. The reader behind it is
/// let in once, by whoever comes first.
#[test]
fn a_writer_that_gives_up_lets_in_the_reader_behind_it() {
    loom::model(|| {
        let mut lock = Lock::new();
        assert!(lock.poll(&mut None, false, 0));
        let (mut writer, mut reader) = (None, None);
        assert!(!lock.poll(&mut writer, true, 1));
        assert!(!lock.poll(&mut reader, false, 2));
        let lock = Arc::new(Mutex::new(lock));
        let other = lock.clone();
        let leaves = thread::spawn(move || other.lock().unwrap().leave(false));
        let (own, let_in) = lock.lock().unwrap().cancel(&mut writer, true);
        let woken = leaves.join().unwrap();
        match own {
            // The writer still waited.
            Some(1) => assert_eq!((woken, let_in), (vec![], vec![2])),
            // It had its share and returned it.
            None => assert_eq!((woken, let_in), (vec![1], vec![2])),
            other => panic!("unexpected observer {other:?}"),
        }
        let mut lock = lock.lock().unwrap();
        assert!(lock.poll(&mut reader, false, 3));
        assert_eq!((lock.readers, lock.writer), (1, false));
    });
}
