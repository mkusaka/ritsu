//! Experimental local task dumps and Chrome trace flight recorder. Start before spawning.
use std::{
    cell::Cell,
    collections::VecDeque,
    fmt,
    io::{self, Write},
    marker::PhantomData,
    panic,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const TASKS: usize = 4096;
const LANES: usize = 129; // Lane zero is shared by non-workers and overflow workers.
const EVENTS: usize = 1024;
const BLOCKED: Duration = Duration::from_millis(20);
const WAITS: usize = 4;

static RECORDER: OnceLock<Recorder> = OnceLock::new();
static AUTOMATIC: AtomicBool = AtomicBool::new(false);

struct Recorder {
    start: Instant,
    tasks: Box<[Mutex<Option<Live>>]>,
    free: Mutex<Free>,
    lanes: Box<[OnceLock<Lane>]>,
    overflow_workers: AtomicUsize,
}

struct Free {
    slots: Vec<usize>,
    last: u64,
    untracked: u64,
}

struct Lane {
    ring: Mutex<Ring>,
    #[cfg(target_os = "linux")]
    tid: Option<u32>,
}

#[derive(Default)]
struct Ring {
    events: VecDeque<Entry>,
    overwritten: u64,
}

#[derive(Clone, Copy)]
struct Entry {
    us: u64,
    name: &'static str,
    task: u64,
    source: u64,
    detail: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Timer(Instant),
    #[cfg(feature = "test-clock")]
    TestTimer(Duration),
    Io,
    Readable,
    Writable,
    Lock {
        acquired_by: u64,
    },
    Channel,
    Join {
        task: u64,
    },
}

#[derive(Clone, Copy)]
struct Hints {
    waits: [Option<Wait>; WAITS],
    truncated: bool,
}

impl Hints {
    const NONE: Self = Self {
        waits: [None; WAITS],
        truncated: false,
    };

    fn add(&mut self, wait: Wait) {
        for slot in &mut self.waits {
            if *slot == Some(wait) {
                return;
            }
            if slot.is_none() {
                *slot = Some(wait);
                return;
            }
        }
        self.truncated = true;
    }
}

#[derive(Clone, Copy)]
pub enum Event {
    Park,
    Timer,
    Readiness,
    Join,
    Channel,
    Lock,
    Wake,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Self::Park => "park",
            Self::Timer => "timer",
            Self::Readiness => "readiness",
            Self::Join => "join",
            Self::Channel => "channel",
            Self::Lock => "lock",
            Self::Wake => "wake",
        }
    }
}

#[derive(Clone, Copy)]
struct Source {
    task: u64,
    lane: usize,
    kind: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Queued,
    Polling,
    Waiting,
}

#[derive(Clone, Copy)]
struct Live {
    id: u64,
    at: &'static std::panic::Location<'static>,
    state: State,
    lane: usize,
    last: Option<Instant>,
    polls: u64,
    wakes: u64,
    by: Option<Source>,
    hints: Hints,
}

#[derive(Clone, Copy)]
struct Current {
    task: u64,
    hints: Hints,
}

thread_local! {
    static LANE: Cell<usize> = const { Cell::new(0) };
    static CURRENT: Cell<Current> = const { Cell::new(Current { task: 0, hints: Hints::NONE }) };
    static SOURCE: Cell<(Event, u64)> = const { Cell::new((Event::Wake, 0)) };
}

/// Start recording for the process, once. Does not create a thread.
pub fn start() {
    RECORDER.get_or_init(|| Recorder {
        start: Instant::now(),
        tasks: (0..TASKS).map(|_| Mutex::new(None)).collect(),
        free: Mutex::new(Free {
            slots: (0..TASKS).rev().collect(),
            last: 0,
            untracked: 0,
        }),
        lanes: (0..LANES).map(|_| OnceLock::new()).collect(),
        overflow_workers: AtomicUsize::new(0),
    });
}

/// Give a worker its own ring. The owner must call this before user code.
pub fn worker() {
    let Some(rec) = RECORDER.get() else { return };
    let mut chosen = 0;
    for (lane, slot) in rec.lanes.iter().enumerate().skip(1) {
        if slot.get().is_none() && slot.set(Lane::new()).is_ok() {
            chosen = lane;
            break;
        }
    }
    if chosen == 0 {
        rec.overflow_workers.fetch_add(1, Relaxed);
    }
    LANE.set(chosen);
}

