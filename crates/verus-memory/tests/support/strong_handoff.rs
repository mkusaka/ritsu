use sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

struct Record {
    initialized: AtomicUsize,
    creator: AtomicUsize,
    worker: AtomicUsize,
    drops: Arc<AtomicUsize>,
}

impl Drop for Record {
    fn drop(&mut self) {
        // Concurrent writers rely on the final debit to acquire the
        // earlier owner's publication before running the destructor.
        assert_eq!(self.creator.load(Ordering::Relaxed), 5);
        assert_eq!(self.worker.load(Ordering::Relaxed), 7);
        assert_eq!(self.drops.fetch_add(1, Ordering::Relaxed), 0);
    }
}

fn transfer() {
    let mailbox = Arc::new(Mutex::new(None::<Strong<Record>>));
    let mut slot = mailbox.lock().unwrap();
    let inbox = mailbox.clone();
    let receiver = thread::spawn(move || {
        let peer = inbox.lock().unwrap().take().unwrap();
        let loan = &*peer;
        assert_eq!(loan.initialized.load(Ordering::Relaxed), 3);
        loan.worker.store(7, Ordering::Relaxed);
        drop(peer);
    });

    // Create after spawn so only the mailbox publishes this allocation.
    let drops = Arc::new(AtomicUsize::new(0));
    let owner = Strong::new(Record {
        initialized: AtomicUsize::new(0),
        creator: AtomicUsize::new(0),
        worker: AtomicUsize::new(0),
        drops: drops.clone(),
    });
    owner.initialized.store(3, Ordering::Relaxed);
    *slot = Some(owner.clone());
    drop(slot);
    owner.creator.store(5, Ordering::Relaxed);
    drop(owner);
    receiver.join().unwrap();
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

fn drain_last_group(retire: bool) {
    use super::ConcurrentSlab;

    struct Item {
        id: usize,
        order: Arc<[AtomicUsize; 3]>,
    }

    impl Drop for Item {
        fn drop(&mut self) {
            let rank = self.order[0].fetch_add(1, Ordering::Relaxed) + 1;
            self.order[self.id].store(rank, Ordering::Relaxed);
        }
    }

    let order = Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));
    let table = ConcurrentSlab::new();
    let key = table.insert(Item {
        id: 1,
        order: order.clone(),
    });
    let _other = table.insert(Item {
        id: 2,
        order: order.clone(),
    });
    let lease = table.acquire(key).unwrap();
    let peer = lease.clone();
    let observed = table.with(key, |item| {
        if retire {
            assert!(table.retire(key));
            assert!(table.acquire(key).is_none());
        } else {
            assert_eq!(table.acquire(key).unwrap().id, 1);
        }
        assert_eq!(table.occupied(), 2);
        item.id
    });
    assert_eq!(observed, Some(1));
    assert_eq!(table.occupied(), 2);
    drop(table);
    let worker = thread::spawn(move || drop(peer));
    assert_eq!(lease.id, 1);
    assert_eq!(order[0].load(Ordering::Relaxed), 0);
    drop(lease);
    worker.join().unwrap();

    // The last claim releases the arena (including unrelated entries)
    // before it releases its own remaining physical node credit.
    assert_eq!(order[0].load(Ordering::Relaxed), 2);
    assert_eq!(order[2].load(Ordering::Relaxed), 1);
    assert_eq!(order[1].load(Ordering::Relaxed), 2);
}

fn live_successors() {
    let drops = Arc::new(AtomicUsize::new(0));
    let initial = StrongWithWeak::new(Record {
        initialized: AtomicUsize::new(3),
        creator: AtomicUsize::new(0),
        worker: AtomicUsize::new(0),
        drops: drops.clone(),
    });
    let observer = initial.downgrade();
    let next = observer.upgrade().unwrap();
    let loan = &*next;
    assert!(std::ptr::eq(loan, &*initial));
    thread::spawn(move || {
        initial.creator.store(5, Ordering::Relaxed);
        drop(initial);
    })
    .join()
    .unwrap();
    assert_eq!(loan.initialized.load(Ordering::Relaxed), 3);
    assert_eq!(drops.load(Ordering::Relaxed), 0);

    let last = observer.upgrade().unwrap();
    assert!(std::ptr::eq(loan, &*last));
    let other = thread::spawn(move || {
        next.worker.store(7, Ordering::Relaxed);
        drop(next);
    });
    drop(last);
    other.join().unwrap();
    assert!(observer.upgrade().is_none());
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

fn independent_claim_handoff() {
    use super::ConcurrentSlab;

    let slab = ConcurrentSlab::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let key = slab.insert(Record {
        initialized: AtomicUsize::new(3),
        creator: AtomicUsize::new(0),
        worker: AtomicUsize::new(0),
        drops: drops.clone(),
    });
    let first = slab.acquire(key).unwrap();
    let remote = thread::spawn(move || {
        first.worker.store(7, Ordering::Relaxed);
        drop(first);
    });

    // The previous claim can depart during either count update.
    let second = slab.acquire(key).unwrap();
    assert_eq!(second.initialized.load(Ordering::Relaxed), 3);
    assert!(slab.retire(key));
    assert!(slab.acquire(key).is_none());
    assert_eq!(slab.occupied(), 1);
    assert_eq!(drops.load(Ordering::Relaxed), 0);
    second.creator.store(5, Ordering::Relaxed);
    drop(second);
    remote.join().unwrap();
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(slab.occupied(), 0);
}
