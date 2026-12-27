#[path = "support/backends.rs"]
mod backends;
use ritsu::{coop::yield_now, task_local::AccessError, LocalExecutor};
use std::{
    cell::RefCell,
    future::{pending, Future},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

ritsu::task_local! {
    static ID: u32;
    /// Attributes and visibility are accepted.
    pub static NAME: String
}

fn poll<F: Future>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

/// Records the value visible to a destructor.
struct Probe(Rc<RefCell<Vec<Option<u32>>>>);
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.borrow_mut().push(ID.try_with(|id| *id).ok());
    }
}

#[test]
fn nested_and_interleaved_scopes() {
    assert_eq!(ID.try_with(|_| ()), Err(AccessError));
    LocalExecutor::new().run_until(async {
        let task = |id| {
            ID.scope(id, async move {
                yield_now().await;
                assert_eq!(ID.get(), id);
                let inner = ID.scope(id + 1, async {
                    yield_now().await;
                    NAME.scope("n".into(), async { (ID.get(), NAME.get()) })
                        .await
                });
                // The outer value is visible while the inner scope waits.
                let (inner, outer) = ritsu::join!(inner, async {
                    let first = ID.get();
                    yield_now().await;
                    (first, ID.get())
                });
                assert_eq!(inner, (id + 1, "n".to_string()));
                assert_eq!(outer, (id, id));
                assert_eq!(ID.get(), id);
            })
        };
        ritsu::join!(task(10), task(20));
        assert!(ID.try_with(|_| ()).is_err());
    });
    assert_eq!(
        ID.sync_scope(1, || ID.sync_scope(2, || ID.get()) + ID.get()),
        3
    );
}

#[test]
fn values_move_with_the_future() {
    let mut scope = Box::pin(NAME.scope("moved".into(), async {
        let first = NAME.with(|name| (name.clone(), std::thread::current().id()));
        yield_now().await;
        let second = NAME.with(|name| (name.clone(), std::thread::current().id()));
        (first, second)
    }));
    assert!(poll(&mut scope).is_pending());
    assert!(NAME.try_with(|_| ()).is_err());
    let result = std::thread::spawn(move || {
        let result = poll(&mut scope);
        assert!(NAME.try_with(|_| ()).is_err());
        result
    });
    let Poll::Ready((first, second)) = result.join().unwrap() else {
        panic!("still pending");
    };
    assert_eq!(first.0, "moved");
    assert_eq!(second.0, "moved");
    assert_ne!(first.1, second.1);
}

#[test]
fn stealing_runtime_keeps_values_apart() {
    let rt = backends::with_work_stealing(4, 64).unwrap();
    let (tasks, yields) = if cfg!(miri) { (8, 5) } else { (64, 50) };
    let tasks: Vec<_> = (0..tasks)
        .map(|id| {
            let body = async move {
                for _ in 0..yields {
                    assert_eq!(ID.get(), id);
                    yield_now().await;
                }
                ID.get()
            };
            rt.spawn(ID.scope(id, body)).unwrap()
        })
        .collect();
    let bare = rt.spawn(async { ID.try_with(|_| ()).is_err() }).unwrap();
    LocalExecutor::new().run_until(async {
        for (id, task) in tasks.into_iter().enumerate() {
            assert_eq!(task.await.ok(), Some(id as u32));
        }
        assert_eq!(bare.await.ok(), Some(true));
    });
    rt.shutdown();
}

#[test]
fn a_panic_restores_the_outer_value() {
    let log = Rc::default();
    let probe = Probe(Rc::clone(&log));
    let mut scope = Box::pin(ID.scope(2, async move {
        let _probe = probe;
        panic!("inside {}", ID.get());
    }));
    ID.sync_scope(1, || {
        assert!(catch_unwind(AssertUnwindSafe(|| poll(&mut scope))).is_err());
        assert_eq!(ID.get(), 1);
        drop(scope);
        assert_eq!(ID.get(), 1);
        assert!(catch_unwind(|| ID.with(|_| panic!("reader"))).is_err());
        assert_eq!(ID.get(), 1);
    });
    assert!(ID.try_with(|_| ()).is_err());
    // Locals of the panicking future saw the inner value.
    assert_eq!(*log.borrow(), [Some(2)]);
}

#[test]
fn destructors_run_inside_the_scope() {
    let log = Rc::default();
    let probe = Probe(Rc::clone(&log));
    let mut done = Box::pin(ID.scope(1, async move { drop(probe) }));
    assert!(poll(&mut done).is_ready());
    let probe = Probe(Rc::clone(&log));
    let mut cancelled = Box::pin(ID.scope(2, async move {
        let _probe = probe;
        pending::<()>().await
    }));
    assert!(poll(&mut cancelled).is_pending());
    drop(cancelled);
    let probe = Probe(Rc::clone(&log));
    let unpolled = ID.scope(3, async move {
        let _probe = probe;
    });
    drop(unpolled);
    assert_eq!(*log.borrow(), [Some(1), Some(2), Some(3)]);
    assert!(ID.try_with(|_| ()).is_err());
}

#[test]
fn a_value_is_dropped_after_the_future_outside_its_scope() {
    struct Loud(Rc<RefCell<Vec<&'static str>>>, &'static str);
    impl Drop for Loud {
        fn drop(&mut self) {
            assert!(LOUD.try_with(|_| ()).is_err() || self.1 == "future");
            self.0.borrow_mut().push(self.1);
        }
    }
    ritsu::task_local!(static LOUD: Loud);
    let log = Rc::default();
    let local = Loud(Rc::clone(&log), "future");
    let mut scope = Box::pin(LOUD.scope(Loud(Rc::clone(&log), "value"), async move {
        let _local = local;
        pending::<()>().await
    }));
    assert!(poll(&mut scope).is_pending());
    drop(scope);
    assert_eq!(*log.borrow(), ["future", "value"]);
}

#[test]
fn entering_while_borrowed_fails_cleanly() {
    ID.sync_scope(1, || {
        let mut inner = Box::pin(ID.scope(2, async { ID.get() }));
        let entered = ID.with(|_| catch_unwind(AssertUnwindSafe(|| poll(&mut inner))));
        assert!(entered.is_err());
        // The failed attempt changed nothing.
        assert_eq!(ID.get(), 1);
        assert_eq!(poll(&mut inner), Poll::Ready(2));
        assert_eq!(ID.with(|a| ID.with(|b| a + b)), 2, "reads can nest");
    });
}