impl Lane {
    fn new() -> Self {
        Self {
            ring: Mutex::default(),
            #[cfg(target_os = "linux")]
            tid: std::fs::read_link("/proc/thread-self")
                .ok()
                .and_then(|p| p.file_name()?.to_str()?.parse().ok()),
        }
    }
}

fn lane() -> usize {
    LANE.try_with(Cell::get).unwrap_or(0)
}

/// The active task's opaque identity, or zero outside a tracked poll.
pub fn current_task() -> u64 {
    CURRENT.try_with(|p| p.get().task).unwrap_or(0)
}

/// Register a known wait in this poll. Hints are observations, not scheduler inputs.
pub fn waiting(wait: Wait) {
    let _ = CURRENT.try_with(|p| {
        let mut current = p.get();
        if current.task != 0 {
            current.hints.add(wait);
            p.set(current);
        }
    });
}

pub(crate) async fn observe_wait<F: std::future::Future>(wait: Wait, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| {
        let result = future.as_mut().poll(cx);
        if result.is_pending() {
            waiting(wait);
        }
        result
    })
    .await
}

/// Attribute synchronous waker delivery to a known event. The value is an opaque task ID.
pub fn from(kind: Event, task: u64) -> impl Drop {
    struct Reset(Option<(Event, u64)>, PhantomData<Rc<()>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            if let Some(old) = self.0 {
                let _ = SOURCE.try_with(|p| p.set(old));
            }
        }
    }
    Reset(
        RECORDER
            .get()
            .and_then(|_| SOURCE.try_with(|p| p.replace((kind, task))).ok()),
        PhantomData,
    )
}

/// Append a fixed scheduler event to the current worker's ring.
pub fn event(event: Event) {
    if let Some(rec) = RECORDER.get() {
        rec.event(Instant::now(), lane(), event.name(), current_task(), 0, "");
    }
}

impl Recorder {
    fn event(
        &self,
        now: Instant,
        lane: usize,
        name: &'static str,
        task: u64,
        source: u64,
        detail: &'static str,
    ) {
        let slot = self.lanes[lane].get_or_init(Lane::new);
        let mut ring = slot.ring.lock().unwrap();
        if ring.events.is_empty() {
            ring.events.reserve_exact(EVENTS);
        }
        if ring.events.len() == EVENTS {
            ring.events.pop_front();
            ring.overwritten = ring.overwritten.saturating_add(1);
        }
        ring.events.push_back(Entry {
            us: micros(now.saturating_duration_since(self.start)),
            name,
            task,
            source,
            detail,
        });
    }
}

// A handle or leaked waker keeps only a key. Slots are recycled on retirement, not on last wake.
#[derive(Default)]
pub struct Task(Option<Key>);
#[derive(Clone, Copy)]
struct Key {
    slot: usize,
    id: u64,
    rec: &'static Recorder,
}

impl Task {
    #[track_caller]
    pub fn spawn() -> Self {
        let Some(rec) = RECORDER.get() else {
            return Self(None);
        };
        let mut free = rec.free.lock().unwrap();
        let (Some(id), Some(&slot)) = (free.last.checked_add(1), free.slots.last()) else {
            free.untracked = free.untracked.saturating_add(1);
            return Self(None);
        };
        free.slots.pop();
        free.last = id;
        drop(free);
        let lane = lane();
        *rec.tasks[slot].lock().unwrap() = Some(Live {
            id,
            at: std::panic::Location::caller(),
            state: State::Queued,
            lane,
            last: None,
            polls: 0,
            wakes: 0,
            by: None,
            hints: Hints::NONE,
        });
        rec.event(Instant::now(), lane, "spawn", id, current_task(), "");
        Self(Some(Key { slot, id, rec }))
    }

    pub fn id(&self) -> u64 {
        self.0.map_or(0, |key| key.id)
    }

    /// Observe a wake without holding any observer lock during delivery to the scheduler.
    pub fn wake(&self, transition: impl FnOnce() -> bool) -> bool {
        let Some(key) = self.0 else {
            return transition();
        };
        let mut slot = key.rec.tasks[key.slot].lock().unwrap();
        let queue = transition();
        if let Some(task) = key.live(&mut slot) {
            let (kind, source) = SOURCE.try_with(Cell::get).unwrap_or((Event::Wake, 0));
            let kind = kind.name();
            let task_id = if source == 0 { current_task() } else { source };
            let lane = lane();
            task.wakes = task.wakes.saturating_add(1);
            task.by = Some(Source {
                task: task_id,
                lane,
                kind,
            });
            if queue {
                task.state = State::Queued;
            }
            drop(slot);
            key.rec
                .event(Instant::now(), lane, "wake", key.id, task_id, kind);
        }
        queue
    }

