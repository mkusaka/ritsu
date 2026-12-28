//! What happened so far, for the progress line, the search of a hang and the limit of memory.
use std::{
    fmt::Write,
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// The kinds of work. Each has a count of what began and of what ended.
pub const KINDS: [&str; 10] = [
    "https",
    "websocket",
    "rude",
    "timers",
    "jobs",
    "scopes",
    "children",
    "long_turn",
    "blocked",
    "settle",
];

/// A round takes about a second, and up to a few on a busy machine.
const HANG: Duration = Duration::from_secs(60);

/// **Fixed before the first long run.** After the warm-up, a sixth of the time but at least 10
/// seconds, resident memory may grow by this much and no more, however long the run is.
pub const GROWTH_KIB: u64 = 16 * 1024;

#[derive(Default)]
pub struct Watch {
    began: [AtomicU64; KINDS.len()],
    ended: [AtomicU64; KINDS.len()],
    pub rounds: AtomicU64,
    /// The latest timer so far, in microseconds, outside of rounds that block all workers.
    pub late: AtomicU64,
}

/// One piece of work. It counts as ended when this is dropped.
pub struct Work(Arc<Watch>, usize);
impl Drop for Work {
    fn drop(&mut self) {
        self.0.ended[self.1].fetch_add(1, Relaxed);
    }
}

impl Watch {
    pub fn begin(self: &Arc<Self>, kind: &str) -> Work {
        let kind = KINDS.iter().position(|name| *name == kind).unwrap();
        self.began[kind].fetch_add(1, Relaxed);
        Work(self.clone(), kind)
    }

    pub fn done(&self) -> String {
        let mut text = String::new();
        for (name, count) in KINDS.iter().zip(&self.ended) {
            let _ = write!(text, " {name}={}", count.load(Relaxed));
        }
        text
    }

    fn unfinished(&self) -> String {
        let mut text = String::new();
        for (kind, name) in KINDS.iter().enumerate() {
            let ended = self.ended[kind].load(Relaxed);
            let open = self.began[kind].load(Relaxed).saturating_sub(ended);
            if open > 0 {
                let _ = write!(text, " {name}={open}");
            }
        }
        text
    }

    /// End the process if no round ends for a long time. `report` asks the runtime.
    pub fn guard(self: &Arc<Self>, report: impl Fn() -> String + Send + 'static) {
        let watch = self.clone();
        thread::spawn(move || {
            let mut last = (watch.rounds.load(Relaxed), Instant::now());
            loop {
                thread::sleep(Duration::from_secs(1));
                let rounds = watch.rounds.load(Relaxed);
                if rounds != last.0 {
                    last = (rounds, Instant::now());
                } else if last.1.elapsed() > HANG {
                    println!("HANG: round {rounds} has not ended for {HANG:?}");
                    println!("work that began and did not end:{}", watch.unfinished());
                    println!("{}", report());
                    std::process::exit(2);
                }
            }
        });
    }
}

/// Resident memory. None where nobody says.
pub fn resident_kib() -> Option<u64> {
    if let Ok(text) = std::fs::read_to_string("/proc/self/smaps_rollup") {
        let line = text.lines().find_map(|line| line.strip_prefix("Rss:"))?;
        return line.split_whitespace().next()?.parse().ok();
    }
    let id = std::process::id().to_string();
    let output = Command::new("ps").args(["-o", "rss=", "-p", &id]).output();
    String::from_utf8(output.ok()?.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Open descriptors of this process.
pub fn descriptors() -> usize {
    std::fs::read_dir("/dev/fd").map_or(0, Iterator::count)
}
