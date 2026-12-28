//! A task whose operations are always ready gives way after 64 of them. One worker, so that
//! nobody else can help.
use ritsu::{
    channel,
    coop::{checkpoint, DEFAULT_BUDGET},
};
use ritsu_core_proto::{
    room::Room,
    runtime::{self, Builder, Runtime, Spawner},
};
use std::{
    future::{pending, Future},
    pin::pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);
const UNITS: usize = DEFAULT_BUDGET as usize;

/// Ends the process instead of waiting forever for a neighbour that never runs.
fn with_one_worker<T>(test: impl FnOnce(&Runtime) -> T) -> T {
    let (ended, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LIMIT:?}");
            std::process::abort();
        }
    });
    let runtime = Builder::new(1).build().unwrap();
    let output = test(&runtime);
    runtime.shutdown(LIMIT).unwrap();
    drop(ended);
    output
}

/// Runs a loop that is always ready beside a neighbour that ends it. Returns its rounds.
fn beside<F>(work: impl FnOnce(Arc<AtomicBool>) -> F + Send + 'static) -> usize
where
    F: Future<Output = usize> + Send + 'static,
{
    with_one_worker(|runtime| {
        runtime.block_on(runtime.spawn(async move {
            let stop = Arc::new(AtomicBool::new(false));
            let spawner = Spawner::current().unwrap();
            let busy = spawner.spawn(work(stop.clone()));
            let neighbour = spawner.spawn(async move { stop.store(true, SeqCst) });
            neighbour.await.unwrap();
            busy.await.unwrap()
        }))
    })
    .unwrap()
}

#[test]
fn messages_that_are_always_there_leave_a_turn_to_the_neighbour() {
    let rounds = beside(|stop| async move {
        let (sender, receiver) = channel::bounded(1);
        let mut rounds = 0;
        while !stop.load(SeqCst) {
            sender.send(rounds).await.unwrap();
            assert_eq!(receiver.recv().await, Ok(rounds));
            rounds += 1;
        }
        rounds
    });
    // A round has two operations.
    assert!((1..=UNITS / 2 + 1).contains(&rounds), "{rounds}");
}

#[test]
fn children_that_are_ready_leave_a_turn_to_the_neighbour() {
    let rounds = with_one_worker(|runtime| {
        runtime.block_on(runtime.spawn(async {
            let spawner = Spawner::current().unwrap();
            let children: Vec<_> = (0..4 * UNITS).map(|_| spawner.spawn(async {})).collect();
            while !children.iter().all(|child| child.is_finished()) {
                ritsu::coop::yield_now().await;
            }
            // So no join waits, and only the budget lets the neighbour in.
            let mut set = spawner.join_set();
            children.into_iter().for_each(|child| {
                set.add(child);
            });
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let neighbour = spawner.spawn(async move { flag.store(true, SeqCst) });
            let mut rounds = 0;
            while !stop.load(SeqCst) && set.join_next().await.is_some() {
                rounds += 1;
            }
            neighbour.await.unwrap();
            rounds
        }))
    });
    let rounds = rounds.unwrap();
    assert!((1..=UNITS + 1).contains(&rounds), "{rounds}");
}

#[cfg(unix)]
mod sockets {
    use super::*;
    use ritsu_core_proto::unix::{UnixDatagram, UnixStream};
    use std::future::poll_fn;

    /// Two ends of a stream. If asked, both are watched by the driver already.
    async fn pair(watched: bool) -> (UnixStream, UnixStream) {
        let (mut one, mut two) = UnixStream::pair().unwrap();
        if watched {
            for _ in 0..2 {
                {
                    let mut byte = [0; 1];
                    let mut read = pin!(two.read(&mut byte));
                    poll_fn(|context| {
                        assert!(read.as_mut().poll(context).is_pending());
                        Poll::Ready(())
                    })
                    .await;
                    one.write_all(b"x").await.unwrap();
                    assert_eq!(read.await.unwrap(), 1);
                }
                std::mem::swap(&mut one, &mut two);
            }
        }
        (one, two)
    }

    #[test]
    fn a_stream_that_is_always_ready_leaves_a_turn_to_the_neighbour() {
        for watched in [false, true] {
            let rounds = beside(move |stop| async move {
                let (mut one, mut two) = pair(watched).await;
                let mut rounds = 0;
                while !stop.load(SeqCst) {
                    one.write_all(b"x").await.unwrap();
                    assert_eq!(two.read(&mut [0; 8]).await.unwrap(), 1);
                    rounds += 1;
                }
                rounds
            });
            assert!(rounds <= UNITS / 2 + 1, "{rounds}, watched: {watched}");
        }
    }

    #[test]
    fn errors_and_the_end_of_a_stream_are_charged() {
        for watched in [false, true] {
            for reads in [false, true] {
                let rounds = beside(move |stop| async move {
                    let (mut one, two) = pair(watched).await;
                    drop(two);
                    let mut rounds = 0;
                    while !stop.load(SeqCst) {
                        if reads {
                            assert_eq!(one.read(&mut [0; 8]).await.unwrap(), 0);
                        } else {
                            assert!(one.write(b"x").await.is_err());
                        }
                        rounds += 1;
                    }
                    rounds
                });
                assert!(rounds <= UNITS + 1, "{rounds}, {watched}, {reads}");
            }
        }
    }

    #[test]
    fn datagrams_that_are_always_there_leave_a_turn_to_the_neighbour() {
        let rounds = beside(|stop| async move {
            let (one, two) = UnixDatagram::pair().unwrap();
            let mut rounds = 0;
            while !stop.load(SeqCst) {
                one.send(b"x").await.unwrap();
                assert_eq!(two.recv(&mut [0; 8]).await.unwrap(), 1);
                rounds += 1;
            }
            rounds
        });
        assert!(rounds <= UNITS / 2 + 1, "{rounds}");
    }
}

#[test]
fn units_of_a_scope_leave_a_turn_to_the_neighbour() {
    let rounds = beside(|stop| async move {
        let room = Arc::new(Room::new(1));
        let mut rounds = 0;
        while !stop.load(SeqCst) {
            room.take(1).await.unwrap();
            room.give_back(1).run();
            rounds += 1;
        }
        rounds
    });
    assert!((1..=UNITS + 1).contains(&rounds), "{rounds}");
}

#[test]
fn a_task_without_units_goes_behind_all_others() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let all = log.clone();
    with_one_worker(|runtime| {
        runtime.block_on(runtime.spawn(async move {
            let mut group = Spawner::current().unwrap().group();
            let busy = all.clone();
            group.spawn(async move {
                for round in 0..=2 * UNITS {
                    checkpoint().await;
                    if round % UNITS == 0 {
                        busy.lock().unwrap().push("busy");
                    }
                }
            });
            for name in ["one", "two", "three"] {
                let log = all.clone();
                group.spawn(async move {
                    for _ in 0..2 {
                        log.lock().unwrap().push(name);
                        ritsu::coop::yield_now().await;
                    }
                });
            }
            for result in group.join_all().await {
                result.unwrap();
            }
        }))
    })
    .unwrap();
    // The turns of all of them, one after the other.
    let turn = ["busy", "one", "two", "three"];
    let expected: Vec<_> = turn.into_iter().chain(turn).chain(["busy"]).collect();
    assert_eq!(*log.lock().unwrap(), expected);
}

