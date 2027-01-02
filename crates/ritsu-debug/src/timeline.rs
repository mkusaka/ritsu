use super::*;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
#[cfg(not(feature = "inline-application"))]
use std::sync::Arc;

#[cfg(feature = "inline-application")]
type AppRecord = Application;
#[cfg(not(feature = "inline-application"))]
type AppRecord = Arc<Application>;

#[derive(Clone)]
pub(super) enum Record {
    Spawn(Location),
    Poll,
    Returned {
        outcome: &'static str,
        queued: bool,
        wait: Option<Hint>,
    },
    Wake {
        by: Source,
        queued: bool,
    },
    End,
    Driver(Event),
    Name(&'static str),
    App(AppRecord),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppPhase {
    Enter,
    Exit,
    Event,
}

/// Metadata only by default. The tracing adapter may add explicitly allowed, bounded fields.
#[derive(Clone, Debug, Serialize)]
pub struct Application {
    pub phase: AppPhase,
    pub span: u64,
    #[serde(serialize_with = "application_name")]
    pub name: &'static str,
    pub target: &'static str,
    #[serde(serialize_with = "application_file")]
    pub file: Option<&'static str>,
    pub line: Option<u32>,
    pub level: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

fn application_label(name: &str) -> &str {
    let Some(site) = name.strip_prefix("event ") else {
        return name;
    };
    let file = basename(site);
    if file == site {
        name
    } else {
        file
    }
}

fn application_name<S: serde::Serializer>(name: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(application_label(name))
}

fn application_file<S: serde::Serializer>(
    file: &Option<&str>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    file.map(basename).serialize(serializer)
}

#[doc(hidden)]
pub fn application(mut event: Application) {
    let Some(rec) = RECORDER.get() else {
        return;
    };
    let task = current_task();
    if task == 0 {
        return;
    }
    event.fields.truncate(8);
    for (_, field) in &mut event.fields {
        field.truncate(field.floor_char_boundary(field.len().min(128)));
        if field.capacity() > 128 {
            field.shrink_to_fit();
        }
    }
    #[cfg(not(feature = "inline-application"))]
    let event = Arc::new(event);
    rec.event((rec.now)(), lane(), task, 0, Record::App(event));
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Site {
    pub file: &'static str,
    pub line: u32,
}
impl From<Location> for Site {
    fn from(at: Location) -> Self {
        Self {
            file: file(at),
            line: at.line(),
        }
    }
}
impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.escape_debug(), self.line)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Ready,
    Suspended,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ready => "ready",
            Self::Suspended => "suspended",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Self::Running => "good",
            Self::Ready => "rail_animation",
            Self::Suspended => "thread_state_iowait",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Wake {
    pub at_us: u64,
    pub worker: usize,
    pub task: Option<u64>,
    pub kind: &'static str,
    pub site: Option<Site>,
}

#[derive(Debug, Serialize)]
pub struct Segment {
    pub begin_us: u64,
    pub length_us: u64,
    pub worker: usize,
    pub state: State,
    pub ended_by: &'static str,
    pub wait: Option<&'static str>,
    pub site: Option<Site>,
    pub region: Option<&'static str>,
    pub lock_acquired_by: Option<u64>,
    pub wake: Option<Wake>,
    pub moved_from: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct TaskHistory {
    pub id: u64,
    pub spawn: Option<Site>,
    pub name: Option<&'static str>,
    pub started_us: Option<u64>,
    pub ended_us: Option<u64>,
    pub partial: bool,
    pub segments: Vec<Segment>,
}

#[derive(Clone, Copy, Default)]
pub enum Filter<'a> {
    #[default]
    All,
    Spawn(&'a str, u32),
    Name(&'a str),
}

impl Filter<'_> {
    fn matches(self, task: &TaskHistory) -> bool {
        match self {
            Self::All => true,
            Self::Spawn(file, line) => task.spawn.is_some_and(|s| s.file == file && s.line == line),
            Self::Name(name) => task.name == Some(name),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct Loss {
    pub overwritten: u64,
    pub skipped_rings: usize,
    pub untracked_spawns: u64,
    pub sampled_out: u64,
}

#[derive(Debug, Serialize)]
pub struct GuardLeak {
    pub task: u64,
    pub worker: usize,
    pub at_us: u64,
    pub span: &'static str,
    pub span_site: Option<Site>,
    pub await_site: Option<Site>,
}

#[derive(Serialize)]
pub struct History {
    pub loss: Loss,
    pub tasks: Vec<TaskHistory>,
    pub guard_leaks: Vec<GuardLeak>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locks: Option<super::locks::Summary>,
    #[serde(skip)]
    lanes: Vec<(usize, VecDeque<Entry>)>,
}

/// Read retained task histories. A lagged reader never turns a gap into a long wait.
pub fn history(filter: Filter<'_>) -> History {
    collect(filter, false)
}

pub(super) fn collect(filter: Filter<'_>, best_effort: bool) -> History {
    let mut loss = Loss::default();
    let mut lanes = Vec::new();
    let mut until = 0;
    if let Some(rec) = RECORDER.get() {
        for (lane, slot) in rec.lanes.iter().enumerate() {
            let Some(slot) = slot.get() else {
                continue;
            };
            let ring = if best_effort {
                slot.ring.try_lock().ok()
            } else {
                slot.ring.lock().ok()
            };
            if let Some(ring) = ring {
                loss.overwritten = loss.overwritten.saturating_add(ring.overwritten);
                lanes.push((lane, ring.events.clone()));
            } else {
                loss.skipped_rings += 1;
            }
        }
        if let Ok(free) = rec.free.try_lock() {
            loss.untracked_spawns = free.untracked;
            loss.sampled_out = free.sampled_out;
        }
        until = micros((rec.now)().saturating_duration_since(rec.start));
    }
    let mut history = build(filter, loss, lanes, until);
    history.locks = super::locks::summary(best_effort);
    history
}

fn build(
    filter: Filter<'_>,
    loss: Loss,
    lanes: Vec<(usize, VecDeque<Entry>)>,
    until: u64,
) -> History {
    let mut entries = BTreeMap::<u64, Vec<(usize, &Entry)>>::new();
    let mut names = BTreeMap::<u64, (u64, &'static str)>::new();
    let mut guard_leaks = Vec::new();
    for (lane, ring) in &lanes {
        let mut entered = BTreeMap::<(u64, u64), (&Application, usize)>::new();
        for event in ring {
            match &event.record {
                Record::Spawn(_)
                | Record::Poll
                | Record::Returned { .. }
                | Record::Wake { .. }
                | Record::End => {
                    entries.entry(event.task).or_default().push((*lane, event));
                }
                Record::Name(name) => {
                    let first = names.entry(event.task).or_insert((event.us, name));
                    if event.us < first.0 {
                        *first = (event.us, name);
                    }
                }
                _ => {}
            }
            match &event.record {
                Record::App(app) if app.phase == AppPhase::Enter => {
                    entered.entry((event.task, app.span)).or_insert((app, 0)).1 += 1;
                }
                Record::App(app) if app.phase == AppPhase::Exit => {
                    if let Some(row) = entered.get_mut(&(event.task, app.span)) {
                        row.1 -= 1;
                        if row.1 == 0 {
                            entered.remove(&(event.task, app.span));
                        }
                    }
                }
                Record::Returned {
                    outcome: "pending",
                    wait,
                    ..
                } => {
                    for (_, (app, _)) in entered.range((event.task, 0)..=(event.task, u64::MAX)) {
                        if guard_leaks.len() == 32 {
                            break;
                        }
                        guard_leaks.push(GuardLeak {
                            task: event.task,
                            worker: *lane,
                            at_us: event.us,
                            span: application_label(app.name),
                            span_site: app.file.zip(app.line).map(|(file, line)| Site {
                                file: basename(file),
                                line,
                            }),
                            await_site: wait.and_then(|hint| hint.at).map(Into::into),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    let tasks: Vec<_> = entries
        .into_iter()
        .map(|(id, events)| task_history(id, names.get(&id).map(|(_, n)| *n), events, until))
        .filter(|task| filter.matches(task))
        .collect();
    guard_leaks.retain(|leak| {
        tasks
            .binary_search_by_key(&leak.task, |task| task.id)
            .is_ok()
    });
    History {
        loss,
        tasks,
        guard_leaks,
        locks: None,
        lanes,
    }
}

fn task_history(
    id: u64,
    name: Option<&'static str>,
    mut events: Vec<(usize, &Entry)>,
    until: u64,
) -> TaskHistory {
    events.sort_unstable_by_key(|(_, e)| e.seq);
    let mut task = TaskHistory {
        id,
        spawn: None,
        name,
        started_us: None,
        ended_us: None,
        partial: false,
        segments: Vec::new(),
    };
    let mut open: Option<Segment> = None;
    let mut last_poll = None;
    let mut next_seq = 0;
    let mut in_poll_wake = None;
    let mut last_us = 0;
    for (lane, event) in events {
        let at = event.us.max(last_us);
        last_us = at;
        if event.seq != next_seq {
            task.partial = true;
            open = None;
            last_poll = None;
            in_poll_wake = None;
        }
        next_seq = event.seq.saturating_add(1);
        let segment = |state| Segment {
            begin_us: at,
            length_us: 0,
            worker: lane,
            state,
            ended_by: "",
            wait: None,
            site: None,
            region: None,
            lock_acquired_by: None,
            wake: None,
            moved_from: None,
        };
        let mut close = |open: &mut Option<Segment>, end| {
            if let Some(mut previous) = open.take() {
                previous.length_us = at - previous.begin_us;
                previous.ended_by = end;
                task.segments.push(previous);
            }
        };
        match &event.record {
            Record::Spawn(where_) => {
                task.spawn = Some((*where_).into());
                task.started_us = Some(at);
                open = Some(segment(State::Ready));
            }
            Record::Poll => {
                let moved = (lane != 0)
                    .then_some(last_poll)
                    .flatten()
                    .filter(|&prior| prior != 0 && prior != lane);
                let mut running = segment(State::Running);
                running.moved_from = moved;
                if let Some(ready) = &mut open {
                    if ready.state == State::Ready {
                        ready.worker = lane;
                    }
                    running.wake = ready.wake;
                }
                close(&mut open, "poll");
                last_poll = Some(lane);
                open = Some(running);
            }
            Record::Returned {
                outcome,
                queued,
                wait,
            } => {
                let running = open.as_ref().is_some_and(|s| s.state == State::Running);
                close(&mut open, outcome);
                if *outcome == "pending" {
                    let mut next = segment(if *queued {
                        State::Ready
                    } else {
                        State::Suspended
                    });
                    if *queued {
                        next.wake = in_poll_wake;
                    } else {
                        next.wait = Some(
                            wait.map_or("unknown", |w| describe_wait(w.wait, Instant::now()).0),
                        );
                        next.site = wait.and_then(|w| w.at).map(Into::into);
                        next.region = wait.and_then(|w| w.region);
                        if let Some(Hint {
                            wait: Wait::Lock { acquired_by },
                            ..
                        }) = wait
                        {
                            next.lock_acquired_by = (*acquired_by != 0).then_some(*acquired_by);
                        }
                    }
                    open = Some(next);
                } else if running {
                    task.ended_us = Some(at);
                }
                in_poll_wake = None;
            }
            Record::Wake { by, queued } => {
                let wake = Wake {
                    at_us: at,
                    worker: by.lane,
                    task: (by.task != 0).then_some(by.task),
                    kind: by.kind,
                    site: by.at.map(Into::into),
                };
                match open.as_ref().map(|s| s.state) {
                    Some(State::Running) => {
                        in_poll_wake.get_or_insert(wake);
                    }
                    Some(State::Suspended) if *queued => {
                        if let Some(wait) = &mut open {
                            wait.wake = Some(wake);
                        }
                        close(&mut open, "wake");
                        open = Some(Segment {
                            wake: Some(wake),
                            ..segment(State::Ready)
                        });
                    }
                    _ => {}
                }
            }
            Record::End => {
                close(&mut open, "retired");
                task.ended_us.get_or_insert(at);
            }
            _ => {}
        }
    }
    if let Some(mut segment) = open {
        segment.length_us = until.saturating_sub(segment.begin_us);
        segment.ended_by = "capture";
        task.segments.push(segment);
    }
    task
}

#[derive(Clone, Debug, Default, Serialize)]
struct Total {
    total_us: u64,
    longest_us: u64,
}
impl Total {
    fn add(&mut self, us: u64) {
        self.total_us = self.total_us.saturating_add(us);
        self.longest_us = self.longest_us.max(us);
    }
}

#[derive(Default, Debug, Serialize)]
struct Group {
    tasks: usize,
    polls: usize,
    moves: usize,
    running: Total,
    ready: Total,
    suspended: BTreeMap<&'static str, Total>,
}

#[derive(Debug, Serialize)]
pub struct Outlier {
    pub task: u64,
    pub spawn: Option<Site>,
    pub name: Option<&'static str>,
    pub begin_us: u64,
    pub length_us: u64,
    pub worker: usize,
    pub await_site: Option<Site>,
    pub wait: Option<&'static str>,
    pub acquired_by: Option<u64>,
    pub acquirer_spawn: Option<Site>,
}

#[derive(Serialize)]
pub struct Report<'a> {
    loss: Loss,
    partial_tasks: usize,
    groups: Vec<(Option<Site>, Group)>,
    pub long_polls: Vec<Outlier>,
    pub scheduling_delays: Vec<Outlier>,
    pub long_waits: Vec<Outlier>,
    pub ended: Vec<(u64, u64)>,
    pub guard_leaks: &'a [GuardLeak],
    #[serde(skip_serializing_if = "Option::is_none")]
    locks: Option<&'a super::locks::Summary>,
}

impl History {
    pub fn write_json(&self, out: impl Write) -> io::Result<()> {
        serde_json::to_writer(out, self).map_err(io::Error::other)
    }

    pub fn report(&self) -> Report<'_> {
        let mut groups = BTreeMap::<Option<Site>, Group>::new();
        let mut long_polls = Vec::new();
        let mut scheduling_delays = Vec::new();
        let mut long_waits = Vec::new();
        let mut ended = Vec::new();
        for task in &self.tasks {
            let group = groups.entry(task.spawn).or_default();
            group.tasks += 1;
            if let Some(end) = task.ended_us {
                ended.push((task.id, end));
            }
            for s in &task.segments {
                let outlier = || Outlier {
                    task: task.id,
                    spawn: task.spawn,
                    name: task.name,
                    begin_us: s.begin_us,
                    length_us: s.length_us,
                    worker: s.worker,
                    await_site: s.site,
                    wait: s.wait,
                    acquired_by: s.lock_acquired_by,
                    acquirer_spawn: s
                        .lock_acquired_by
                        .and_then(|id| self.tasks.binary_search_by_key(&id, |t| t.id).ok())
                        .and_then(|i| self.tasks[i].spawn),
                };
                match s.state {
                    State::Running => {
                        group.running.add(s.length_us);
                        group.polls += 1;
                        group.moves += usize::from(s.moved_from.is_some());
                        if s.length_us >= 20_000 {
                            long_polls.push(outlier());
                        }
                    }
                    State::Ready => {
                        group.ready.add(s.length_us);
                        if s.length_us >= 20_000 && s.ended_by == "poll" {
                            scheduling_delays.push(outlier());
                        }
                    }
                    State::Suspended => {
                        group
                            .suspended
                            .entry(s.wait.unwrap_or("unknown"))
                            .or_default()
                            .add(s.length_us);
                        if s.length_us >= 20_000
                            && matches!(s.wait, Some("lock" | "timer" | "test_timer"))
                        {
                            long_waits.push(outlier());
                        }
                    }
                }
            }
        }
        for top in [&mut long_polls, &mut scheduling_delays, &mut long_waits] {
            top.sort_unstable_by_key(|row| std::cmp::Reverse(row.length_us));
            top.truncate(8);
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|(_, g)| {
            std::cmp::Reverse(
                g.running
                    .total_us
                    .saturating_add(g.ready.total_us)
                    .saturating_add(
                        g.suspended
                            .values()
                            .map(|x| x.total_us)
                            .fold(0, u64::saturating_add),
                    ),
            )
        });
        Report {
            loss: self.loss,
            partial_tasks: self.tasks.iter().filter(|t| t.partial).count(),
            groups,
            long_polls,
            scheduling_delays,
            long_waits,
            ended,
            guard_leaks: &self.guard_leaks,
            locks: self.locks.as_ref(),
        }
    }

    pub fn write_trace(&self, mut out: impl Write) -> io::Result<()> {
        use serde::ser::{SerializeSeq, Serializer};
        out.write_all(b"{\"traceEvents\":")?;
        let mut writer = serde_json::Serializer::new(&mut out);
        let mut events = writer.serialize_seq(None).map_err(io::Error::other)?;
        let mut emit = |value: Value| events.serialize_element(&value).map_err(io::Error::other);
        let task_track = |id: u64| {
            self.tasks
                .binary_search_by_key(&id, |t| t.id)
                .ok()
                .map(|i| LANES + i)
        };
        for (worker, _) in &self.lanes {
            emit(
                json!({"name":"thread_name", "ph":"M", "pid":1, "tid":worker, "args":{"name":format!("worker {worker}")}}),
            )?;
        }
        let mut flow = 0;
        for (i, task) in self.tasks.iter().enumerate() {
            let name = format!(
                "#{} {} {}",
                task.id,
                task.spawn
                    .map_or_else(|| "unknown".into(), |s| s.to_string()),
                task.name.unwrap_or("")
            );
            let tid = LANES + i;
            emit(
                json!({"name":"thread_name", "ph":"M", "pid":1, "tid":tid, "args":{"name":name}}),
            )?;
            for s in &task.segments {
                let args = json!({"task":task.id, "worker":s.worker, "end":s.ended_by,
                    "wait":s.wait,"site":s.site,"region":s.region,"moved_from":s.moved_from,"wake":s.wake});
                let name = s.wait.unwrap_or(s.state.label());
                emit(
                    json!({"name":name,"cat":s.state.label(),"cname":s.state.color(),"ph":"X","pid":1,"tid":tid,"ts":s.begin_us,"dur":s.length_us,"args":args}),
                )?;
                if s.state != State::Running {
                    continue;
                }
                emit(
                    json!({"name":format!("poll {task}", task=task.id),"cat":"poll","ph":"X","pid":1,"tid":s.worker,"ts":s.begin_us,"dur":s.length_us,"args":args}),
                )?;
                if let Some(wake) = s.wake {
                    flow += 1;
                    emit(
                        json!({"name":"wake to poll","cat":"scheduling","id":flow,"ph":"s","pid":1,"tid":wake.worker,"ts":wake.at_us}),
                    )?;
                    emit(
                        json!({"name":"wake to poll","cat":"scheduling","id":flow,"ph":"f","bp":"e","pid":1,"tid":tid,"ts":s.begin_us}),
                    )?;
                }
            }
        }
        emit(json!({"name":"buffer","ph":"i","s":"g","pid":1,"tid":0,"ts":0,"args":self.loss}))?;
        for (lane, ring) in &self.lanes {
            let mut spans = BTreeMap::<u64, BTreeMap<u64, Vec<&Entry>>>::new();
            for e in ring {
                let (name, detail) = match &e.record {
                    Record::Driver(event) => (event.name(), ""),
                    Record::Wake { by, .. } => ("wake", by.kind),
                    Record::Spawn(_) => ("spawn", ""),
                    Record::App(app) => {
                        #[cfg(not(feature = "inline-application"))]
                        let app = app.as_ref();
                        if let Some(tid) = task_track(e.task) {
                            emit(
                                json!({"name":application_label(app.name),"cat":"application","ph":"i","s":"t","pid":1,"tid":tid,"ts":e.us,"args":app}),
                            )?;
                            match app.phase {
                                AppPhase::Enter => spans
                                    .entry(e.task)
                                    .or_default()
                                    .entry(app.span)
                                    .or_default()
                                    .push(e),
                                AppPhase::Exit => {
                                    if let Some(start) = spans
                                        .get_mut(&e.task)
                                        .and_then(|spans| spans.get_mut(&app.span))
                                        .and_then(Vec::pop)
                                    {
                                        emit(
                                            json!({"name":application_label(app.name),"cat":"application span","ph":"X","pid":1,"tid":tid,"ts":start.us,"dur":e.us.saturating_sub(start.us),"args":app}),
                                        )?;
                                    }
                                }
                                AppPhase::Event => {}
                            }
                        }
                        continue;
                    }
                    Record::Returned { .. } => {
                        // A guard crossing a poll boundary is reported, not rendered as a valid span.
                        spans.remove(&e.task);
                        continue;
                    }
                    _ => continue,
                };
                emit(
                    json!({"name":name,"ph":"i","s":"t","pid":1,"tid":lane,"ts":e.us,"args":{"task":e.task,"detail":detail}}),
                )?;
            }
        }
        events.end().map_err(io::Error::other)?;
        out.write_all(b"}\n")
    }
}

impl Report<'_> {
    pub fn write_json(&self, out: impl Write) -> io::Result<()> {
        serde_json::to_writer(out, self).map_err(io::Error::other)
    }
}

impl fmt::Display for Report<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Task time (µs; total/max) — retained history; lost={} skipped_rings={} untracked={} sampled_out={} partial_tasks={}",
            self.loss.overwritten, self.loss.skipped_rings, self.loss.untracked_spawns, self.loss.sampled_out, self.partial_tasks)?;
        for (site, g) in self.groups.iter().take(8) {
            write!(
                f,
                "{} tasks={} polls={} moves={} run={}/{} ready={}/{}",
                site.map_or_else(|| "unknown".into(), |s| s.to_string()),
                g.tasks,
                g.polls,
                g.moves,
                g.running.total_us,
                g.running.longest_us,
                g.ready.total_us,
                g.ready.longest_us
            )?;
            for (wait, time) in &g.suspended {
                write!(f, " {wait}={}/{}", time.total_us, time.longest_us)?;
            }
            writeln!(f)?;
        }
        if self.groups.len() > 8 {
            writeln!(f, "{} more spawn sites in JSON", self.groups.len() - 8)?;
        }
        for (label, list) in [
            ("long poll", &self.long_polls),
            ("scheduling delay", &self.scheduling_delays),
        ] {
            for o in list.iter().take(3) {
                writeln!(
                    f,
                    "{label}: #{} {} {} worker={} at={} for={}",
                    o.task,
                    o.spawn.map_or_else(|| "unknown".into(), |s| s.to_string()),
                    o.name.unwrap_or(""),
                    o.worker,
                    o.begin_us,
                    o.length_us
                )?;
            }
        }
        for o in self.long_waits.iter().take(3) {
            write!(
                f,
                "long {} wait: #{} {} at {} time={} for={}",
                o.wait.unwrap_or("unknown"),
                o.task,
                o.name.unwrap_or("").escape_debug(),
                o.await_site
                    .map_or_else(|| "unknown".into(), |s| s.to_string()),
                o.begin_us,
                o.length_us
            )?;
            if let Some(id) = o.acquired_by {
                write!(
                    f,
                    " acquired_by=#{id} {}",
                    o.acquirer_spawn
                        .map_or_else(|| "unknown".into(), |s| s.to_string())
                )?;
            }
            writeln!(f)?;
        }
        for leak in self.guard_leaks.iter().take(3) {
            writeln!(
                f,
                "span entered across await: #{} {} ({}) at {} worker={} time={}",
                leak.task,
                leak.span.escape_debug(),
                leak.span_site
                    .map_or_else(|| "unknown".into(), |s| s.to_string()),
                leak.await_site
                    .map_or_else(|| "unknown".into(), |s| s.to_string()),
                leak.worker,
                leak.at_us
            )?;
        }
        if let Some(locks) = self.locks {
            write!(f, "{locks}")?;
        }
        Ok(())
    }
}

impl fmt::Display for History {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Task timelines (µs; {:?})", self.loss)?;
        for t in &self.tasks {
            writeln!(
                f,
                "#{} {} {}{}",
                t.id,
                t.spawn.map_or_else(|| "unknown".into(), |s| s.to_string()),
                t.name.unwrap_or("").escape_debug(),
                if t.partial { " (partial)" } else { "" }
            )?;
            for s in &t.segments {
                write!(
                    f,
                    "  {} +{} worker={} {} -> {}",
                    s.begin_us,
                    s.length_us,
                    s.worker,
                    s.wait.unwrap_or(s.state.label()),
                    s.ended_by
                )?;
                if let Some(site) = s.site {
                    write!(f, " at {site}")?;
                }
                if let Some(name) = s.region {
                    write!(f, " region={}", name.escape_debug())?;
                }
                if let Some(id) = s.lock_acquired_by {
                    write!(f, " acquired_by=#{id}")?;
                }
                if let Some(from) = s.moved_from {
                    write!(f, " moved_from={from}")?;
                }
                if let Some(wake) = s.wake {
                    write!(
                        f,
                        " by={} worker={} task={:?} site={} time={}",
                        wake.kind,
                        wake.worker,
                        wake.task,
                        wake.site
                            .map_or_else(|| "unknown".into(), |s| s.to_string()),
                        wake.at_us
                    )?;
                }
                writeln!(f)?;
            }
        }
        Ok(())
    }
}
