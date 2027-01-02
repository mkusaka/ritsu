//! Seeds, time budgets, failure reports and the hang watchdog.

use crate::{Rng, Token};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    io::Write,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    sync::{Arc, Mutex, MutexGuard, Once, OnceLock, PoisonError},
    time::{Duration, Instant},
};

/// Panic payload of faults that a test injects on purpose. The panic hook
/// does not print them. A token identifies the payload.
pub struct Injected(pub Option<Token>);

/// Panic on purpose.
pub fn inject() -> ! {
    std::panic::panic_any(Injected(None))
}

/// Panic on purpose with a payload that is accounted for.
pub fn inject_token(token: Token) -> ! {
    std::panic::panic_any(Injected(Some(token)))
}

/// Do not print panics that the library raises by contract during a call.
pub fn quietly<T>(work: impl FnOnce() -> T) -> T {
    let before = QUIET.with(|quiet| quiet.replace(true));
    let result = catch_unwind(AssertUnwindSafe(work));
    QUIET.with(|quiet| quiet.set(before));
    result.unwrap_or_else(|payload| resume_unwind(payload))
}

/// Lock even if a failed case poisoned the mutex.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const TRACE_LINES: usize = 300;
type Trace = Arc<Mutex<History>>;

#[derive(Default)]
struct History {
    phases: VecDeque<String>,
    wire: VecDeque<String>,
}

struct Watched {
    name: String,
    seed: u64,
    deadline: Instant,
    trace: Trace,
    trace_fresh: bool,
}

static WATCHED: Mutex<BTreeMap<u64, Watched>> = Mutex::new(BTreeMap::new());
static START: Once = Once::new();
static START_TIME: OnceLock<Instant> = OnceLock::new();

static ENVIRONMENT: Mutex<Option<String>> = Mutex::new(None);

/// Record that the machine and not the library fails. The report of the
/// failure that follows says so.
pub fn environment_problem(text: &str) {
    lock(&ENVIRONMENT).get_or_insert_with(|| text.into());
}

/// End the current test after this case, for example because the case may not
/// use a scarce resource again.
pub fn enough() {
    ENOUGH.with(|enough| enough.set(true));
}

fn failed(name: &str, seed: u64) -> String {
    match &*lock(&ENVIRONMENT) {
        Some(text) => format!(
            "\nritsu-stress: ENVIRONMENT PROBLEM in {name}, not a bug of ritsu: {text}\nseed {seed}"
        ),
        None => format!("\nritsu-stress: FAILED {name} with seed {seed}"),
    }
}