#[test]
fn a_wake_that_comes_while_the_units_are_gone_is_kept() {
    // Miri takes half a second for each, and LIMIT holds there too.
    const ROUNDS: usize = if cfg!(miri) { 20 } else { 200 };
    with_one_worker(|runtime| {
        let (sender, receiver) = channel::bounded::<usize>(1);
        let count = Arc::new(AtomicUsize::new(0));
        let taken = count.clone();
        let task = runtime.spawn(async move {
            for round in 0..ROUNDS {
                // Leaves between no unit and two for the receive.
                for _ in 0..UNITS - round % 3 {
                    checkpoint().await;
                }
                assert_eq!(receiver.recv().await, Ok(round));
                taken.fetch_add(1, SeqCst);
            }
        });
        for round in 0..ROUNDS {
            runtime::block_on(sender.send(round)).unwrap();
        }
        runtime::block_on(task).unwrap();
        assert_eq!(count.load(SeqCst), ROUNDS);
    });
}

#[test]
fn a_block_on_inside_of_a_turn_has_units_of_its_own() {
    with_one_worker(|runtime| {
        runtime.block_on(runtime.spawn(async {
            let noop = &mut Context::from_waker(Waker::noop());
            for _ in 0..UNITS {
                assert!(pin!(checkpoint()).poll(noop).is_ready());
            }
            assert!(pin!(checkpoint()).poll(noop).is_pending());
            runtime::block_on(async {
                // More than one turn of it.
                for _ in 0..3 * UNITS {
                    checkpoint().await;
                }
            });
            assert!(pin!(checkpoint()).poll(noop).is_pending(), "as before");
        }))
    })
    .unwrap();
}

/// Receives in its destructor, and says whether the message that is there came.
struct Last(channel::Receiver<u8>, mpsc::Sender<bool>);
impl Drop for Last {
    fn drop(&mut self) {
        let polled = pin!(self.0.recv()).poll(&mut Context::from_waker(Waker::noop()));
        self.1.send(polled == Poll::Ready(Ok(7))).unwrap();
    }
}

// More of them than there are units, so that they cannot live on those of one turn.
#[test]
fn every_destructor_at_the_end_has_units() {
    const TASKS: usize = 3 * UNITS;
    for local in [false, true] {
        let (report, reports) = mpsc::channel();
        with_one_worker(|runtime| {
            let sleepers = runtime.spawn(async move {
                for _ in 0..TASKS {
                    let (sender, receiver) = channel::bounded(1);
                    sender.try_send(7).unwrap();
                    let last = Last(receiver, report.clone());
                    let sleeper = async move {
                        let _last = last;
                        pending::<()>().await;
                    };
                    if local {
                        ritsu_core_proto::local::spawn_local(sleeper).detach();
                    } else {
                        Spawner::current().unwrap().spawn(sleeper).detach();
                    }
                }
            });
            runtime::block_on(sleepers).unwrap();
            // The last turn before the end uses up its units.
            let spent = runtime.spawn(async {
                let noop = &mut Context::from_waker(Waker::noop());
                while pin!(checkpoint()).poll(noop).is_ready() {}
            });
            runtime::block_on(spent).unwrap();
        });
        let all: Vec<_> = reports.iter().collect();
        assert_eq!(all, [true; TASKS], "local: {local}");
    }
}

#[test]
fn a_task_that_is_cut_off_without_units_has_them_in_its_destructor() {
    let (report, reports) = mpsc::channel();
    with_one_worker(|runtime| {
        let (sender, receiver) = channel::bounded(1);
        sender.try_send(7).unwrap();
        let last = Last(receiver, report);
        let (runs, running) = mpsc::channel();
        runtime
            .spawn(async move {
                let _last = last;
                runs.send(()).unwrap();
                // Each turn ends because of the budget, so the end finds it queued again.
                loop {
                    checkpoint().await;
                }
            })
            .detach();
        running.recv_timeout(LIMIT).unwrap();
    });
    assert_eq!(reports.recv_timeout(LIMIT), Ok(true));
}