    pub fn poll(&self) -> Turn {
        let Some(key) = self.0 else {
            return Turn {
                active: None,
                not_send: PhantomData,
            };
        };
        let now = Instant::now();
        let lane = lane();
        {
            let mut slot = key.rec.tasks[key.slot].lock().unwrap();
            if let Some(task) = key.live(&mut slot) {
                task.last = Some(now);
                task.state = State::Polling;
                task.lane = lane;
                task.polls = task.polls.saturating_add(1);
                task.hints = Hints::NONE;
            }
        }
        key.rec.event(now, lane, "poll start", key.id, 0, "");
        let previous = CURRENT.replace(Current {
            task: key.id,
            hints: Hints::NONE,
        });
        let source = SOURCE.replace((Event::Wake, 0));
        Turn {
            active: Some((key, previous, source)),
            not_send: PhantomData,
        }
    }

    pub fn retire_on_drop(&self) -> impl Drop + '_ {
        struct Retire<'a>(&'a Task);
        impl Drop for Retire<'_> {
            fn drop(&mut self) {
                self.0.retire();
            }
        }
        Retire(self)
    }

    pub fn retire(&self) {
        if let Some(key) = self.0 {
            let mut slot = key.rec.tasks[key.slot].lock().unwrap();
            if key.live(&mut slot).is_some() {
                *slot = None;
                drop(slot);
                key.rec.free.lock().unwrap().slots.push(key.slot);
            }
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.retire();
    }
}

impl Key {
    fn live<'a>(&self, slot: &'a mut Option<Live>) -> Option<&'a mut Live> {
        slot.as_mut().filter(|task| task.id == self.id)
    }
}

pub struct Turn {
    active: Option<(Key, Current, (Event, u64))>,
    not_send: PhantomData<Rc<()>>,
}

impl Turn {
    /// `pause` may only release the poll permit; it must not run callbacks.
    pub fn pending(mut self, pause: impl FnOnce() -> bool) -> bool {
        self.end("pending", pause)
    }

    pub fn ready(mut self) {
        self.end("ready", || false);
    }

    pub fn panicked(mut self) {
        self.end("panicked", || false);
    }

    fn end(&mut self, outcome: &'static str, pause: impl FnOnce() -> bool) -> bool {
        let Some((key, previous, source)) = self.active.take() else {
            return pause();
        };
        let hints = CURRENT.replace(previous).hints;
        SOURCE.set(source);
        let now = Instant::now();
        let mut slot = key.rec.tasks[key.slot].lock().unwrap();
        let detail = key
            .live(&mut slot)
            .and_then(|task| task.last)
            .is_some_and(|last| now.saturating_duration_since(last) >= BLOCKED);
        // Emit before releasing the permit: a new poll on a peer may immediately follow.
        key.rec.event(
            now,
            lane(),
            "poll end",
            key.id,
            0,
            if detail { "slow" } else { outcome },
        );
        let queue = pause();
        if let Some(task) = key.live(&mut slot) {
            task.state = if queue { State::Queued } else { State::Waiting };
            task.hints = hints;
        }
        queue
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.end("unwound", || false);
    }
}

fn micros(d: Duration) -> u64 {
    d.as_micros().try_into().unwrap_or(u64::MAX)
}

/// A non-atomic snapshot of live tasks. A stale/unlisted slot cannot name a later task.
pub fn dump() -> Dump {
    Dump::read(false)
}

pub struct Dump {
    now: Instant,
    live: Vec<Live>,
    untracked: u64,
    skipped_slots: usize,
    overflow_workers: usize,
    stacks: Vec<(usize, Vec<String>)>,
}

