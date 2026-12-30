//! Run the production open path and both destructors with Loom counters.
//! A single queue stands for the only origin with idle streams.
use loom::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    thread,
};
use ritsu_loom::sync::{OwnedPermit, Semaphore};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
#[allow(dead_code)]
#[path = "../../ritsu-http/src/idle_steps.rs"]
mod idle_steps;
#[path = "../../ritsu-http/src/pool_open.rs"]
mod pool_open;
use pool_open::{Opened, OriginSlots};

trait AsyncRead {}
trait AsyncWrite {}
struct Stream;
impl AsyncRead for Stream {}
impl AsyncWrite for Stream {}
#[derive(Clone, PartialEq, Eq, Hash)]
enum Origin {
    A,
    B,
    C,
}
use Origin::{A, B, C};
struct Pool<S> {
    idle: Mutex<Map<S>>,
    open: Arc<AtomicUsize>,
    max_open: usize,
    max_per_origin: usize,
    slots: Semaphore,
    origins: Mutex<HashMap<Origin, Arc<OriginSlots>>>,
}
type Map<S> = HashMap<Origin, VecDeque<Idle<S>>>;
struct Idle<S> {
    pooled: Pooled<S>,
}
struct Pooled<S> {
    connection: S,
    opened: Opened,
}
fn pop_oldest<S>(idle: &mut Map<S>) -> Option<Idle<S>> {
    pool_open::evict(idle.get_mut(&A)?)
}
impl<S> Pool<S> {
    fn update<T>(&self, change: impl FnOnce(&mut Map<S>, &mut ()) -> T) -> T {
        change(&mut self.idle.lock().unwrap(), &mut ())
    }
    fn slots(&self) -> Arc<OriginSlots> {
        Arc::new(OriginSlots {
            permits: Semaphore::new(self.max_per_origin),
            open: AtomicUsize::new(0),
            total: self.open.clone(),
        })
    }
}
fn empty(limit: usize, max_per_origin: usize) -> Arc<Pool<Stream>> {
    Arc::new(Pool {
        slots: Semaphore::new(limit),
        origins: Mutex::new(HashMap::new()),
        idle: Mutex::new(HashMap::new()),
        open: Arc::new(AtomicUsize::new(0)),
        max_open: limit,
        max_per_origin,
    })
}
fn seeded(limit: usize) -> (Arc<Pool<Stream>>, Arc<OriginSlots>) {
    let pool = empty(limit, 1);
    let slots = pool.slots();
    let pooled = Pooled {
        opened: pool.open(&A, &slots).unwrap(),
        connection: Stream,
    };
    pool.update(|idle, _| idle.entry(A).or_default().push_back(Idle { pooled }));
    (pool, slots)
}
struct Notice(AtomicUsize);
impl Wake for Notice {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn immediate(pool: &Pool<Stream>) -> pool_open::Lease {
    let mut future = std::pin::pin!(pool.acquire(&A));
    let Poll::Ready(lease) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("free permits were not usable");
    };
    lease
}

