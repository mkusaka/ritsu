//! Track allocation identity across threads; attribution is explicit at each entry/poll.
use super::{enforce, Level, Metric, Verdict};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    backtrace::Backtrace,
    cell::Cell,
    collections::HashMap,
    future::{poll_fn, Future},
    pin::pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex, OnceLock,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub calls: usize,
    pub bytes: usize,
    pub live: usize,
    pub peak: usize,
}

impl Limits {
    pub const NONE: Self = Self {
        calls: usize::MAX,
        bytes: usize::MAX,
        live: usize::MAX,
        peak: usize::MAX,
    };
    pub const NO_ALLOC: Self = Self {
        calls: 0,
        ..Self::NONE
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub allocations: usize,
    pub reallocations: usize,
    pub bytes: usize,
    pub live: usize,
    pub blocks: usize,
    pub peak: usize,
}

impl Counts {
    pub fn calls(self) -> usize {
        self.allocations.saturating_add(self.reallocations)
    }
}

#[derive(Clone, Copy)]
struct Context {
    id: usize,
    label: &'static str,
    muted: bool,
}

thread_local! {
    static CURRENT: Cell<Context> = const { Cell::new(Context { id: 0, label: "task", muted: false }) };
}

struct Restore(Context);
impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

#[derive(Clone, Debug)]
pub struct Site {
    pub bytes: usize,
    pub realloc: bool,
    stack: Arc<OnceLock<Backtrace>>,
}

impl Site {
    pub fn stack(&self) -> Option<&Backtrace> {
        self.stack.get()
    }

    fn capture(self) {
        muted(|_| {
            let stack = if cfg!(miri) {
                Backtrace::disabled()
            } else {
                Backtrace::force_capture()
            };
            self.stack.set(stack).ok()
        });
    }
}

struct Block {
    id: usize,
    bytes: usize,
    label: &'static str,
    site: Option<Site>,
}

struct Run {
    counts: Counts,
    limits: Limits,
    witnesses: [Option<Site>; 3],
    sites: Vec<Site>,
    site_limit: usize,
    overflow: bool,
}

#[derive(Default)]
struct Ledger {
    process: usize,
    runs: HashMap<usize, Run>,
    blocks: HashMap<usize, Block>,
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);
static NEXT: AtomicUsize = AtomicUsize::new(1);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static PROCESS: AtomicBool = AtomicBool::new(false);

fn muted<T>(f: impl FnOnce(Context) -> T) -> Option<T> {
    CURRENT
        .try_with(|current| {
            let context = current.get();
            if context.muted {
                return None;
            }
            let _restore = Restore(current.replace(Context {
                muted: true,
                ..context
            }));
            Some(f(context))
        })
        .ok()
        .flatten()
}

fn ledger<T>(f: impl FnOnce(&mut Ledger, Context) -> T) -> Option<T> {
    muted(|context| {
        let mut ledger = LEDGER.lock().unwrap_or_else(|error| error.into_inner());
        f(ledger.get_or_insert_with(Ledger::default), context)
    })
}

impl Ledger {
    fn stop_process(&mut self, id: usize) {
        if self.process == id {
            self.process = 0;
            PROCESS.store(false, Relaxed);
        }
    }

    fn remove(&mut self, ptr: usize) -> Option<Block> {
        let block = self.blocks.remove(&ptr)?;
        if let Some(run) = self.runs.get_mut(&block.id) {
            run.counts.live -= block.bytes;
            run.counts.blocks -= 1;
        }
        Some(block)
    }