impl Dump {
    fn read(best_effort: bool) -> Self {
        let mut dump = Self {
            now: Instant::now(),
            live: Vec::new(),
            untracked: 0,
            skipped_slots: 0,
            overflow_workers: 0,
            stacks: Vec::new(),
        };
        if let Some(rec) = RECORDER.get() {
            dump.overflow_workers = rec.overflow_workers.load(Relaxed);
            for slot in &rec.tasks {
                let read = if best_effort {
                    slot.try_lock().ok()
                } else {
                    slot.lock().ok()
                };
                match read.as_deref() {
                    Some(Some(task)) => dump.live.push(*task),
                    Some(None) => {}
                    None => dump.skipped_slots += 1,
                }
            }
            dump.live.sort_unstable_by_key(|task| task.id);
            if let Ok(free) = rec.free.try_lock() {
                dump.untracked = free.untracked;
            }
            for task in &dump.live {
                if dump.state(task) == "blocked_poll"
                    && !dump.stacks.iter().any(|(lane, _)| *lane == task.lane)
                {
                    dump.stacks.push((task.lane, stack(rec, task.lane)));
                }
            }
        }
        dump
    }

    fn age(&self, task: &Live) -> Option<Duration> {
        task.last
            .map(|last| self.now.saturating_duration_since(last))
    }

    fn state(&self, task: &Live) -> &'static str {
        match task.state {
            State::Queued => "queued",
            State::Waiting => "waiting",
            State::Polling if self.age(task).is_some_and(|age| age >= BLOCKED) => "blocked_poll",
            State::Polling => "polling",
        }
    }

    fn frames(&self, task: &Live) -> &[String] {
        self.stacks
            .iter()
            .find(|(lane, _)| *lane == task.lane && self.state(task) == "blocked_poll")
            .map_or(&[], |(_, frames)| frames)
    }

    pub fn write_json(&self, mut out: impl Write) -> io::Result<()> {
        write!(
            out,
            "{{\"untracked_spawns\":{},\"skipped_slots\":{},\"overflow_workers\":{},\"tasks\":[",
            self.untracked, self.skipped_slots, self.overflow_workers
        )?;
        for (i, task) in self.live.iter().enumerate() {
            if i != 0 {
                write!(out, ",")?;
            }
            write!(out, "{{\"id\":{},\"file\":", task.id)?;
            json_string(&mut out, file(task.at))?;
            write!(out, ",\"line\":{},\"state\":\"{}\",\"worker\":{},\"last_poll_us\":{},\"polls\":{},\"wakes\":{},\"last_wake\":", task.at.line(), self.state(task), task.lane, nullable(self.age(task).map(micros)), task.polls, task.wakes)?;
            if let Some(by) = task.by {
                write!(out, "{{\"kind\":")?;
                json_string(&mut out, by.kind)?;
                write!(
                    out,
                    ",\"task\":{},\"worker\":{}}}",
                    nullable((by.task != 0).then_some(by.task)),
                    by.lane
                )?;
            } else {
                write!(out, "null")?;
            }
            write!(
                out,
                ",\"waits_truncated\":{},\"waits\":[",
                task.hints.truncated
            )?;
            for (i, wait) in task.hints.waits.iter().flatten().enumerate() {
                if i != 0 {
                    write!(out, ",")?;
                }
                let (kind, detail, value) = describe_wait(*wait, self.now);
                write!(out, "{{\"kind\":\"{kind}\"")?;
                if let Some(value) = value {
                    write!(out, ",\"{detail}\":{value}")?;
                }
                write!(out, "}}")?;
            }
            write!(out, "],\"kernel_stack\":[")?;
            for (i, frame) in self.frames(task).iter().enumerate() {
                if i != 0 {
                    write!(out, ",")?;
                }
                json_string(&mut out, frame)?;
            }
            write!(out, "]}}")?;
        }
        writeln!(out, "]}}")
    }
}

