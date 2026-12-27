//! What callers may rely on in race, either, join, try_join and select!. These
//! hold for every version, however it stores the futures.
use ritsu::{
    coop::yield_now,
    future::{either, join, race, try_join, Either},
};
use std::{
    cell::RefCell,
    future::{Future, IntoFuture},
    pin::{pin, Pin},
    rc::Rc,
    task::{Context, Poll, Waker},
};

type Log = Rc<RefCell<Vec<String>>>;

/// Pending for some polls, then ready. Logs polls and its own destruction.
struct Child<T> {
    name: &'static str,
    polls: usize,
    output: Option<T>,
    log: Log,
}
impl<T: Unpin> Future for Child<T> {
    type Output = T;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<T> {
        self.log.borrow_mut().push(format!("poll {}", self.name));
        if self.polls == 0 {
            return Poll::Ready(self.output.take().expect("polled after completion"));
        }
        self.polls -= 1;
        Poll::Pending
    }
}
impl<T> Drop for Child<T> {
    fn drop(&mut self) {
        self.log.borrow_mut().push(format!("drop {}", self.name));
    }
}

/// An output that logs its destruction.
struct Output(&'static str, Log);
impl Drop for Output {
    fn drop(&mut self) {
        self.1.borrow_mut().push(format!("drop output {}", self.0));
    }
}

#[derive(Default)]
struct Scene(Log);
impl Scene {
    fn child<T>(&self, name: &'static str, polls: usize, output: T) -> Child<T> {
        Child {
            name,
            polls,
            output: Some(output),
            log: self.0.clone(),
        }
    }
    fn output(&self, name: &'static str) -> Output {
        Output(name, self.0.clone())
    }
    #[track_caller]
    fn expect(&self, events: &str) {
        let log = std::mem::take(&mut *self.0.borrow_mut());
        assert_eq!(log.join(", "), events);
    }
}

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn a_race_polls_left_first_and_drops_the_loser_before_it_returns() {
    let s = Scene::default();
    let mut both = pin!(race(s.child("l", 0, 1), s.child("r", 0, 2)));
    s.expect("");
    assert_eq!(poll(both.as_mut()), Poll::Ready(1));
    // The wrapper still exists.
    s.expect("poll l, drop r, drop l");

    let mut both = pin!(race(s.child("l", 2, 1), s.child("r", 1, 2)));
    assert!(poll(both.as_mut()).is_pending());
    s.expect("poll l, poll r");
    assert_eq!(poll(both.as_mut()), Poll::Ready(2));
    s.expect("poll l, poll r, drop r, drop l");

    let mut both = Box::pin(race(s.child("l", 2, 1), s.child("r", 1, 2)));
    assert!(poll(both.as_mut()).is_pending());
    drop(both);
    s.expect("poll l, poll r, drop r, drop l");

    let mut both = pin!(either(s.child("l", 1, 1), s.child("r", 0, "x")));
    assert_eq!(poll(both.as_mut()), Poll::Ready(Either::Right("x")));
    s.expect("poll l, poll r, drop r, drop l");
    let mut both = pin!(either(s.child("l", 0, 1), s.child("r", 0, "x")));
    assert_eq!(poll(both.as_mut()), Poll::Ready(Either::Left(1)));
    s.expect("poll l, drop r, drop l");
}

#[test]
fn joins_alternate_and_drop_each_future_when_it_is_done() {
    let s = Scene::default();
    let mut both = pin!(join(s.child("l", 2, 1), s.child("r", 1, "x")));
    assert!(poll(both.as_mut()).is_pending());
    s.expect("poll l, poll r");
    assert!(poll(both.as_mut()).is_pending());
    s.expect("poll r, drop r, poll l");
    assert_eq!(poll(both.as_mut()), Poll::Ready((1, "x")));
    s.expect("poll l, drop l");

    // Cancelled with one output.
    let mut both = Box::pin(join(
        s.child("l", 0, s.output("l")),
        s.child("r", 1, s.output("r")),
    ));
    assert!(poll(both.as_mut()).is_pending());
    s.expect("poll l, drop l, poll r");
    drop(both);
    s.expect("drop output l, drop r, drop output r");
}

#[test]
fn an_error_ends_a_join_with_everything_dropped() {
    let s = Scene::default();
    type Out = Result<Output, u8>;
    let ok = |name, polls| s.child::<Out>(name, polls, Ok(s.output(name)));
    let mut both = pin!(try_join(ok("l", 0), s.child::<Out>("r", 0, Err(7))));
    let Poll::Ready(Err(7)) = poll(both.as_mut()) else {
        panic!("the error is reported");
    };
    s.expect("poll l, drop l, poll r, drop r, drop output l");

    // The left error comes first, so the right one is never polled.
    let mut both = pin!(try_join(s.child::<Out>("l", 0, Err(7)), ok("r", 0)));
    assert!(matches!(poll(both.as_mut()), Poll::Ready(Err(7))));
    s.expect("poll l, drop l, drop r, drop output r");
}

/// Converts when it is awaited.
struct Lazy(Child<u8>, Log);
impl IntoFuture for Lazy {
    type Output = u8;
    type IntoFuture = Child<u8>;
    fn into_future(self) -> Child<u8> {
        self.1.borrow_mut().push("convert".to_owned());
        self.0
    }
}

#[test]
fn a_selection_disables_branches_and_drops_all_before_the_handler() {
    let s = Scene::default();
    let mut chosen = pin!(async {
        ritsu::select! {
            9 = s.child("a", 0, 1) => unreachable!(),
            x = Lazy(s.child("off", 0, 2), s.0.clone()), if false => x,
            x = Lazy(s.child("b", 1, 3), s.0.clone()) => {
                s.0.borrow_mut().push("handler".to_owned());
                x
            },
            x = s.child("c", 5, 4) => x,
        }
    });
    assert!(poll(chosen.as_mut()).is_pending());
    s.expect("poll a, drop a, drop off, convert, poll b, poll c");
    assert_eq!(poll(chosen.as_mut()), Poll::Ready(3));
    s.expect("poll b, drop b, drop c, handler");

    let mut none = pin!(async {
        ritsu::select! {
            9 = s.child("a", 0, 1) => 0,
            8 = s.child("b", 1, 1) => 0,
            else => 5,
        }
    });
    assert!(poll(none.as_mut()).is_pending());
    s.expect("poll a, drop a, poll b");
    assert_eq!(poll(none.as_mut()), Poll::Ready(5));
    s.expect("poll b, drop b");
}

/// Compiles only for Send.
fn send<T: Send>(value: T) -> T {
    value
}

#[test]
fn combinations_of_send_futures_are_send() {
    drop(send(race(yield_now(), yield_now())));
    drop(send(either(yield_now(), yield_now())));
    drop(send(join(yield_now(), yield_now())));
    let ok = || async {
        yield_now().await;
        Ok::<_, ()>(())
    };
    drop(send(try_join(ok(), ok())));
}

#[test]
fn wrappers_store_their_futures_once() {
    use ritsu::{coop::unconstrained, time::timeout};
    use std::{future::pending, time::Duration};
    const EACH: usize = 1024;
    fn large() -> impl Future<Output = u8> + Send + 'static {
        let held = [0; EACH];
        async move {
            pending::<()>().await;
            held[1]
        }
    }
    let large_result = || async { Ok::<u8, ()>(large().await) };
    #[track_caller]
    fn check<T>(wrapper: T, futures: usize) {
        let size = size_of_val(&wrapper);
        assert!(size <= futures * EACH + 160, "{size} for {futures}");
    }
    check(large(), 1);
    check(timeout(Duration::ZERO, large()), 1);
    check(unconstrained(large()), 1);
    check(race(large(), large()), 2);
    check(either(large(), large()), 2);
    check(join(large(), large()), 2);
    check(try_join(large_result(), large_result()), 2);
    check(async { ritsu::join!(large(), large(), large()) }, 3);
    let selection = async {
        ritsu::select! {
            a = large() => a,
            b = large(), if true => b,
            c = large() => c,
        }
    };
    check(selection, 3);
    let runtime = ritsu::Runtime::new(1, 1).unwrap();
    let spawner = runtime.spawner();
    check(spawner.spawn_wait(large()), 1);
    check(spawner.spawn_on_wait(0, large()), 1);
    check(spawner.spawn_preferred_wait(0, large()), 1);
    check(spawner.shield(large()), 1);
    check(runtime.group().spawn_wait(large()), 1);
    check(runtime.join_set().spawn_wait(large()), 1);
}
