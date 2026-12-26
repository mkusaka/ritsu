//! Project the directory onto two eligible workers and one publishing shard.
//! Model only the sequentially consistent bitmap operations. A successful
//! idle claim represents an obligation to wake the registered root.
use loom::{
    sync::{
        atomic::{fence, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    thread,
};

#[derive(Default)]
struct Directory {
    work: AtomicUsize,
    idle: AtomicUsize,
}

impl Directory {
    fn scan(&self, bit: usize) -> bool {
        self.idle.fetch_or(bit, SeqCst);
        fence(SeqCst);
        self.work.load(SeqCst) != 0
    }

    fn signal(&self) -> usize {
        self.work.fetch_or(1, SeqCst);
        fence(SeqCst);
        let mut bits = self.idle.load(SeqCst);
        while bits != 0 {
            let bit = 1 << bits.trailing_zeros();
            if self.idle.fetch_and(!bit, SeqCst) & bit != 0 {
                return bit;
            }
            bits &= !bit;
        }
        0
    }
}

#[test]
fn publication_races_eligibility() {
    loom::model(|| {
        let dir = Arc::new(Directory::default());
        let other = dir.clone();
        let worker = thread::spawn(move || other.scan(2));
        let wake = dir.signal();
        assert!(worker.join().unwrap() || wake == 2);
    });
}

#[test]
fn two_publishers_claim_distinct_eligible_peers() {
    loom::model(|| {
        let dir = Arc::new(Directory::default());
        assert!(!dir.scan(2));
        assert!(!dir.scan(4));
        let other = dir.clone();
        let first = thread::spawn(move || other.signal());
        let second = dir.signal();
        assert_eq!(first.join().unwrap() | second, 6);
        assert_eq!(dir.idle.load(SeqCst), 0);
    });
}