impl fmt::Display for Dump {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Ritsu: {} live tasks, {} untracked spawns, {} skipped slots, {} workers sharing overflow",
            self.live.len(), self.untracked, self.skipped_slots, self.overflow_workers
        )?;
        for task in &self.live {
            write!(
                f,
                "task {} {}:{} {} worker={} polls={} wakes={}",
                task.id,
                file(task.at).escape_debug(),
                task.at.line(),
                self.state(task),
                task.lane,
                task.polls,
                task.wakes
            )?;
            if let Some(age) = self.age(task) {
                write!(f, " last_poll_us={}", micros(age))?;
            }
            if let Some(by) = task.by {
                write!(
                    f,
                    " last_wake={} worker={} task={}",
                    by.kind,
                    by.lane,
                    if by.task == 0 {
                        "unknown".to_owned()
                    } else {
                        by.task.to_string()
                    }
                )?;
            }
            for wait in task.hints.waits.iter().flatten() {
                let (kind, key, value) = describe_wait(*wait, self.now);
                write!(f, " wait={kind}")?;
                if let Some(value) = value {
                    write!(f, "({key}={value})")?;
                }
            }
            if task.state == State::Waiting && task.hints.waits[0].is_none() {
                write!(f, " wait=unknown")?;
            }
            if task.hints.truncated {
                write!(f, " waits_truncated")?;
            }
            if self.state(task) == "blocked_poll" {
                let frames = self.frames(task);
                if frames.is_empty() {
                    write!(f, " kernel_stack=unavailable")?;
                } else {
                    write!(f, " kernel_stack={}", frames.join(";"))?;
                }
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

fn file(at: &panic::Location<'static>) -> &'static str {
    at.file().rsplit(['/', '\\']).next().unwrap_or("?")
}

fn describe_wait(wait: Wait, now: Instant) -> (&'static str, &'static str, Option<u64>) {
    match wait {
        Wait::Timer(due) => (
            "timer",
            "remaining_us",
            Some(micros(due.saturating_duration_since(now))),
        ),
        #[cfg(feature = "test-clock")]
        Wait::TestTimer(remaining) => (
            "test_timer",
            "remaining_us_at_poll",
            Some(micros(remaining)),
        ),
        Wait::Io => ("io_readiness", "", None),
        Wait::Readable => ("io_read", "", None),
        Wait::Writable => ("io_write", "", None),
        Wait::Lock { acquired_by } => (
            "lock",
            "acquired_by",
            (acquired_by != 0).then_some(acquired_by),
        ),
        Wait::Channel => ("channel", "", None),
        Wait::Join { task } => ("join", "task", (task != 0).then_some(task)),
    }
}

fn nullable(value: Option<u64>) -> impl fmt::Display {
    struct Maybe(Option<u64>);
    impl fmt::Display for Maybe {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {
                Some(value) => value.fmt(f),
                None => f.write_str("null"),
            }
        }
    }
    Maybe(value)
}

fn json_string(out: &mut impl Write, s: &str) -> io::Result<()> {
    write!(out, "\"")?;
    for c in s.chars() {
        match c {
            '\\' | '"' => write!(out, "\\{c}")?,
            c if c.is_control() => write!(out, "\\u{:04x}", u32::from(c))?,
            c => write!(out, "{c}")?,
        }
    }
    write!(out, "\"")
}

// shortcut: Linux kernel symbols only; add a reviewed safe native sampler for user frames.
fn stack(_rec: &Recorder, _lane: usize) -> Vec<String> {
    #[cfg(target_os = "linux")]
    if let Some(tid) = (_lane != 0).then(|| _rec.lanes[_lane].get()?.tid).flatten() {
        use std::io::Read as _;
        let mut text = String::new();
        if std::fs::File::open(format!("/proc/self/task/{tid}/stack"))
            .and_then(|f| f.take(4096).read_to_string(&mut text))
            .is_ok()
        {
            return text
                .lines()
                .take(32)
                .filter_map(|line| {
                    let (_, tail) = line.split_once("] ")?;
                    let (name, _) = tail.split_once("+0x")?;
                    (!name.is_empty()
                        && name.len() <= 96
                        && name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_.$".contains(&c)))
                    .then(|| name.to_owned())
                })
                .collect();
        }
    }
    Vec::new()
}

/// Write a bounded Chrome Trace Event document. Open it locally in Perfetto.
pub fn write_trace(out: impl Write) -> io::Result<()> {
    trace(out, false)
}

fn trace(mut out: impl Write, best_effort: bool) -> io::Result<()> {
    write!(out, "{{\"traceEvents\":[")?;
    let mut comma = "";
    if let Some(rec) = RECORDER.get() {
        for (lane, slot) in rec.lanes.iter().enumerate() {
            let Some(slot) = slot.get() else {
                continue;
            };
            let copy = if best_effort {
                slot.ring.try_lock().ok()
            } else {
                slot.ring.lock().ok()
            }
            .map(|r| (r.events.clone(), r.overwritten));
            let (events, overwritten, skipped) = match copy {
                Some((events, overwritten)) => (events, overwritten, false),
                None => (VecDeque::new(), 0, true),
            };
            write!(out, "{comma}{{\"name\":\"buffer\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":{lane},\"ts\":0,\"args\":{{\"overwritten\":{overwritten},\"skipped\":{skipped}}}}}")?;
            comma = ",";
            for event in events {
                write!(out, ",{{\"name\":")?;
                json_string(&mut out, event.name)?;
                write!(out, ",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\"tid\":{lane},\"ts\":{},\"args\":{{\"task\":{},\"source_task\":{},\"detail\":", event.us, event.task, event.source)?;
                json_string(&mut out, event.detail)?;
                write!(out, "}}}}")?;
            }
        }
    }
    writeln!(out, "]}}")
}

/// Write `request.{txt,json}` and `request.trace.json` in an existing local directory.
/// Files are created without overwriting existing artifacts.
pub fn capture(dir: &Path) -> io::Result<()> {
    capture_kind(dir, "request", false)
}

fn capture_kind(dir: &Path, reason: &str, best_effort: bool) -> io::Result<()> {
    let open = |suffix| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(dir.join(format!("{reason}.{suffix}")))
            .map(io::BufWriter::new)
    };
    let dump = Dump::read(best_effort);
    let mut text = open("txt")?;
    write!(text, "{dump}")?;
    text.flush()?;
    let mut json = open("json")?;
    dump.write_json(&mut json)?;
    json.flush()?;
    let mut events = open("trace.json")?;
    trace(&mut events, best_effort)?;
    events.flush()
}

/// Install one process-wide automatic capture. Drop the guard to disarm the deadline.
/// The panic hook stays active and chains the previous hook, without reading the payload.
pub fn automatic(dir: PathBuf, after: Duration) -> io::Result<impl Drop> {
    if AUTOMATIC.swap(true, Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "automatic capture already installed",
        ));
    }
    start();
    struct Disarm(Option<mpsc::Sender<()>>);
    impl Drop for Disarm {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }
    let (tx, rx) = mpsc::channel();
    let deadline_dir = dir.clone();
    if let Err(error) = thread::Builder::new()
        .name("ritsu-debug".into())
        .spawn(move || {
            if matches!(rx.recv_timeout(after), Err(mpsc::RecvTimeoutError::Timeout))
                && capture_kind(&deadline_dir, "deadline", false).is_err()
            {
                eprintln!("ritsu debug: deadline capture failed");
            }
        })
    {
        AUTOMATIC.store(false, Relaxed);
        return Err(error);
    }
    let previous = panic::take_hook();
    let first = AtomicBool::new(true);
    panic::set_hook(Box::new(move |info| {
        if first.swap(false, Relaxed) && capture_kind(&dir, "panic", true).is_err() {
            eprintln!("ritsu debug: panic capture failed");
        }
        previous(info);
    }));
    Ok(Disarm(Some(tx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycled_slots_and_wrapped_rings_do_not_hide_loss() {
        start();
        let tasks: Vec<_> = (0..TASKS).map(|_| Task::spawn()).collect();
        assert_eq!(dump().live.len(), TASKS);
        assert_eq!(Task::spawn().id(), 0);
        let stale = &tasks[0];
        stale.retire();
        let replacement = Task::spawn();
        assert_eq!(stale.0.unwrap().slot, replacement.0.unwrap().slot);
        stale.wake(|| true);
        stale.retire();
        let turn = replacement.poll();
        for i in 0..=WAITS as u64 {
            waiting(Wait::Join { task: i });
        }
        let _from = from(Event::Channel, tasks[1].id());
        replacement.wake(|| false);
        turn.pending(|| true);
        let dump = dump();
        assert_eq!(dump.untracked, 1);
        let row = dump.live.last().unwrap();
        assert_eq!(row.id, replacement.id());
        assert_eq!((row.polls, row.wakes), (1, 1));
        assert_eq!(row.by.unwrap().task, tasks[1].id());
        assert!(row.hints.truncated);
        assert_eq!(dump.state(row), "queued");
        let mut json = Vec::new();
        dump.write_json(&mut json).unwrap();
        assert!(String::from_utf8(json)
            .unwrap()
            .contains("\"waits_truncated\":true"));
        let rec = RECORDER.get().unwrap();
        let ring = rec.lanes[0].get().unwrap().ring.lock().unwrap();
        assert_eq!(ring.events.len(), EVENTS);
        assert_eq!(ring.overwritten, (TASKS + 4 - EVENTS) as u64);
        assert!(std::mem::size_of::<Entry>() <= 56);
    }
}
