//! From one seed to a verdict, a smaller program and a command that repeats it.
use crate::{
    engine::{Loom, Shuttle, Threads},
    program, sequence,
    sim::{Faults, World},
    stall::Stalls,
    Generate, Rng, Subject,
};
use std::{
    cell::{Cell, RefCell},
    fmt::Debug,
    io::Write,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, Once,
    },
    time::{Duration, Instant},
};

/// How much each derived check does on a push. `RITSU_CHECK_SCALE` multiplies the
/// number of seeds, for longer runs at night.
#[derive(Clone, Copy, Debug)]
pub struct Effort {
    /// Seeds of generated sequences, and steps in each.
    pub sequences: (u64, usize),
    /// Seeds for real threads, and repetitions of each program.
    pub threads: (u64, usize),
    /// Seeds for Loom, and orders after which it stops exploring a program.
    pub loom: (u64, usize),
    /// Preemptions that Loom inserts at most.
    pub preemptions: usize,
    /// Threads and operations per thread for Loom, used in turn.
    pub loom_sizes: [(usize, usize); 2],
    /// Seeds for Shuttle, and random orders of each program.
    pub shuttle: (u64, usize),
    /// Threads and operations per thread for Shuttle and real threads.
    pub size: (usize, usize),
    /// Whether some wakers of some Shuttle programs block until all others have finished or wait.
    /// Not possible if a call can block its thread.
    pub wakers_block: bool,
    /// Seeds that found a fault once. Every check runs them first.
    pub again: &'static [u64],
}

impl Effort {
    /// The default.
    pub const PUSH: Self = Self {
        sequences: (3_000, 60),
        threads: (100, 10),
        loom: (100, 20_000),
        preemptions: 2,
        loom_sizes: [(3, 1), (2, 2)],
        shuttle: (400, 25),
        size: (5, 4),
        wakers_block: true,
        again: &[],
    };
}

/// Where a check runs, for the command that repeats it.
#[derive(Clone, Copy, Debug)]
#[doc(hidden)]
pub struct Site {
    pub package: &'static str,
    pub target: &'static str,
    pub module: &'static str,
    pub check: &'static str,
}

impl Site {
    fn command(&self, seed: u64) -> String {
        // The first part of a module path is the test target.
        let module = self.module.split_once("::").map(|(_, path)| path);
        let path = module.map_or(String::new(), |path| format!("{path}::"));
        let Self {
            package,
            target,
            check,
            ..
        } = self;
        // Only simulations have a seed that depends on it, and others ignore it.
        let stalls = if always_stalls() {
            "RITSU_CHECK_STALLS=1 "
        } else {
            ""
        };
        format!(
            "{stalls}RITSU_CHECK_SEED={seed} cargo test -p {package} --test {target} -- --exact {path}{check}"
        )
    }
}

fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(
        text.parse()
            .unwrap_or_else(|_| panic!("{name} is not a number")),
    )
}

thread_local! {
    // The command for the seed in progress, until a panic has printed it.
    static COMMAND: RefCell<Option<String>> = const { RefCell::new(None) };
    static SHRINKING: Cell<bool> = const { Cell::new(false) };
}

// The commands of programs that run on threads of the system. A panic there does
// not know its test, so it prints all of them, mostly one.
static ON_THREADS: Mutex<Vec<String>> = Mutex::new(Vec::new());

// A panic inside a model can end the process before anything is reported. So the
// first one writes the seed past the output capture of the test harness.
fn announce_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let own = COMMAND.try_with(RefCell::take).ok().flatten();
            let others = || ON_THREADS.lock().map(|mut all| std::mem::take(&mut *all));
            for command in own.map_or_else(|| others().unwrap_or_default(), |own| vec![own]) {
                let _ = writeln!(
                    std::io::stderr(),
                    "a panic in progress, repeat with:\n{command}"
                );
            }
            if !SHRINKING.try_with(Cell::get).unwrap_or(false) {
                previous(info);
            }
        }));
    });
}

/// Every simulation holds up threads, also those that do not ask for it.
fn always_stalls() -> bool {
    number("RITSU_CHECK_STALLS").is_some_and(|value| value != 0)
}

fn chosen_seeds(count: u64, again: &'static [u64]) -> impl Iterator<Item = u64> {
    let (again, range) = match number("RITSU_CHECK_SEED") {
        Some(seed) => (&[][..], seed..seed + 1),
        None => {
            let first = number("RITSU_CHECK_FIRST").unwrap_or(0);
            let count = count * number("RITSU_CHECK_SCALE").unwrap_or(1);
            (again, first..first + count)
        }
    };
    again.iter().copied().chain(range)
}