    fn add(
        &mut self,
        ptr: usize,
        bytes: usize,
        old: Option<Block>,
        realloc: bool,
        context: Context,
    ) -> Option<Site> {
        let (id, label) = match old {
            Some(block) if context.id == 0 || block.id == context.id => (block.id, block.label),
            _ if context.id != 0 => (context.id, context.label),
            _ if context.label != "peer" => (self.process, context.label),
            _ => return None,
        };
        let run = self.runs.get_mut(&id)?;
        let c = &mut run.counts;
        let seen = if realloc {
            &mut c.reallocations
        } else {
            &mut c.allocations
        };
        *seen = seen.saturating_add(1);
        c.bytes = c.bytes.saturating_add(bytes);
        c.live += bytes;
        c.blocks += 1;
        c.peak = c.peak.max(c.live);
        let crossings = [
            c.calls() > run.limits.calls,
            c.bytes > run.limits.bytes,
            c.peak > run.limits.peak,
        ];
        let capture = crossings
            .iter()
            .zip(&run.witnesses)
            .any(|(over, site)| *over && site.is_none());
        let collect = run.sites.len() < run.site_limit;
        run.overflow |= c.bytes == usize::MAX || c.calls() == usize::MAX;
        let site = (capture || collect || run.limits.live != usize::MAX).then(|| Site {
            bytes,
            realloc,
            stack: Arc::new(OnceLock::new()),
        });
        for (over, witness) in crossings.into_iter().zip(&mut run.witnesses) {
            if over && witness.is_none() {
                witness.clone_from(&site);
            }
        }
        if collect {
            run.sites.extend(site.clone());
        }
        self.blocks.insert(
            ptr,
            Block {
                id,
                bytes,
                label,
                site: site.clone(),
            },
        );
        site
    }
}

pub struct Allocator;

// SAFETY: all allocator operations forward the caller's pointer, layout and size to System.
// The ledger uses addresses as keys only. Internal allocations are suppressed recursively.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies a valid layout and owns the result.
        let ptr = unsafe { System.alloc(layout) };
        record_alloc(ptr, layout.size());
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the original valid layout goes to System unchanged.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        record_alloc(ptr, layout.size());
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ACTIVE.load(Relaxed) != 0 {
            ledger(|log, _| drop(log.remove(ptr.addr())));
        }
        // SAFETY: the caller supplies the original System pointer and layout.
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ACTIVE.load(Relaxed) != 0 {
            // Keep the lock across realloc: another thread can immediately reuse the old address.
            if let Some((new, site)) = ledger(|log, context| {
                // SAFETY: preserve System's pointer, original layout and new size contract.
                let new = unsafe { System.realloc(ptr, layout, size) };
                let site = (!new.is_null())
                    .then(|| {
                        let old = log.remove(ptr.addr());
                        log.add(new.addr(), size, old, true, context)
                    })
                    .flatten();
                (new, site)
            }) {
                if let Some(site) = site {
                    site.capture();
                }
                return new;
            }
        }
        // SAFETY: same caller contract as the tracked path; no accounting is required here.
        unsafe { System.realloc(ptr, layout, size) }
    }
}

fn record_alloc(ptr: *mut u8, bytes: usize) {
    if !INSTALLED.load(Relaxed) {
        INSTALLED.store(true, Relaxed);
    }
    if ACTIVE.load(Relaxed) != 0
        && !ptr.is_null()
        && (PROCESS.load(Relaxed)
            || CURRENT
                .try_with(|c| c.get().id != 0 && !c.get().muted)
                .unwrap_or(false))
    {
        if let Some(site) =
            ledger(|log, context| log.add(ptr.addr(), bytes, None, false, context)).flatten()
        {
            // The unwinder can take locks of its own; do not hold the ledger while walking.
            site.capture();
        }
    }
}

pub struct Scope {
    id: usize,
    entered: AtomicBool,
}

impl Scope {
    pub fn new() -> Self {
        Self::checked(Limits::NONE)
    }

    pub fn checked(limits: Limits) -> Self {
        Self::start(limits, 0, false)
    }

    /// Keep at most `sites` chronological stacks; totals are not capped.
    pub fn trace(sites: usize) -> Self {
        Self::start(Limits::NONE, sites, false)
    }

    /// A dedicated, quiet process may label all allocations except the blocking peer's.
    pub fn process(sites: usize) -> Self {
        Self::start(Limits::NONE, sites, true)
    }

    pub fn stop_process(&self) {
        ledger(|log, _| log.stop_process(self.id));
    }

    fn start(limits: Limits, site_limit: usize, process: bool) -> Self {
        let id = NEXT.fetch_add(1, Relaxed);
        assert_ne!(id, 0, "memory scope IDs exhausted");
        let free = ledger(|log, _| {
            if process && log.process != 0 {
                return false;
            }
            if process {
                log.process = id;
                PROCESS.store(true, Relaxed);
            }
            log.runs.insert(
                id,
                Run {
                    counts: Counts::default(),
                    limits,
                    witnesses: [None, None, None],
                    sites: Vec::new(),
                    site_limit,
                    overflow: false,
                },
            );
            true
        });
        assert_eq!(free, Some(true), "cannot open a memory census here");
        ACTIVE.fetch_add(1, Relaxed);
        Self {
            id,
            entered: AtomicBool::new(process),
        }
    }

