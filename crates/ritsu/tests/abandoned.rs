//! Abandoned results must not displace a sibling error or interrupt cleanup.
use ritsu::{
    future::{buffered, try_join},
    sim::Clock,
    stream::{self, Stream},
    supervisor::{supervise, ChildSpec, Failure, Reason, Restart, Supervisor},
    sync::CancellationToken,
    time::Backoff,
    LocalExecutor,
};
use std::{
    future::{pending, ready, Future},
    num::NonZeroUsize,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
    time::Duration,
};

const N: usize = 3;
type Log = Arc<Mutex<Vec<usize>>>;
struct Hostile(Log, usize);
impl Drop for Hostile {
    fn drop(&mut self) {
        self.0.lock().unwrap().push(self.1);
        panic!("abandoned {}", self.1);
    }
}
fn abandon(future: impl Future, log: &Log, count: usize) {
    let mut future = Box::pin(future);
    assert!(future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    let result = catch_unwind(AssertUnwindSafe(|| drop(future)));
    assert_eq!(*log.lock().unwrap(), (0..count).collect::<Vec<_>>());
    assert!(result.is_ok());
}

#[test]
fn partial_join_does_not_mask_the_error() {
    let log = Log::default();
    let result = LocalExecutor::new().run_until(try_join(
        ready(Ok(Hostile(log.clone(), 0))),
        ready(Err::<(), _>(7)),
    ));
    assert!(matches!(result, Err(7)));
    assert_eq!(*log.lock().unwrap(), [0]);
}

#[test]
fn cancel_partial_join() {
    let log = Log::default();
    abandon(
        try_join(
            pending::<Result<(), ()>>(),
            ready(Ok(Hostile(log.clone(), 0))),
        ),
        &log,
        1,
    );
}

#[test]
fn cancel_partial_join_macro() {
    let log = Log::default();
    let value = |i| ready(Hostile(log.clone(), i));
    // Branches are dropped in reverse order.
    let join = async { ritsu::join!(value(1), value(0), pending::<()>()) };
    abandon(join, &log, 2);
}

#[test]
fn cancel_buffered() {
    let log = Log::default();
    let input = (0..=N).map(|i| {
        let log = log.clone();
        async move {
            if i == N {
                pending::<()>().await;
            }
            Hostile(log, i)
        }
    });
    abandon(buffered(input, NonZeroUsize::new(N + 1).unwrap()), &log, N);
}

fn items(log: &Log) -> impl Stream<Item = Hostile> + Unpin + '_ {
    let mut next = 0;
    stream::poll_fn(move |_| {
        if next == N {
            return Poll::Pending;
        }
        next += 1;
        Poll::Ready(Some(Hostile(log.clone(), next - 1)))
    })
}

#[test]
fn cancel_collect() {
    let log = Log::default();
    abandon(items(&log).collect(), &log, N);
}

#[test]
fn cancel_chunks() {
    let log = Log::default();
    abandon(
        async {
            items(&log)
                .chunks(NonZeroUsize::new(N + 1).unwrap())
                .next()
                .await
        },
        &log,
        N,
    );
}

fn policy() -> ChildSpec {
    let mut spec = ChildSpec::new(Restart::OnFailure);
    spec.limit = None;
    spec.backoff = Backoff::constant(Duration::ZERO);
    spec.healthy_after = Duration::ZERO;
    spec.grace = None;
    spec.cleanup = None;
    spec
}

#[test]
fn restart_retires_previous_payload() {
    let log = Log::default();
    let mut first = true;
    let report = LocalExecutor::new().run_until(supervise(
        policy(),
        Clock::default(),
        CancellationToken::new(),
        |_| {
            if std::mem::take(&mut first) {
                std::panic::panic_any(Hostile(log.clone(), 0));
            }
            ready(Ok::<_, ()>(()))
        },
    ));
    assert_eq!(report.reason, Reason::Completed);
    assert_eq!(*log.lock().unwrap(), [0]);
}

struct Child(Hostile, bool);
impl Future for Child {
    type Output = Result<(), Hostile>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        if self.1 {
            Poll::Ready(Err(Hostile(self.0 .0.clone(), 1)))
        } else {
            Poll::Pending
        }
    }
}
#[test]
fn cancel_running_child() {
    let log = Log::default();
    abandon(
        supervise(policy(), Clock::default(), CancellationToken::new(), |_| {
            Child(Hostile(log.clone(), 0), false)
        }),
        &log,
        1,
    );
}

#[test]
fn destructor_failure_keeps_precedence_over_child_error() {
    let log = Log::default();
    let report = LocalExecutor::new().run_until(supervise(
        {
            let mut spec = policy();
            spec.restart = Restart::Never;
            spec
        },
        Clock::default(),
        CancellationToken::new(),
        |_| Child(Hostile(log.clone(), 0), true),
    ));
    assert!(matches!(report.last, Some(Err(Failure::Panic(_)))));
    assert_eq!(*log.lock().unwrap(), [0, 1]);
}

#[test]
fn cancel_supervisor_reports() {
    let log = Log::default();
    let supervisor = Supervisor::new(CancellationToken::new());
    let mut policy = policy();
    policy.restart = Restart::Never;
    for i in 0..=N {
        let log = log.clone();
        supervisor.add(policy, move |_| {
            let log = log.clone();
            async move {
                if i == N {
                    pending::<()>().await;
                }
                Err(Hostile(log, i))
            }
        });
    }
    abandon(supervisor.run(), &log, N);
}
