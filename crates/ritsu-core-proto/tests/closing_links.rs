//! Bounded checks of the production drain cursor and bell, not a replica of either.
use ritsu_core_proto::closing::{done, refuse, wait, Alone, Bell, Roll, Rolls};
use std::{
    cell::RefCell,
    future::Future,
    pin::pin,
    task::{Context, Waker},
    time::Instant,
};

#[test]
fn unwinding_a_nested_destructor_restores_the_outer_registration() {
    use ritsu_core_proto::closing::Exits;
    struct Panics;
    impl Drop for Panics {
        fn drop(&mut self) {
            panic!("destructor failed");
        }
    }
    struct Outer<'a>(&'a Exits);
    impl Drop for Outer<'_> {
        fn drop(&mut self) {
            assert!(self.0.destroys_here());
            assert!(std::panic::catch_unwind(|| self.0.destroy(Panics)).is_err());
            assert!(self.0.destroys_here());
        }
    }
    let exits = Exits::default();
    exits.destroy(Outer(&exits));
    assert!(!exits.destroys_here());
}

struct Trace(Alone<()>, RefCell<Vec<usize>>);

impl Rolls for Trace {
    type Member = ();
    fn count(&self) -> usize {
        self.0.count()
    }
    fn with<R>(&self, at: usize, use_it: impl FnOnce(&mut Roll<()>) -> R) -> R {
        self.1.borrow_mut().push(at);
        self.0.with(at, use_it)
    }
}

#[test]
fn every_prefix_and_resume() {
    for n in 0..=4 {
        for mask in 0..1 << n {
            let rolls = Trace(Alone::new(n), RefCell::default());
            let bell = Bell::default();
            refuse(&rolls.0, &bell);
            let finish = |i| bell.ring(rolls.0.with(i, Roll::tell_pinned_gone));
            for i in 0..n {
                if mask & (1 << i) != 0 {
                    finish(i);
                }
            }
            let pending = (0..n).filter(|i| mask & (1 << i) == 0);
            if let Some(i) = pending.clone().next() {
                wait(&rolls, &bell, Some(Instant::now()));
                assert_eq!(rolls.1.take(), (0..=i).collect::<Vec<_>>());
                // An empty movable list alone says nothing about pinned retirement.
                assert_eq!(rolls.0.with(i, |roll| roll.left()), 0);
                assert!(!rolls.0.with(i, |roll| roll.is_done()));
            }
            let mut scan = pin!(done(&rolls, &bell));
            let mut cx = Context::from_waker(Waker::noop());
            let mut start = 0;
            for i in pending {
                assert!(scan.as_mut().poll(&mut cx).is_pending());
                assert_eq!(rolls.1.take(), (start..=i).collect::<Vec<_>>());
                finish(i);
                start = i;
            }
            assert!(scan.as_mut().poll(&mut cx).is_ready());
            assert_eq!(rolls.1.take(), (start..n).collect::<Vec<_>>());
        }
    }
}

#[cfg(not(miri))]
#[test]
fn final_ring_races_replacement_with_another_closer() {
    use ritsu_core_loom::closing::{done, refuse, Alone, Bell, Roll, Rolls};
    use std::{sync::Arc, task::Wake};

    #[derive(Default)]
    struct Calls(std::sync::atomic::AtomicUsize);
    impl Wake for Calls {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    loom::model(|| {
        let rolls = Arc::new(Alone::<()>::new(1));
        let bell = Arc::new(Bell::default());
        refuse(&*rolls, &bell);
        let mut a = pin!(done(&*rolls, &bell));
        let mut b = pin!(done(&*rolls, &bell));
        let [old, new, other] = std::array::from_fn(|_| Arc::new(Calls::default()));
        fn poll(
            future: std::pin::Pin<&mut impl Future<Output = ()>>,
            calls: &Arc<Calls>,
        ) -> std::task::Poll<()> {
            future.poll(&mut Context::from_waker(&Waker::from(calls.clone())))
        }
        assert!(poll(a.as_mut(), &old).is_pending());
        assert!(poll(b.as_mut(), &other).is_pending());
        let ring = {
            let (rolls, bell) = (rolls.clone(), bell.clone());
            loom::thread::spawn(move || bell.ring(rolls.with(0, Roll::tell_pinned_gone)))
        };
        let replaced = poll(a.as_mut(), &new).is_pending();
        ring.join().unwrap();
        let count = |calls: &Calls| calls.0.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(count(&other), 1);
        assert_eq!(count(&old), usize::from(!replaced));
        assert_eq!(count(&new), usize::from(replaced));
        assert!(poll(b.as_mut(), &other).is_ready());
        if replaced {
            assert!(poll(a.as_mut(), &new).is_ready());
        }
    });
}
