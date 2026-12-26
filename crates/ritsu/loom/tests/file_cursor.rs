//! One admitted operation, independent observer withdrawal and a later
//! cursor user. The permit is modeled as one atomic publication. The lease
//! and release order execute the same code as the filesystem worker.
#![forbid(unsafe_code)]
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};
include!("../../src/fs_steps.rs");
cursor_lease!();
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
cursor_steps!(rust_items);

struct File(Arc<AtomicBool>);
impl Drop for File {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}
struct Permit(Arc<AtomicBool>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn check(broken: bool) {
    loom::model(move || {
        let active = Arc::new(AtomicBool::new(true));
        let free = Arc::new(AtomicBool::new(false));
        let lease = CursorLease {
            file: File(active.clone()),
            permit: Permit(free.clone()),
        };
        let returning = thread::spawn(move || {
            lease.execute(|f| {
                assert!(f.0.load(Ordering::Relaxed));
                check_count(limit(100000), 65536)
            })
        });
        // Dropping the result observer cannot release the worker permit.
        if broken {
            free.store(true, Ordering::Release);
        }
        let overlap = free.load(Ordering::Acquire) && active.load(Ordering::Relaxed);
        assert_eq!(returning.join().unwrap(), Some(65536));
        assert!(!overlap, "early cursor reuse");
        assert!(free.load(Ordering::Acquire));
    });
}
#[test]
fn cancellation_cannot_publish_a_live_cursor() {
    check(false)
}
#[test]
#[should_panic(expected = "early cursor reuse")]
fn early_publication_permits_overlap() {
    check(true)
}

cursor_result!(rust_items);
#[test]
fn completed_cursor_owner_is_reclaimed_once() {
    loom::model(|| {
        let active = Arc::new(AtomicBool::new(true));
        let free = Arc::new(AtomicBool::new(false));
        let lease = CursorLease {
            file: File(active.clone()),
            permit: Permit(free.clone()),
        };
        let (tx, rx) = loom::sync::mpsc::channel();
        let bytes = Arc::new([42u8; 4]);
        let work = bytes.clone();
        let worker = thread::spawn(move || {
            let output = lease.execute(|_| finish_cursor(work, 4, Ok::<_, ()>(3)));
            tx.send(output).unwrap();
        });
        let (loan, count) = rx.recv().unwrap();
        assert_eq!(count, Ok(Some(3)));
        assert!(free.load(Ordering::Acquire));
        assert!(!active.load(Ordering::Acquire));
        drop(loan);
        worker.join().unwrap();
        assert_eq!(Arc::strong_count(&bytes), 1);
    });
}