    pub fn enter<T>(&self, f: impl FnOnce() -> T) -> T {
        self.entered.store(true, Relaxed);
        let _restore = CURRENT.with(|current| {
            Restore(current.replace(Context {
                id: self.id,
                ..current.get()
            }))
        });
        f()
    }

    pub async fn poll<F: Future>(&self, future: F) -> F::Output {
        let mut future = pin!(future);
        poll_fn(|cx| self.enter(|| future.as_mut().poll(cx))).await
    }

    pub fn counts(&self) -> Counts {
        assert!(INSTALLED.load(Relaxed), "install the memory allocator");
        ledger(|log, _| log.runs[&self.id].counts).unwrap()
    }

    pub fn sites(&self) -> (Vec<Site>, bool) {
        ledger(|log, _| {
            let run = &log.runs[&self.id];
            (run.sites.clone(), run.sites.len() < run.counts.calls())
        })
        .unwrap()
    }

    pub fn census(&self) -> (Counts, Vec<(&'static str, usize)>) {
        ledger(|log, _| {
            let blocks = log
                .blocks
                .values()
                .filter(|b| b.id == self.id)
                .map(|b| (b.label, b.bytes))
                .collect();
            (log.runs[&self.id].counts, blocks)
        })
        .unwrap()
    }

    #[track_caller]
    pub fn check(&self, name: &str, level: Level) -> Verdict {
        let (verdict, failures) = self.verdict();
        enforce(name, level, verdict, |out| {
            use std::fmt::Write;
            for (metric, site) in failures {
                let _ = write!(out, "\n{metric}");
                if let Some(site) = site {
                    let _ = write!(
                        out,
                        "\nallocation: {} bytes, realloc={}",
                        site.bytes, site.realloc
                    );
                    if let Some(stack) = site.stack() {
                        let _ = write!(out, "\n{stack}");
                    }
                }
            }
        });
        verdict
    }

    fn verdict(&self) -> (Verdict, Vec<(Metric, Option<Site>)>) {
        let failures = ledger(|log, _| {
            let run = &log.runs[&self.id];
            if run.overflow || !INSTALLED.load(Relaxed) {
                return None;
            }
            let c = run.counts;
            let l = run.limits;
            [
                ("allocation calls", c.calls(), l.calls),
                ("requested bytes", c.bytes, l.bytes),
                ("peak bytes", c.peak, l.peak),
                ("live bytes", c.live, l.live),
            ]
            .into_iter()
            .enumerate()
            .filter(|(_, (_, observed, limit))| observed > limit)
            .map(|(i, (unit, observed, limit))| {
                let site = if i == 3 {
                    log.blocks
                        .values()
                        .filter(|block| block.id == self.id)
                        .max_by_key(|block| block.bytes)
                        .and_then(|block| block.site.clone())
                } else {
                    run.witnesses[i].clone()
                };
                (
                    Metric {
                        unit,
                        observed,
                        limit,
                    },
                    site,
                )
            })
            .collect::<Vec<_>>()
            .into()
        })
        .flatten();
        match failures {
            _ if !self.entered.load(Relaxed) => (Verdict::NotFound, Vec::new()),
            None => (Verdict::Inconclusive, Vec::new()),
            Some(f) => (
                if f.is_empty() {
                    Verdict::Pass
                } else {
                    Verdict::Over
                },
                f,
            ),
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ledger(|log, _| {
            log.stop_process(self.id);
            log.blocks.retain(|_, block| block.id != self.id);
            log.runs.remove(&self.id);
        });
        ACTIVE.fetch_sub(1, Relaxed);
    }
}

pub fn owner(label: &'static str) {
    CURRENT.with(|current| {
        current.set(Context {
            label,
            ..current.get()
        })
    });
}

#[track_caller]
pub fn heap<T>(name: &str, level: Level, limits: Limits, f: impl FnOnce() -> T) -> (T, Verdict) {
    let scope = Scope::checked(limits);
    let value = scope.enter(f);
    (value, scope.check(name, level))
}

pub fn count<T>(f: impl FnOnce() -> T) -> (T, Counts) {
    let scope = Scope::new();
    let value = scope.enter(f);
    (value, scope.counts())
}
