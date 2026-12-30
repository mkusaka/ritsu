//! Run the production open path and both destructors with Loom counters.
//! A single queue stands for the only origin with idle streams.
use loom::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    thread,
};
use std::{collections::VecDeque, sync::Arc};
#[path = "../../ritsu-http/src/pool_open.rs"]
mod pool_open;
use pool_open::{Opened, OriginSlots};

trait AsyncRead {}
trait AsyncWrite {}
struct Stream;
impl AsyncRead for Stream {}
impl AsyncWrite for Stream {}
struct Semaphore;
type Origin = bool;
struct Pool<S> {
    idle: Mutex<Map<S>>,
    open: Arc<AtomicUsize>,
    max_open: usize,
    max_per_origin: usize,
}
struct Map<S>(VecDeque<Idle<S>>);
impl<S> Map<S> {
    fn get_mut(&mut self, origin: &Origin) -> Option<&mut VecDeque<Idle<S>>> {
        origin.then_some(&mut self.0)
    }
}
struct Idle<S> {
    pooled: Pooled<S>,
}
struct Pooled<S> {
    connection: S,
    opened: Opened,
}
fn pop_oldest<S>(idle: &mut Map<S>) -> Option<Idle<S>> {
    pool_open::evict(&mut idle.0)
}
impl<S> Pool<S> {
    fn update<T>(&self, change: impl FnOnce(&mut Map<S>, &mut ()) -> T) -> T {
        change(&mut self.idle.lock().unwrap(), &mut ())
    }
    fn slots(&self) -> Arc<OriginSlots> {
        Arc::new(OriginSlots {
            permits: Semaphore,
            open: AtomicUsize::new(0),
            total: self.open.clone(),
        })
    }
}
fn seeded(limit: usize) -> (Arc<Pool<Stream>>, Arc<OriginSlots>) {
    let pool = Arc::new(Pool {
        idle: Mutex::new(Map(VecDeque::new())),
        open: Arc::new(AtomicUsize::new(0)),
        max_open: limit,
        max_per_origin: 1,
    });
    let slots = pool.slots();
    let _ = &slots.permits;
    let pooled = Pooled {
        opened: pool.open(&true, &slots).unwrap(),
        connection: Stream,
    };
    pool.update(|idle, _| idle.0.push_back(Idle { pooled }));
    (pool, slots)
}
#[test]
fn two_openers_share_the_last_free_place() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(|| {
        let (pool, old) = seeded(2);
        let peer = pool.clone();
        let worker = thread::spawn(move || peer.open(&false, &peer.slots()).unwrap());
        let first = pool.open(&false, &pool.slots()).unwrap();
        let second = worker.join().unwrap();
        assert_eq!(pool.open.load(Ordering::Relaxed), 2);
        assert_eq!(old.open.load(Ordering::Relaxed), 0);
        assert!(pool.idle.lock().unwrap().0.is_empty());
        drop((first, second));
        assert_eq!(pool.open.load(Ordering::Relaxed), 0);
    });
}
#[test]
fn returned_after_checkout_transfers_both_places() {
    loom::model(|| {
        let (pool, slots) = seeded(2);
        // A deferred origin release may leave the origin full even with total room.
        let held = pool.open(&true, &slots).unwrap();
        assert!(pool.idle.lock().unwrap().0.is_empty());
        assert_eq!(slots.open.load(Ordering::Relaxed), 1);
        assert_eq!(pool.open.load(Ordering::Relaxed), 1);
        drop(held);
        assert_eq!(slots.open.load(Ordering::Relaxed), 0);
    });
}

#[test]
fn global_transfer_keeps_only_the_replacement_account() {
    loom::model(|| {
        let (pool, old) = seeded(1);
        let new = pool.slots();
        let kept = |slots| pool_open::keep_account(Arc::strong_count(slots));
        assert!(kept(&old));
        let held = pool.open(&false, &new).unwrap();
        assert!(!kept(&old));
        assert_eq!(old.open.load(Ordering::Relaxed), 0);
        assert!(kept(&new));
        assert_eq!(new.open.load(Ordering::Relaxed), 1);
        assert_eq!(pool.open.load(Ordering::Relaxed), 1);
        drop(held);
        assert!(!kept(&new));
        assert_eq!(new.open.load(Ordering::Relaxed), 0);
        assert_eq!(pool.open.load(Ordering::Relaxed), 0);
    });
}

#[test]
fn detached_streams_still_occupy_both_places() {
    loom::model(|| {
        for limit in [1, 2] {
            let (pool, slots) = seeded(limit);
            let closing = pool.update(|idle, _| pop_oldest(idle).unwrap());
            assert!(pool.open(&true, &slots).is_none());
            if limit == 1 {
                let other = pool.slots();
                assert!(pool.open(&false, &other).is_none());
                assert_eq!(other.open.load(Ordering::Relaxed), 0);
            }
            drop(closing);
            let held = pool.open(&true, &slots).unwrap();
            assert_eq!(pool.open.load(Ordering::Relaxed), 1);
            drop(held);
            assert_eq!(pool.open.load(Ordering::Relaxed), 0);
        }
    });
}
