//! Direct dispatch benchmark. Only the submitting thread moves to the client CPU.
use std::{
    fs,
    hint::black_box,
    io::{self, BufRead},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = 64;
const PROBE: usize = 50;

fn clients(sp: ritsu_core_proto::runtime::Spawner) -> [ritsu_core_proto::scope::Scope; 2] {
    use ritsu_core_proto::scope::{Limits, Scope};
    std::array::from_fn(|_| {
        Scope::new(
            sp.clone(),
            Limits {
                tasks: Some(LIMIT / 2),
                ..Limits::default()
            },
        )
    })
}

#[cfg(test)]
#[global_allocator]
static GLOBAL: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;

#[test]
fn client_places() {
    let rt = ritsu_core_proto::runtime::Builder::new(1)
        .limit(LIMIT)
        .build()
        .unwrap();
    let sp = rt.spawner();
    drop(clients(sp.clone())); // Warm thread-local state.
    let region = stats_alloc::Region::new(GLOBAL);
    let [flood, probe] = clients(sp.clone());
    eprintln!(
        "two scopes: {:?}, inline bytes each: {}",
        region.change(),
        size_of_val(&probe)
    );
    let pending = std::future::pending::<()>;
    for _ in 0..LIMIT / 2 {
        flood.try_spawn(pending()).unwrap().detach();
    }
    assert!(flood.try_spawn(pending()).is_err());
    for _ in 0..LIMIT / 2 {
        probe.try_spawn(pending()).unwrap().detach();
    }
    assert_eq!(sp.inventory().places, LIMIT);
    rt.shutdown(Duration::from_secs(5)).unwrap();
    assert_eq!(sp.inventory().places, 0);
}

#[cfg(test)]
#[test]
fn unpolled_and_completed_jobs_have_distinct_outcomes() {
    let results = Arc::new(vec![ResultSlot::default(), ResultSlot::default()]);
    let job = |index| Job {
        results: results.clone(),
        index,
        due: Instant::now(),
        iterations: 100,
    };
    drop(job(0).execute());
    smol::block_on(job(1).execute());
    assert_eq!(results[0].end.load(Relaxed), u64::MAX);
    assert!((1..u64::MAX).contains(&results[1].end.load(Relaxed)));
}
const SECOND: u64 = 1_000_000_000;

#[inline(never)]
fn work(n: usize) {
    let mut x = black_box(1_u64);
    for _ in 0..n {
        x = x.rotate_left(13).wrapping_mul(0x9e3779b97f4a7c15);
    }
    black_box(x);
}

fn median_ns(n: usize) -> u64 {
    let mut samples = [0; 11];
    for sample in &mut samples {
        let t = Instant::now();
        for _ in 0..100 {
            work(n);
        }
        *sample = t.elapsed().as_nanos() as u64 / 100;
    }
    samples.sort_unstable();
    samples[5]
}

#[derive(Default)]
struct ResultSlot {
    wait: AtomicU64,
    end: AtomicU64,
}

struct Job {
    results: Arc<Vec<ResultSlot>>,
    index: usize,
    due: Instant,
    iterations: usize,
}

impl Job {
    async fn execute(self) {
        let slot = &self.results[self.index];
        slot.wait
            .store(self.due.elapsed().as_nanos() as u64, Relaxed);
        work(self.iterations);
        slot.end
            .store(self.due.elapsed().as_nanos() as u64, Relaxed);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // A full arm drops the future without polling it.
        let slot = &self.results[self.index];
        if slot.end.load(Relaxed) == 0 {
            slot.end.store(u64::MAX, Relaxed);
        }
    }
}

fn clocks() -> (u64, u64) {
    let mut client = 0;
    let mut server = 0;
    for entry in fs::read_dir("/proc/self/task").unwrap() {
        let path = entry.unwrap().path();
        let ns: u64 = fs::read_to_string(path.join("schedstat"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        if path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<u32>()
            .unwrap()
            == std::process::id()
        {
            client = ns;
        } else {
            server += ns;
        }
    }
    (client, server)
}

struct Sample {
    probe: bool,
    lag: u64,
    submit: u64,
}

fn percentile(values: &mut [u64], per_mille: usize) -> u64 {
    values.sort_unstable();
    values
        .get((values.len() * per_mille).div_ceil(1000).saturating_sub(1))
        .copied()
        .unwrap_or(0)
}

fn report(samples: &[Sample], results: &[ResultSlot], probe: bool) {
    let mut lag = vec![];
    let mut wait = vec![];
    let mut end = vec![];
    let mut refused = 0;
    for (s, r) in samples.iter().zip(results) {
        if s.probe != probe {
            continue;
        }
        lag.push(s.lag);
        match r.end.load(Relaxed) {
            0 => panic!("missing result"),
            u64::MAX => {
                assert!(s.lag + s.submit <= 2 * SECOND);
                refused += s.submit;
            }
            ns => {
                assert!(ns <= 2 * SECOND);
                wait.push(r.wait.load(Relaxed));
                end.push(ns);
            }
        }
    }
    println!(
        "{} {} {} {} {} {} {} {}",
        end.len(),
        lag.len() - end.len(),
        refused,
        percentile(&mut lag, 990),
        lag.last().unwrap(),
        percentile(&mut wait, 990),
        percentile(&mut end, 990),
        percentile(&mut end, 999)
    );
}

fn offer(phases: &[(usize, usize)], iterations: usize, submit: &impl Fn(bool, Job)) {
    let count = phases
        .iter()
        .map(|(rate, seconds)| (rate + PROBE) * seconds)
        .sum::<usize>();
    let results = Arc::new(
        (0..count)
            .map(|_| ResultSlot::default())
            .collect::<Vec<_>>(),
    );
    let mut samples = Vec::with_capacity(count);
    let mut windows = vec![];
    let mut start = Instant::now();
    for &(rate, seconds) in phases {
        let first = samples.len();
        let (c, w) = clocks();
        let (mut i, mut j) = (0, 0);
        for index in first..first + (rate + PROBE) * seconds {
            let flood = i * SECOND / rate as u64;
            let healthy = 7_130_000 + j * SECOND / PROBE as u64;
            let probe = healthy < flood;
            if probe {
                j += 1;
            } else {
                i += 1;
            }
            let due = start + Duration::from_nanos(flood.min(healthy));
            if due > Instant::now() {
                thread::sleep(due.duration_since(Instant::now()) + Duration::from_micros(80));
            }
            let now = Instant::now();
            submit(
                probe,
                Job {
                    results: results.clone(),
                    index,
                    due,
                    iterations,
                },
            );
            samples.push(Sample {
                probe,
                lag: (now - due).as_nanos() as u64,
                submit: now.elapsed().as_nanos() as u64,
            });
        }
        start += Duration::from_secs(seconds as u64);
        thread::sleep(start.saturating_duration_since(Instant::now()));
        let (client, worker) = clocks();
        windows.push((first..samples.len(), client - c, worker - w));
    }
    while Arc::strong_count(&results) != 1 {
        assert!(start.elapsed() < Duration::from_secs(2), "drain timeout");
        thread::sleep(Duration::from_millis(1));
    }
    let results = Arc::into_inner(results).unwrap();
    // Reconstruct dispatch order only after drain. No additional clock reads.
    if let Some((range, _, _)) = windows.get(1) {
        let high = &samples[range.clone()];
        let first = high.iter().position(|s| s.probe).unwrap();
        let rate = phases[1].0 as u64;
        let mut trace = String::new();
        for i in first.saturating_sub(32)..=first {
            let due = if i == first {
                7_130_000
            } else {
                i as u64 * SECOND / rate
            };
            let ok = results[range.start + i].end.load(Relaxed) != u64::MAX;
            trace.push_str(&format!(
                " {}{}",
                due + high[i].lag,
                if ok { '+' } else { '-' }
            ));
        }
        eprintln!("{rate}/s submit ns (+ ok, - busy), last is first probe:{trace}");
    }
    for (range, client, worker) in windows {
        println!("{client} {worker}");
        for probe in [false, true] {
            report(&samples[range.clone()], &results[range.clone()], probe);
        }
    }
}

fn dispatch(client: &str, iterations: usize, submit: impl Fn(bool, Job)) {
    assert!(Command::new("taskset")
        .args(["-pc", client, &std::process::id().to_string()])
        .output()
        .unwrap()
        .status
        .success());
    for line in io::stdin().lock().lines() {
        let fields = line
            .unwrap()
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect::<Vec<usize>>();
        assert_eq!(fields.len() % 2, 0);
        let phases = fields
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| (p[0], p[1]))
            .collect::<Vec<_>>();
        offer(&phases, iterations, &submit);
    }
}

pub(super) fn run(arm: &str, client: &str, mut iterations: usize) {
    if iterations == 0 {
        iterations = 50_000;
        for _ in 0..3 {
            iterations = iterations * 50_000 / median_ns(iterations) as usize;
        }
    }
    println!("{iterations} {}", median_ns(iterations));
    match arm {
        "new" => {
            let rt = ritsu_core_proto::runtime::Builder::new(1)
                .limit(LIMIT)
                .build()
                .unwrap();
            let sp = rt.spawner();
            dispatch(client, iterations, |_, job| {
                sp.spawn(job.execute()).detach()
            });
        }
        "scoped" => {
            let rt = ritsu_core_proto::runtime::Builder::new(1)
                .limit(LIMIT)
                .build()
                .unwrap();
            let scopes = clients(rt.spawner());
            dispatch(client, iterations, |probe, job| {
                if let Ok(task) = scopes[usize::from(probe)].try_spawn(job.execute()) {
                    task.detach();
                }
            });
        }
        "present" => {
            let rt = ritsu::runtime::Runtime::new(1, LIMIT).unwrap();
            let sp = rt.spawner();
            dispatch(client, iterations, |_, job| {
                if let Ok(task) = sp.spawn(job.execute()) {
                    task.detach();
                }
            });
        }
        "tokio" => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .build()
                .unwrap();
            let slots = Arc::new(tokio::sync::Semaphore::new(LIMIT));
            dispatch(client, iterations, |_, job| {
                if let Ok(permit) = slots.clone().try_acquire_owned() {
                    rt.spawn(async move {
                        let _permit = permit;
                        job.execute().await;
                    });
                }
            });
        }
        _ => panic!("unknown arm"),
    }
}