thread_local! {
    static ENOUGH: Cell<bool> = const { Cell::new(false) };
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

fn setting<T: std::str::FromStr>(name: &str) -> Option<T> {
    let text = std::env::var(name).ok()?;
    match text.parse() {
        Ok(value) => Some(value),
        Err(_) => panic!("{name}={text} is not valid"),
    }
}

/// Record one operation of the current case. The closure runs only for a
/// traced case. The trace is printed on failure or hang.
pub fn note(text: impl FnOnce() -> String) {
    record(false, text);
}

/// Record wire operations separately so keepalive traffic cannot evict phases.
pub fn note_wire(text: impl FnOnce() -> String) {
    record(true, text);
}

fn record(wire: bool, text: impl FnOnce() -> String) {
    TRACE.with(|trace| {
        if let Some(trace) = &*trace.borrow() {
            let since = START_TIME.get_or_init(Instant::now).elapsed();
            let line = format!("{:.3} {}", since.as_secs_f64(), text());
            let mut trace = lock(trace);
            let lines = if wire {
                &mut trace.wire
            } else {
                &mut trace.phases
            };
            if lines.len() == TRACE_LINES {
                lines.pop_front();
            }
            lines.push_back(line);
        }
    });
}

/// The trace of the current case, to pass to a thread that it starts.
#[derive(Clone)]
pub struct Tracer(Option<Trace>);
impl Tracer {
    pub fn current() -> Self {
        Self(TRACE.with(|trace| trace.borrow().clone()))
    }
    /// Let [`note`] on this thread add to the trace.
    pub fn enter(&self) {
        TRACE.with(|slot| slot.borrow_mut().clone_from(&self.0));
    }
}

// Written straight to the descriptor. The capture of libtest would swallow
// output of print macros when the process exits early.
fn report(text: &str) {
    let mut out = std::io::stderr().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

fn replay(name: &str, seed: u64) -> String {
    let driver = match std::env::var("RITSU_STRESS_IO").as_deref() {
        Ok("worker") => "RITSU_STRESS_IO=worker ",
        Ok("thread") => "RITSU_STRESS_IO=thread ",
        _ => "",
    };
    let tcp = std::env::var("RITSU_STRESS_TCP")
        .ok()
        .and_then(|text| text.parse::<usize>().ok())
        .map(|limit| format!("RITSU_STRESS_TCP={limit} "))
        .unwrap_or_default();
    let clock = if cfg!(feature = "test-clock") {
        " --features test-clock"
    } else {
        ""
    };
    format!("replay with {driver}{tcp}RITSU_STRESS_SEED={seed} cargo +stable test --locked -p ritsu-stress{clock} {name} -- --exact\n")
}

fn tail(trace: &Trace) -> String {
    let trace = lock(trace);
    let mut text = String::new();
    for (label, lines) in [("phases", &trace.phases), ("wire", &trace.wire)] {
        if !lines.is_empty() {
            text.push_str(&format!("{label}:\n"));
            for line in lines {
                text.push_str(&format!("  {line}\n"));
            }
        }
    }
    text
}

#[cfg(feature = "runtime-debug")]
fn capture_runtime() {
    if std::env::var_os("RITSU_STRESS_DEBUG_DIR")
        .is_some_and(|dir| ritsu::runtime_debug::capture(std::path::Path::new(&dir)).is_err())
    {
        eprintln!("ritsu-stress: runtime debug capture failed");
    }
}

#[cfg(not(target_os = "linux"))]
fn native_waits() {}

// An epoll fdinfo entry lists the registered events and token, not readiness.
#[cfg(target_os = "linux")]
fn native_waits() {
    use std::fs::{read_dir, read_to_string};
    for thread in read_dir("/proc/self/task").into_iter().flatten().flatten() {
        let path = thread.path();
        let comm = read_to_string(path.join("comm")).unwrap_or_default();
        let wait = read_to_string(path.join("wchan")).unwrap_or_default();
        let cpu = read_to_string(path.join("schedstat")).unwrap_or_default();
        report(&format!(
            "  thread {:?} {} wait={} schedstat={}\n",
            thread.file_name(),
            comm.trim(),
            wait.trim(),
            cpu.trim()
        ));
    }
    for fd in read_dir("/proc/self/fdinfo")
        .into_iter()
        .flatten()
        .flatten()
    {
        let info = read_to_string(fd.path()).unwrap_or_default();
        for line in info.lines().filter(|line| {
            line.starts_with("tfd:")
                || line.starts_with("it_value:")
                || line.starts_with("clockid:")
        }) {
            report(&format!("  fd {:?}: {line}\n", fd.file_name()));
        }
    }
}

fn start() {
    START.call_once(|| {
        let previous = std::panic::take_hook();
        let show = std::env::var_os("RITSU_STRESS_SHOW_INJECTED").is_some();
        std::panic::set_hook(Box::new(move |info| {
            let quiet = QUIET.try_with(Cell::get).unwrap_or(false);
            if !quiet && (show || !info.payload().is::<Injected>()) {
                previous(info);
            }
        }));
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_millis(200));
            let now = Instant::now();
            let watched = lock(&WATCHED);
            if let Some(hung) = watched.values().find(|case| case.deadline <= now) {
                #[cfg(feature = "runtime-debug")]
                capture_runtime();
                report(&format!(
                    "\nritsu-stress: HANG in {} with seed {} (watchdog overdue by {:?})\n{}{}",
                    hung.name,
                    hung.seed,
                    now.duration_since(hung.deadline),
                    replay(&hung.name, hung.seed),
                    tail(&hung.trace),
                ));
                if hung.trace_fresh {
                    native_waits();
                }
                std::process::exit(101);
            }
        });
    });
}