// At one per origin both successors wait on the origin; at three they
// already hold origin permits and wait on the global line instead.
fn cancel_during_release(local: usize, reusable: bool) {
    loom::model(move || {
        let pool = empty(1, local);
        let lease = immediate(&pool);
        let opened = pool.open(&A, &lease.slots).unwrap();
        let mut first = Box::pin(pool.acquire(&A));
        let mut second = std::pin::pin!(pool.acquire(&A));
        let notice = Arc::new(Notice(AtomicUsize::new(0)));
        let waker = Waker::from(notice.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(first
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        let peer = pool.clone();
        let worker = thread::spawn(move || {
            if reusable {
                let pooled = Pooled {
                    connection: Stream,
                    opened,
                };
                peer.update(|map, _| {
                    idle_steps::insert(map.entry(A).or_default(), &mut Vec::new(), 1, || Idle {
                        pooled,
                    })
                });
            } else {
                drop(opened);
            }
            drop(lease);
        });
        drop(first);
        worker.join().unwrap();
        assert_eq!(notice.0.load(Ordering::SeqCst), 1);
        // Only a total-line selection has already reserved the total permit.
        assert_eq!(pool.slots.available_permits(), usize::from(local == 1));
        assert_eq!(
            pool.origins.lock().unwrap()[&A].permits.available_permits(),
            local - 1
        );
        let Poll::Ready(next) = second.as_mut().poll(&mut cx) else {
            panic!("lost grant")
        };
        assert_eq!(pool.slots.available_permits(), 0);
        let returned = pool.update(|map, _| idle_steps::checkout(map.get_mut(&A)?));
        assert_eq!(returned.is_some(), reusable);
        let guard = match returned {
            Some(idle) => idle.pooled.opened,
            None => pool.open(&A, &next.slots).unwrap(),
        };
        assert_eq!(next.slots.open.load(Ordering::Relaxed), 1);
        drop(guard);
        drop(next);
        assert_eq!(pool.open.load(Ordering::Relaxed), 0);
        assert_eq!(pool.slots.available_permits(), 1);
        assert_eq!(
            pool.origins.lock().unwrap()[&A].permits.available_permits(),
            local
        );
    });
}

#[test]
fn idle_return_races_origin_cancellation() {
    cancel_during_release(1, true);
}

#[test]
fn failed_connect_races_total_cancellation() {
    cancel_during_release(3, false);
}

#[test]
fn cancelling_between_awaits_unblocks_both_lines() {
    loom::model(|| {
        let pool = empty(1, 1);
        let held = immediate(&pool);
        let mut partial = Box::pin(pool.acquire(&B));
        assert!(partial
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let mut local = std::pin::pin!(pool.acquire(&B));
        let mut global = std::pin::pin!(pool.acquire(&C));
        let [b, c] = std::array::from_fn(|_| Arc::new(Notice(AtomicUsize::new(0))));
        let [wb, wc] = [b.clone(), c.clone()].map(Waker::from);
        let mut bx = Context::from_waker(&wb);
        let mut cx = Context::from_waker(&wc);
        assert!(local.as_mut().poll(&mut bx).is_pending());
        assert!(global.as_mut().poll(&mut cx).is_pending());
        let worker = thread::spawn(move || drop(held));
        drop(partial);
        worker.join().unwrap();
        assert_eq!(b.0.load(Ordering::SeqCst), 1);
        assert_eq!(c.0.load(Ordering::SeqCst), 1);
        // B can consume its origin grant, but cannot steal C's total grant.
        assert!(local.as_mut().poll(&mut bx).is_pending());
        assert!(global.as_mut().poll(&mut cx).is_ready());
        assert_eq!(b.0.load(Ordering::SeqCst), 2);
        assert!(local.as_mut().poll(&mut bx).is_ready());
        drop(immediate(&pool));
    });
}

#[test]
fn registration_races_last_release() {
    loom::model(|| {
        let pool = empty(1, 1);
        let held = immediate(&pool);
        let worker = thread::spawn(move || drop(held));
        let mut arrival = std::pin::pin!(pool.acquire(&A));
        let notice = Arc::new(Notice(AtomicUsize::new(0)));
        let waker = Waker::from(notice.clone());
        let mut cx = Context::from_waker(&waker);
        let result = arrival.as_mut().poll(&mut cx);
        worker.join().unwrap();
        if result.is_pending() {
            assert_eq!(notice.0.load(Ordering::SeqCst), 1);
            assert!(arrival.as_mut().poll(&mut cx).is_ready());
        } else {
            drop(result);
        }
        drop(immediate(&pool));
    });
}

#[test]
fn two_openers_share_the_last_free_place() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(|| {
        let (pool, old) = seeded(2);
        let peer = pool.clone();
        let worker = thread::spawn(move || peer.open(&B, &peer.slots()).unwrap());
        let first = pool.open(&B, &pool.slots()).unwrap();
        let second = worker.join().unwrap();
        assert_eq!(pool.open.load(Ordering::Relaxed), 2);
        assert_eq!(old.open.load(Ordering::Relaxed), 0);
        assert!(pool.idle.lock().unwrap()[&A].is_empty());
        drop((first, second));
        assert_eq!(pool.open.load(Ordering::Relaxed), 0);
    });
}
#[test]
fn returned_after_checkout_transfers_both_places() {
    loom::model(|| {
        let (pool, slots) = seeded(2);
        // A deferred origin release may leave the origin full even with total room.
        let held = pool.open(&A, &slots).unwrap();
        assert!(pool.idle.lock().unwrap()[&A].is_empty());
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
        let held = pool.open(&B, &new).unwrap();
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
            assert!(pool.open(&A, &slots).is_none());
            if limit == 1 {
                let other = pool.slots();
                assert!(pool.open(&B, &other).is_none());
                assert_eq!(other.open.load(Ordering::Relaxed), 0);
            }
            drop(closing);
            let held = pool.open(&A, &slots).unwrap();
            assert_eq!(pool.open.load(Ordering::Relaxed), 1);
            drop(held);
            assert_eq!(pool.open.load(Ordering::Relaxed), 0);
        }
    });
}
