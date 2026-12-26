//! Active subsets selected after admission, initial steals and first poll.
#![forbid(unsafe_code)]
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{coop, oneshot, LocalExecutor, Runtime};
use std::{
    future::{poll_fn, Future},
    hint::black_box,
    pin::Pin,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[path = "../worker_cpu.rs"]
mod worker_cpu;

const SLOTS: usize = 16;
const TURNS: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

fn assign(first: usize) -> Vec<usize> {
    assert!(first <= SLOTS);
    // Interleave activations while both workers have assigned jobs.
    let mut order = Vec::with_capacity(SLOTS);
    for i in 0..SLOTS {
        if i < first {
            order.push(0)
        }
        if i < SLOTS - first {
            order.push(1)
        }
    }
    order
}

fn sample(label: &str, round: usize, first: usize, work: usize) {
    let rt = match label {
        "steal" => Runtime::with_work_stealing(2, SLOTS),
        #[cfg(target_has_atomic = "64")]
        "slots" => backends::slots(2, SLOTS),
        _ => unreachable!(),
    }
    .unwrap();
    let ex = LocalExecutor::new();
    let sp = rt.spawner();
    let owners = [0, 1].map(|id| {
        ex.run_until(
            sp.spawn_on(id, async move {
                worker_cpu::bind_worker("RITSU_SKEW_CPUS", id);
                thread::current().id()
            })
            .unwrap(),
        )
        .unwrap()
    });
    assert_ne!(owners[0], owners[1]);
    let (announced, registrations) = mpsc::channel();
    let mut jobs = Vec::with_capacity(2 * SLOTS);
    let setup = Instant::now();
    while jobs.len() < 2 * SLOTS {
        let id = jobs.len();
        let announce = announced.clone();
        let job = async move {
            let owner = thread::current().id();
            let slot = owners.iter().position(|x| *x == owner).unwrap();
            let (send, mut start) = oneshot::channel::<()>();
            let mut report = Some(send);
            let mut waits = Vec::with_capacity(TURNS);
            poll_fn(|cx| {
                let result = Pin::new(&mut start).poll(cx);
                if let Some(launch) = report.take() {
                    assert!(result.is_pending());
                    announce.send((slot, id, launch)).unwrap();
                }
                result
            })
            .await
            .unwrap();
            let mut x = black_box(id as u64);
            for _ in 0..TURNS {
                for _ in 0..work {
                    x = black_box(x.rotate_left(7).wrapping_add(13));
                }
                let posted = Instant::now();
                coop::yield_now().await;
                waits.push(posted.elapsed().as_nanos());
                assert_eq!(thread::current().id(), owner);
            }
            black_box(x);
            (Instant::now(), waits)
        };
        if let Ok(task) = sp.spawn(job) {
            jobs.push(Some(task));
        } else {
            // An in-flight steal briefly holds a seat on each worker.
            assert!(setup.elapsed() < TIMEOUT);
            thread::yield_now();
        }
    }
    let mut groups = [Vec::new(), Vec::new()];
    for _ in 0..2 * SLOTS {
        let (slot, id, go) = registrations.recv_timeout(TIMEOUT).unwrap();
        groups[slot].push((id, go));
    }
    assert_eq!([groups[0].len(), groups[1].len()], [SLOTS, SLOTS]);
    let mut running = Vec::with_capacity(SLOTS);
    let mut samples = Vec::with_capacity(SLOTS * TURNS);
    let order = assign(first);
    let begin = Instant::now();
    for slot in order {
        let (id, launch) = groups[slot].pop().unwrap();
        running.push(jobs[id].take().unwrap());
        launch.send(()).unwrap();
    }
    let mut end = begin;
    for task in running {
        let (done, mut waits) = ex.run_until(task).unwrap();
        samples.append(&mut waits);
        end = end.max(done);
    }
    for task in jobs.into_iter().flatten() {
        task.abort();
        assert!(ex.run_until(task).is_err());
    }
    rt.shutdown();
    let n = samples.len();
    assert_eq!(n, SLOTS * TURNS);
    samples.sort_unstable();
    println!(
        "{label},{round},{work},{first},{},{n},{},{},{},{}",
        SLOTS - first,
        samples[n / 2],
        samples[n * 99 / 100],
        samples[n * 999 / 1000],
        (end - begin).as_nanos()
    );
}

fn main() {
    println!("scheduler,round,work,first,second,yields,p50_ns,p99_ns,p999_ns,elapsed_ns");
    for round in 0..=9 {
        for work in [0, 512, 4096] {
            let mut loads = [8, 12, 16];
            loads.rotate_left(round % 3);
            for load in loads {
                let first = if round % 2 == 0 { load } else { SLOTS - load };
                for label in [
                    "steal",
                    #[cfg(target_has_atomic = "64")]
                    "slots",
                ] {
                    sample(label, round, first, work);
                }
            }
        }
    }
}

#[test]
fn redistributing_work_preserves_total_demand() {
    for first in 0..=SLOTS {
        let order = assign(first);
        assert_eq!(order.len(), SLOTS);
        assert_eq!(order.iter().filter(|&&id| id == 0).count(), first);
        assert_eq!(order.iter().filter(|&&id| id == 1).count(), SLOTS - first);
    }
}
