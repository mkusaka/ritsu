//! Optional lock observations. These never decide who may acquire a resource.
use super::{current_task, lane, micros, Hint, Hints, Location, Recorder, CURRENT, RECORDER};
use crate::timeline::Site;
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Mutex, MutexGuard, OnceLock, TryLockError,
    },
    time::Instant,
};

const LIMIT: usize = 4096;
// shortcut: check the first 16 nested holds; revisit only if the omission count matters in practice.
const MAX_ORDER_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Mutex,
    RwLock,
    Semaphore,
}

pub struct Resource {
    id: OnceLock<u64>,
    kind: Kind,
    site: Location,
}

impl Resource {
    #[track_caller]
    pub fn new(kind: Kind) -> Self {
        Self {
            id: OnceLock::new(),
            kind,
            site: std::panic::Location::caller(),
        }
    }

    #[track_caller]
    pub fn acquired(&self) -> Hold {
        Attempt::new(std::panic::Location::caller()).acquired(self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct SitePair {
    kind: Kind,
    created: Site,
    acquired: Site,
}

#[derive(Clone, Copy, Serialize)]
struct Holder {
    task: u64,
    acquired: Site,
}

struct ActiveHold {
    task: u64,
    site: SitePair,
    since: Instant,
    crossed_await: bool,
}

#[derive(Clone, Default, Serialize)]
struct Times {
    total_us: u64,
    longest_us: u64,
}

impl Times {
    fn add(&mut self, us: u64) -> bool {
        self.total_us = self.total_us.saturating_add(us);
        let longest = us > self.longest_us;
        self.longest_us = self.longest_us.max(us);
        longest
    }
}

#[derive(Clone, Default, Serialize)]
struct Stats {
    acquisitions: u64,
    waited: u64,
    wait: Times,
    completed_holds: u64,
    hold: Times,
    holder_at_longest_wait_start: Option<Holder>,
    held_across_await: u64,
    first_await: Option<Site>,
}

#[derive(Default)]
pub(super) struct Application {
    serial: u64,
    omitted: u64,
    rows: BTreeMap<SitePair, Stats>,
    holds: BTreeMap<(u64, u64), ActiveHold>, // (resource, acquisition)
    by_task: BTreeSet<(u64, u64, u64)>,      // (task, resource, acquisition)
    orders: BTreeMap<(u64, u64), (SitePair, SitePair)>,
    inversions: Vec<(SitePair, SitePair, SitePair, SitePair)>,
}

struct Waited {
    since: Instant,
    holder: Option<Holder>,
    task: u64,
}

pub struct Attempt {
    site: Location,
    waited: Option<Waited>,
}

fn enabled() -> Option<(&'static Recorder, &'static Mutex<Application>)> {
    let rec = RECORDER.get()?;
    Some((rec, rec.locks.as_ref()?))
}

fn update_holds(task: u64, change: impl FnOnce(usize) -> usize) {
    let _ = CURRENT.try_with(|slot| {
        let mut current = slot.get();
        if current.task == task {
            current.holds = change(current.holds);
            slot.set(current);
        }
    });
}

impl Attempt {
    pub fn new(site: Location) -> Self {
        Self { site, waited: None }
    }

    pub fn site(&self) -> Location {
        self.site
    }

    /// Only call after an actual queue registration, not a cooperative deferral.
    pub fn pending(&mut self, resource: &Resource) {
        let task = current_task();
        if task == 0 {
            return;
        }
        let Some((rec, app)) = enabled() else { return };
        if let Some(wait) = self.waited.as_ref().filter(|w| w.task == task) {
            self.hint(wait.holder);
            return;
        }
        let since = (rec.now)();
        let app = app.lock().unwrap();
        let holder = resource.id.get().and_then(|&id| {
            app.holds
                .range((id, 0)..=(id, u64::MAX))
                .next()
                .map(|(_, hold)| Holder {
                    task: hold.task,
                    acquired: hold.site.acquired,
                })
        });
        drop(app);
        self.waited = Some(Waited {
            since,
            holder,
            task,
        });
        self.hint(holder);
    }

    fn hint(&self, holder: Option<Holder>) {
        super::waiting_at(
            super::Wait::Lock {
                acquired_by: holder.map_or(0, |h| h.task),
            },
            Some(self.site),
        );
    }

    pub fn acquired(&mut self, resource: &Resource) -> Hold {
        let (task, holds) = CURRENT
            .try_with(|slot| {
                let current = slot.get();
                (current.task, current.holds)
            })
            .unwrap_or_default();
        if task == 0 {
            return Hold::default();
        }
        let Some((rec, app)) = enabled() else {
            return Hold::default();
        };
        let now = (rec.now)();
        let mut app = app.lock().unwrap();
        let site = SitePair {
            kind: resource.kind,
            created: resource.site.into(),
            acquired: self.site.into(),
        };
        if app.rows.len() == LIMIT && !app.rows.contains_key(&site) {
            app.omit();
            return Hold::default();
        }
        let row = app.rows.entry(site).or_default();
        row.acquisitions = row.acquisitions.saturating_add(1);
        if let Some(wait) = self.waited.take().filter(|w| w.task == task) {
            row.waited = row.waited.saturating_add(1);
            if row
                .wait
                .add(micros(now.saturating_duration_since(wait.since)))
                || row.waited == 1
            {
                row.holder_at_longest_wait_start = wait.holder;
            }
        }
        if app.holds.len() == LIMIT || app.serial >= u64::MAX - 1 {
            app.omit();
            return Hold::default();
        }
        let id = *resource.id.get_or_init(|| app.next());
        let token = app.next();
        if holds != 0 {
            app.order(task, id, site);
        }
        app.holds.insert(
            (id, token),
            ActiveHold {
                task,
                site,
                since: now,
                crossed_await: false,
            },
        );
        app.by_task.insert((task, id, token));
        drop(app);
        update_holds(task, |holds| holds.saturating_add(1));
        Hold(id, token)
    }
}

#[derive(Default)]
pub struct Hold(u64, u64);

impl Hold {
    /// Call before publishing the release, including before any wake callback.
    pub fn release(&mut self) {
        if self.0 == 0 {
            return;
        }
        let (id, token) = (std::mem::take(&mut self.0), self.1);
        let Some((rec, app)) = enabled() else { return };
        let now = (rec.now)();
        let mut app = app.lock().unwrap();
        if let Some(hold) = app.holds.remove(&(id, token)) {
            app.by_task.remove(&(hold.task, id, token));
            let row = app.rows.get_mut(&hold.site).unwrap();
            row.completed_holds = row.completed_holds.saturating_add(1);
            row.hold
                .add(micros(now.saturating_duration_since(hold.since)));
            drop(app);
            update_holds(hold.task, |holds| holds.saturating_sub(1));
        }
    }
}

impl Application {
    fn omit(&mut self) {
        self.omitted = self.omitted.saturating_add(1);
    }
    fn next(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    fn order(&mut self, task: u64, id: u64, site: SitePair) {
        let mut prior = [(0, site); MAX_ORDER_DEPTH];
        let mut held = self
            .by_task
            .range((task, 0, 0)..=(task, u64::MAX, u64::MAX));
        for (slot, &(_, resource, token)) in prior.iter_mut().zip(&mut held) {
            *slot = (resource, self.holds[&(resource, token)].site);
        }
        if held.next().is_some() {
            self.omit();
        }
        for (resource, first) in prior {
            if resource == 0 {
                break;
            }
            if resource == id || self.orders.contains_key(&(resource, id)) {
                continue;
            }
            if self.orders.len() == LIMIT {
                self.omit();
                continue;
            }
            if let Some(&(other_first, other_second)) = self.orders.get(&(id, resource)) {
                self.inversions
                    .push((other_first, other_second, first, site));
            }
            self.orders.insert((resource, id), (first, site));
        }
    }
}

pub(super) fn suspended(rec: &Recorder, task: u64, hints: &Hints) -> usize {
    let Some(app) = &rec.locks else { return 0 };
    let at = hints
        .waits
        .iter()
        .flatten()
        .find_map(|Hint { at, .. }| *at)
        .map(Site::from);
    let mut app = app.lock().unwrap();
    let Application {
        by_task,
        holds,
        rows,
        ..
    } = &mut *app;
    let mut count = 0;
    for &(_, id, token) in by_task.range((task, 0, 0)..=(task, u64::MAX, u64::MAX)) {
        count += 1;
        let hold = holds.get_mut(&(id, token)).unwrap();
        let row = rows.get_mut(&hold.site).unwrap();
        if !hold.crossed_await {
            hold.crossed_await = true;
            row.held_across_await = row.held_across_await.saturating_add(1);
        }
        row.first_await = row.first_await.or(at);
    }
    count
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    RunQueue,
    TimerStore,
    Registration,
    TaskCell,
    LookoutGate,
}
const CLASSES: [Class; 5] = [
    Class::RunQueue,
    Class::TimerStore,
    Class::Registration,
    Class::TaskCell,
    Class::LookoutGate,
];

#[repr(align(128))]
#[derive(Default)]
pub(super) struct Local {
    // Single writer per lane. Load/store, not RMW; only snapshots read another lane.
    polls: AtomicU64,
    classes: [[AtomicU64; 4]; CLASSES.len()],
}

fn local() -> Option<&'static Local> {
    let (rec, _) = enabled()?;
    let id = lane();
    if id == 0 {
        return None;
    }
    rec.lanes.get(id)?.get()?.locks.as_ref()
}

fn bump(value: &AtomicU64) {
    value.store(value.load(Relaxed).saturating_add(1), Relaxed);
}

pub fn poll() {
    if let Some(local) = local() {
        bump(&local.polls);
    }
}

pub fn watcher() {
    if enabled().is_some() {
        super::worker();
    }
}

/// Count explicit condvar waits separately from their eventual reacquisitions.
pub fn condvar_park(class: Class) {
    if let Some(local) = local() {
        bump(&local.classes[class as usize][3]);
    }
}

pub fn condvar_acquire(class: Class) {
    if let Some(local) = local() {
        bump(&local.classes[class as usize][0]);
    }
}

/// `contended`: initial try found it held; `retry`: fell back to blocking lock.
/// Whether the std mutex internally parks is opaque, unlike a condvar call.
pub fn lock<T>(
    mutex: &Mutex<T>,
    class: Class,
    counted: bool,
    on_contention: impl FnOnce(),
) -> MutexGuard<'_, T> {
    let counts = local().map(|local| &local.classes[class as usize]);
    if counted || counts.is_some() {
        match mutex.try_lock() {
            Ok(guard) => {
                if let Some(counts) = counts {
                    bump(&counts[0]);
                }
                return guard;
            }
            Err(TryLockError::WouldBlock) => {
                if let Some(counts) = counts {
                    bump(&counts[1]);
                    bump(&counts[2]);
                }
                on_contention();
            }
            Err(TryLockError::Poisoned(err)) => panic!("{err}"),
        }
    }
    let guard = mutex.lock().unwrap();
    if let Some(counts) = counts {
        bump(&counts[0]);
    }
    guard
}

#[derive(Serialize)]
struct WorkerRow {
    worker: usize,
    class: Class,
    polls: u64,
    acquisitions: u64,
    contended: u64,
    retries: u64,
    parked: u64,
    per_1000_polls: Option<[f64; 4]>,
}

#[derive(Serialize)]
pub(super) struct Summary {
    skipped: bool,
    omitted: u64,
    open_holds: usize,
    application: Vec<(SitePair, Stats)>,
    inversions: Vec<(SitePair, SitePair, SitePair, SitePair)>,
    runtime: Vec<WorkerRow>,
}

pub(super) fn summary(best_effort: bool) -> Option<Summary> {
    let (rec, app) = enabled()?;
    let runtime = rec
        .lanes
        .iter()
        .enumerate()
        .filter_map(|(id, lane)| Some((id, lane.get()?.locks.as_ref()?)))
        .flat_map(|(worker, local)| {
            let polls = local.polls.load(Relaxed);
            CLASSES.into_iter().map(move |class| {
                let values = local.classes[class as usize]
                    .each_ref()
                    .map(|v| v.load(Relaxed));
                let [acquisitions, contended, retries, parked] = values;
                WorkerRow {
                    worker,
                    class,
                    polls,
                    acquisitions,
                    contended,
                    retries,
                    parked,
                    per_1000_polls: (polls != 0)
                        .then(|| values.map(|n| n as f64 * 1000. / polls as f64)),
                }
            })
        })
        .collect();
    let read = if best_effort {
        app.try_lock().ok()
    } else {
        app.lock().ok()
    };
    let mut out = Summary {
        skipped: read.is_none(),
        omitted: 0,
        open_holds: 0,
        application: Vec::new(),
        inversions: Vec::new(),
        runtime,
    };
    if let Some(app) = read {
        out.omitted = app.omitted;
        out.open_holds = app.holds.len();
        out.application
            .extend(app.rows.iter().map(|(site, stats)| (*site, stats.clone())));
        out.inversions.clone_from(&app.inversions);
    }
    out.application
        .sort_by_key(|(site, stats)| (Reverse(stats.wait.total_us), *site));
    Some(out)
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Locks worth looking at (µs; omitted={}, open holds={}, skipped={})",
            self.omitted, self.open_holds, self.skipped
        )?;
        writeln!(f, "kind | created -> acquired | acquired/waited | wait total/max | hold total/max | observed holder | held across await")?;
        for (site, row) in self.application.iter().take(6) {
            write!(
                f,
                "{:?} | {} -> {} | {}/{} | {}/{} | {}/{} | ",
                site.kind,
                site.created,
                site.acquired,
                row.acquisitions,
                row.waited,
                row.wait.total_us,
                row.wait.longest_us,
                row.hold.total_us,
                row.hold.longest_us
            )?;
            if let Some(holder) = row.holder_at_longest_wait_start {
                write!(f, "#{} {}", holder.task, holder.acquired)?;
            } else {
                write!(f, "-")?;
            }
            write!(f, " | {}", row.held_across_await)?;
            if let Some(at) = row.first_await {
                write!(f, " at {at}")?;
            }
            writeln!(f)?;
        }
        for (a, b, c, d) in self.inversions.iter().take(3) {
            writeln!(
                f,
                "lock order inversion: {} -> {} / {} -> {} (not a deadlock)",
                a.acquired, b.acquired, c.acquired, d.acquired
            )?;
        }
        for row in self.runtime.iter().filter(|r| r.acquisitions != 0) {
            write!(
                f,
                "worker {} {:?}: {} acquired, {} contended, {} retries, {} parked / {} polls",
                row.worker,
                row.class,
                row.acquisitions,
                row.contended,
                row.retries,
                row.parked,
                row.polls
            )?;
            if let Some([a, c, r, p]) = row.per_1000_polls {
                write!(f, " ({a:.1}/{c:.1}/{r:.1}/{p:.1} per 1000 polls)")?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}