struct Watch(u64);
impl Watch {
    fn new(name: &str, seed: u64, trace: Trace, trace_fresh: bool) -> Self {
        let limit = Duration::from_secs(setting("RITSU_STRESS_HANG_SECS").unwrap_or(120));
        let mut watched = lock(&WATCHED);
        let id = watched.last_key_value().map_or(0, |(id, _)| id + 1);
        let case = Watched {
            name: name.into(),
            seed,
            deadline: Instant::now() + limit,
            trace,
            trace_fresh,
        };
        watched.insert(id, case);
        Self(id)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        lock(&WATCHED).remove(&self.0);
    }
}

fn attempt(
    name: &str,
    seed: u64,
    trace_fresh: bool,
    case: impl FnOnce(&mut Rng),
) -> Result<(), Box<dyn Any + Send>> {
    let traced = trace_fresh || setting::<u64>("RITSU_STRESS_SEED").is_some();
    let trace = Trace::default();
    if traced {
        TRACE.with(|slot| *slot.borrow_mut() = Some(trace.clone()));
    }
    let watch = Watch::new(name, seed, trace.clone(), trace_fresh);
    let result = catch_unwind(AssertUnwindSafe(|| case(&mut Rng::new(seed))));
    drop(watch);
    TRACE.with(|slot| *slot.borrow_mut() = None);
    if result.is_err() && !QUIET.with(Cell::get) {
        report(&tail(&trace));
    }
    result
}

fn drive(name: &str, mut each: impl FnMut(u64)) {
    #[cfg(feature = "runtime-debug")]
    if std::env::var_os("RITSU_STRESS_DEBUG_DIR").is_some() {
        ritsu::runtime_debug::start();
    }
    start();
    if let Some(seed) = setting("RITSU_STRESS_SEED") {
        for _ in 0..setting("RITSU_STRESS_REPEAT").unwrap_or(1u64) {
            each(seed);
        }
        #[cfg(feature = "runtime-debug")]
        capture_runtime();
        return;
    }
    // The name separates the seeds of different tests.
    let mut base: u64 = setting("RITSU_STRESS_BASE").unwrap_or(0);
    for byte in name.bytes() {
        base = (base ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let mut seeds = Rng::new(base);
    let limit = Duration::from_secs_f64(setting("RITSU_STRESS_SECS").unwrap_or(0.5));
    let begin = Instant::now();
    let mut cases = 0u64;
    loop {
        each(seeds.next_u64());
        cases += 1;
        if begin.elapsed() >= limit || ENOUGH.with(Cell::take) {
            break;
        }
    }
    println!("{name}: {cases} cases in {:?}", begin.elapsed());
}

/// Run a case with threads for the time budget. A seed fixes the choices of
/// the test but not the thread schedule, so replay it with
/// `RITSU_STRESS_REPEAT`. `name` must be the name of the test function.
pub fn stress(name: &str, case: impl Fn(&mut Rng)) {
    threaded(name, false, case);
}

/// As [`stress`], but also retain the last operations for a fresh seed.
pub fn stress_traced(name: &str, case: impl Fn(&mut Rng)) {
    threaded(name, true, case);
}

fn threaded(name: &str, trace_fresh: bool, case: impl Fn(&mut Rng)) {
    drive(name, |seed| {
        if let Err(payload) = attempt(name, seed, trace_fresh, &case) {
            report(&format!("{}\n{}", failed(name, seed), replay(name, seed)));
            resume_unwind(payload);
        }
    });
}

/// Run a single-threaded case, which a seed reproduces exactly. The case gets
/// a number of steps. After a failure the smallest failing number is searched
/// and reported. Set `RITSU_STRESS_STEPS` to replay it.
pub fn model(name: &str, max_steps: usize, case: impl Fn(&mut Rng, usize)) {
    let fixed = setting::<usize>("RITSU_STRESS_STEPS");
    drive(name, |seed| {
        let steps = fixed.unwrap_or(max_steps);
        let Err(payload) = attempt(name, seed, false, |rng| case(rng, steps)) else {
            return;
        };
        QUIET.with(|quiet| quiet.set(true));
        let least = (0..steps)
            .find(|&n| attempt(name, seed, false, |rng| case(rng, n)).is_err())
            .unwrap_or(steps);
        QUIET.with(|quiet| quiet.set(false));
        report(&format!(
            "{}, fails from {least} steps\nRITSU_STRESS_STEPS={least} {}",
            failed(name, seed),
            replay(name, seed)
        ));
        resume_unwind(payload);
    });
}