// In one of this many programs, some futures are woken and only kept. In another one, some
// wakers stand still.
const KEEPING: u64 = 5;

// Run every seed. A failing program is made smaller before it is reported.
fn seeds<S: Generate, T: Clone + Debug>(
    site: Site,
    (count, again): (u64, &'static [u64]),
    generate: impl Fn(&mut Rng, &S, Option<Rng>) -> Vec<T>,
    run: impl Fn(u64, &S, &[T]) -> Result<(), String>,
) {
    let count = if cfg!(miri) {
        count.div_ceil(300)
    } else {
        count
    };
    announce_panics();
    for seed in chosen_seeds(count, again) {
        let mut rng = Rng::new(seed);
        let initial = S::initial(&mut rng);
        // Choices of their own, so that all others stay as they are for each seed.
        let keep = (seed % KEEPING == 0).then(|| Rng::new(!seed));
        let items = generate(&mut rng, &initial, keep);
        let attempt = |items: &[T]| {
            let result = catch_unwind(AssertUnwindSafe(|| run(seed, &initial, items)));
            result.unwrap_or_else(|panic| Err(message(&*panic))).err()
        };
        COMMAND.set(Some(site.command(seed)));
        let reason = attempt(&items);
        COMMAND.set(None);
        let Some(reason) = reason else {
            continue;
        };
        println!("seed {seed} failed, looking for a smaller program");
        SHRINKING.set(true);
        let (items, reason) = shrink(items, reason, attempt);
        SHRINKING.set(false);
        let mut text = format!("{} failed with seed {seed}\n", site.check);
        text += &format!("{initial:?}\n");
        for item in items {
            text += &format!("  {item:?}\n");
        }
        panic!("{text}{reason}\n\nrepeat with:\n{}\n", site.command(seed));
    }
}

pub(crate) fn message(panic: &(dyn std::any::Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
    String::from(text.unwrap_or("a panic without a message"))
}

const SHRINK_TIME: Duration = Duration::from_secs(20);

fn shrink<T: Clone>(
    mut items: Vec<T>,
    mut reason: String,
    attempt: impl Fn(&[T]) -> Option<String>,
) -> (Vec<T>, String) {
    let mut size = items.len().div_ceil(2);
    let begin = Instant::now();
    let mut left = 300;
    while size > 0 {
        let mut start = 0;
        let mut removed = false;
        while start < items.len() && left > 0 {
            // A program that runs into a limit is slow, so stop after a while.
            left = if begin.elapsed() < SHRINK_TIME {
                left - 1
            } else {
                0
            };
            let mut fewer = items.clone();
            fewer.drain(start..(start + size).min(items.len()));
            if let Some(why) = attempt(&fewer) {
                (items, reason, removed) = (fewer, why, true);
            } else {
                start += size;
            }
        }
        if left == 0 || (size == 1 && !removed) {
            break;
        }
        size = size.div_ceil(2).min(items.len());
    }
    (items, reason)
}

#[doc(hidden)]
pub fn sequences<S: Generate, A: Subject<S>>(site: Site, effort: Effort) {
    let (count, length) = effort.sequences;
    seeds::<S, _>(
        site,
        (count, effort.again),
        |rng, initial, keep| sequence::generate(rng, initial, length, keep),
        |_, initial, steps| sequence::run::<S, A>(initial, steps),
    );
}

#[doc(hidden)]
pub fn threads<S: Generate, A: Subject<S>>(site: Site, effort: Effort) {
    let (count, repeat) = effort.threads;
    let repeat = if cfg!(miri) { 1 } else { repeat };
    let (workers, tasks) = effort.size;
    seeds::<S, _>(
        site,
        (count, effort.again),
        |rng, initial, keep| program::generate(rng, initial, workers, tasks, keep),
        |_, initial, tasks| {
            (0..repeat).try_for_each(|_| {
                let (initial, tasks) = (initial.clone(), tasks.to_vec());
                let (done, result) = std::sync::mpsc::channel();
                let command = COMMAND.with_borrow(Option::clone);
                ON_THREADS.lock().unwrap().extend(command.clone());
                std::thread::spawn(move || {
                    let _ = done.send(program::run::<S, A, Threads>(&initial, &tasks, None));
                });
                // Only a call that blocks its thread instead of waiting in its
                // future gets here. The limit is not part of any other verdict.
                let blocked = |_| Err(String::from("a call blocked its thread for a minute"));
                let result = result
                    .recv_timeout(Duration::from_secs(60))
                    .unwrap_or_else(blocked);
                ON_THREADS
                    .lock()
                    .unwrap()
                    .retain(|other| Some(other) != command.as_ref());
                result
            })
        },
    );
}

#[doc(hidden)]
pub fn loom<S: Generate, A: Subject<S>>(site: Site, effort: Effort) {
    let (count, orders) = effort.loom;
    let explored = AtomicUsize::new(0);
    let cut = AtomicUsize::new(0);
    seeds::<S, _>(
        site,
        (count, effort.again),
        |rng, initial, keep| {
            let (workers, tasks) = effort.loom_sizes[rng.below(2)];
            program::generate(rng, initial, workers, tasks, keep)
        },
        |_, initial, tasks| {
            let mut model = loom::model::Builder::new();
            model.preemption_bound = Some(effort.preemptions);
            model.max_permutations = Some(orders);
            let ran = Arc::new(AtomicUsize::new(0));
            let (initial, tasks, count) = (initial.clone(), tasks.to_vec(), ran.clone());
            // Loom cannot stop early other than by a panic.
            model.check(move || {
                count.fetch_add(1, Ordering::Relaxed);
                if let Err(reason) = program::run::<S, A, Loom>(&initial, &tasks, None) {
                    panic!("{reason}");
                }
            });
            let ran = ran.load(Ordering::Relaxed);
            explored.fetch_add(ran, Ordering::Relaxed);
            cut.fetch_add(usize::from(ran >= orders), Ordering::Relaxed);
            Ok(())
        },
    );
    let (explored, cut) = (explored.into_inner(), cut.into_inner());
    println!("explored {explored} orders, {cut} programs reached the limit of {orders}");
}

#[doc(hidden)]
pub fn shuttle<S: Generate, A: Subject<S>>(site: Site, effort: Effort) {
    let (count, orders) = effort.shuttle;
    let (workers, tasks) = effort.size;
    seeds::<S, _>(
        site,
        (count, effort.again),
        |rng, initial, keep| program::generate(rng, initial, workers, tasks, keep),
        |seed, initial, tasks| {
            let still = (effort.wakers_block && seed % KEEPING == 1).then_some(seed);
            let failure = Arc::new(Mutex::new(None));
            let found = failure.clone();
            let (initial, tasks) = (initial.clone(), tasks.to_vec());
            let test = move || {
                if found.lock().unwrap().is_none() {
                    if let Err(reason) = program::run::<S, A, Shuttle>(&initial, &tasks, still) {
                        *found.lock().unwrap() = Some(reason);
                    }
                }
            };
            random_orders(seed, orders, test);
            let failure = failure.lock().unwrap().take();
            failure.map_or(Ok(()), Err)
        },
    );
}

fn random_orders(seed: u64, orders: usize, test: impl Fn() + Send + Sync + 'static) {
    // Few forced switches find other faults than many random ones.
    if seed.is_multiple_of(2) {
        let order = shuttle::scheduler::RandomScheduler::new_from_seed(seed, orders);
        run_orders(order, test);
    } else {
        let order = shuttle::scheduler::PctScheduler::new_from_seed(seed, 3, orders);
        run_orders(order, test);
    }
}

fn run_orders(
    order: impl shuttle::scheduler::Scheduler + 'static,
    test: impl Fn() + Send + Sync + 'static,
) {
    let mut config = shuttle::Config::new();
    config.failure_persistence = shuttle::FailurePersistence::None;
    config.silence_warnings = true;
    let test = move || {
        // The second scheduler rejects a program that has only one thread.
        shuttle::thread::spawn(|| ());
        test();
    };
    shuttle::Runner::new(order, config).run(test);
}

#[doc(hidden)]
pub fn simulate(
    site: Site,
    (count, orders): (u64, usize),
    faults: Faults,
    stalls: bool,
    test: impl Fn(World, Rng) + Send + Sync + 'static,
) {
    announce_panics();
    let test = Arc::new(test);
    for seed in chosen_seeds(count, &[]) {
        let test = test.clone();
        COMMAND.set(Some(site.command(seed)));
        let run = move || test(World::new(!seed, faults), Rng::new(seed));
        let result = catch_unwind(AssertUnwindSafe(|| {
            if stalls || always_stalls() {
                run_orders(Stalls::new(seed, orders), run);
            } else {
                random_orders(seed, orders, run);
            }
        }));
        COMMAND.set(None);
        if let Err(panic) = result {
            let (check, reason) = (site.check, message(&*panic));
            let command = site.command(seed);
            panic!("{check} failed with seed {seed}\n{reason}\n\nrepeat with:\n{command}\n");
        }
    }
}

/// Run a whole program against a simulated world, once for each seed and order.
///
/// ```ignore
/// simulate!(echo, (200, 20), Faults { late: 20, ..Faults::default() }, |world, mut rng| {
///     // Start workers with sys::thread, which is shuttle::thread here.
/// });
/// ```
///
/// The pair holds the number of seeds and of random orders for each. The run fails
/// if a thread panics or if all of them are blocked.
///
/// Attributes go before the name. `#[should_panic(expected = "...")]` marks a fault that is known
/// and not fixed yet. The test then fails as soon as the fault is gone.
#[macro_export]
macro_rules! simulate {
    ($(#[$attribute:meta])* $name:ident, $effort:expr, $faults:expr, $test:expr) => {
        #[test]
        $(#[$attribute])*
        #[cfg_attr(miri, ignore = "Shuttle switches stacks")]
        fn $name() {
            let site = $crate::site!($name);
            $crate::simulate(site, $effort, $faults, false, $test);
        }
    };
}

/// The same as [`simulate!`], but one thread at a time is held up for up to 1,000 steps of the
/// others. That finds faults in a window between two operations which is too narrow for other
/// orders.
#[macro_export]
macro_rules! simulate_stalls {
    ($(#[$attribute:meta])* $name:ident, $effort:expr, $faults:expr, $test:expr) => {
        #[test]
        $(#[$attribute])*
        #[cfg_attr(miri, ignore = "Shuttle switches stacks")]
        fn $name() {
            let site = $crate::site!($name);
            $crate::simulate(site, $effort, $faults, true, $test);
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! site {
    ($check:ident) => {
        $crate::Site {
            package: env!("CARGO_PKG_NAME"),
            target: env!("CARGO_CRATE_NAME"),
            module: module_path!(),
            check: stringify!($check),
        }
    };
}

/// Derive the checks of one type.
///
/// ```ignore
/// check!(bounded, Queue, lib => {
///     pub struct Channel { /* endpoints from lib::channel */ }
///     impl Subject<Queue> for Channel { /* ... */ }
/// } as Channel);
/// ```
///
/// `lib` stands for `ritsu`. Another crate names its three builds, in this order:
///
/// ```ignore
/// check!(scope, Scope, lib = [my_core, my_core_loom, my_core_shuttle] => { /* ... */ } as Real);
/// ```
///
/// The body is compiled three times, because Loom
/// and Shuttle need a build of the crate with their own primitives. The module
/// `bounded` then holds the tests `sequences`, `threads`, `loom` and `shuttle`.
#[macro_export]
macro_rules! check {
    ($name:ident, $spec:ty, $lib:ident => $($rest:tt)*) => {
        $crate::check!($name, $spec, $lib = [ritsu, ritsu_loom, ritsu_shuttle] => $($rest)*);
    };
    ($name:ident, $spec:ty, $lib:ident = [$standard:ident, $loom:ident, $shuttle:ident] =>
        { $($body:item)* } as $subject:ident $(, $effort:expr)?) => {
        mod $name {
            #[allow(unused_imports)]
            use super::*;
            $crate::check!(@build standard, $standard, $lib, $($body)*);
            #[cfg(not(miri))]
            $crate::check!(@build under_loom, $loom, $lib, $($body)*);
            #[cfg(not(miri))]
            $crate::check!(@build under_shuttle, $shuttle, $lib, $($body)*);
            $crate::check!(@test sequences, $spec, standard::$subject $(, $effort)?);
            $crate::check!(@test threads, $spec, standard::$subject $(, $effort)?);
            #[cfg(not(miri))]
            $crate::check!(@test loom, $spec, under_loom::$subject $(, $effort)?);
            #[cfg(not(miri))]
            $crate::check!(@test shuttle, $spec, under_shuttle::$subject $(, $effort)?);
        }
    };
    (@build $module:ident, $crate_name:ident, $lib:ident, $($body:item)*) => {
        mod $module {
            #[allow(unused_imports)]
            use super::super::*;
            use ::$crate_name as $lib;
            $($body)*
        }
    };
    (@test $check:ident, $spec:ty, $subject:path) => {
        $crate::check!(@test $check, $spec, $subject, $crate::Effort::PUSH);
    };
    (@test $check:ident, $spec:ty, $subject:path, $effort:expr) => {
        #[test]
        fn $check() {
            let site = $crate::site!($check);
            $crate::$check::<$spec, $subject>(site, $effort);
        }
    };
}
