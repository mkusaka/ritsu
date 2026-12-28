//! What happened, in the order of one clock.
use std::fmt::{self, Debug};

/// The start and end of something that took effect in between. Every reading
/// of the clock is different.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    /// Reading before the call.
    pub start: u64,
    /// Reading after the call.
    pub end: u64,
}

/// One poll that returned pending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poll {
    /// When it ran.
    pub at: Interval,
    /// Whether the waker had been called since the previous poll started.
    pub woken: bool,
}

/// How an operation ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End<R> {
    /// The last poll returned this.
    Ready(Interval, R),
    /// The pending future was dropped.
    Dropped(Interval),
    /// It was pending when nothing else in the program could run. A
    /// specification that lets it finish shows that a wake was lost.
    Stuck,
    /// Its waker was called, and its owner only kept the future until nothing else in
    /// the program could run. See [`crate::Spec::kept`].
    Kept,
    /// The record stops here. The operation may have taken effect.
    Open,
}

/// One asynchronous operation. It starts at its first poll. A call that does
/// not wait is an operation without pending polls.
#[derive(Clone, Debug)]
pub struct Record<O, R> {
    /// The call.
    pub op: O,
    /// When the first poll started.
    pub start: u64,
    /// The polls that returned pending, in order.
    pub pending: Vec<Poll>,
    /// The end.
    pub end: End<R>,
}

/// Names an operation of a [`History`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpId(pub(crate) usize);

/// All operations of one run, with the clock that orders them.
#[derive(Clone, Debug)]
pub struct History<O, R> {
    clock: u64,
    // Operations that can miss news, each with the one before it on its thread.
    stale: Vec<(usize, usize)>,
    /// The operations in the order of their first polls.
    pub records: Vec<Record<O, R>>,
}

impl<O, R> Default for History<O, R> {
    fn default() -> Self {
        Self {
            clock: 0,
            stale: Vec::new(),
            records: Vec::new(),
        }
    }
}

impl<O, R> History<O, R> {
    /// Read the clock. No two readings are equal.
    pub fn now(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Record an operation whose first poll starts now. Its end or first
    /// pending poll takes the start from [`Record::start`].
    pub fn begin(&mut self, op: O) -> OpId {
        let start = self.now();
        self.records.push(Record {
            op,
            start,
            pending: Vec::new(),
            end: End::Open,
        });
        OpId(self.records.len() - 1)
    }

    /// Let an operation take effect before it started, but after the previous one of its
    /// thread took effect. That can be long before the previous one was over, so a thread
    /// can miss the same news twice. See [`crate::Spec::may_be_stale`].
    pub fn stale(&mut self, id: OpId, previous: Option<OpId>) {
        self.records[id.0].start = previous.map_or(0, |previous| self.start(previous));
        self.stale
            .extend(previous.map(|previous| (id.0, previous.0)));
    }

    pub(crate) fn previous(&self, record: usize) -> Option<usize> {
        let mut pairs = self.stale.iter();
        pairs
            .find(|(late, _)| *late == record)
            .map(|(_, previous)| *previous)
    }

    /// When an operation started.
    pub fn start(&self, id: OpId) -> u64 {
        self.records[id.0].start
    }

    /// Record a poll that returned pending and started at `start`.
    pub fn pending(&mut self, id: OpId, start: u64, woken: bool) {
        let at = self.since(start);
        self.records[id.0].pending.push(Poll { at, woken });
    }

    /// Record a poll that returned ready and started at `start`.
    pub fn ready(&mut self, id: OpId, start: u64, ret: R) {
        let at = self.since(start);
        self.finish(id, End::Ready(at, ret));
    }

    /// Record a drop that started at `start`.
    pub fn dropped(&mut self, id: OpId, start: u64) {
        let at = self.since(start);
        self.finish(id, End::Dropped(at));
    }

    /// Record that the operation was woken and is not polled any more.
    pub fn kept(&mut self, id: OpId) {
        self.finish(id, End::Kept);
    }

    /// Record that the operation is pending and nothing else can run.
    pub fn stuck(&mut self, id: OpId) {
        self.finish(id, End::Stuck);
    }

    fn since(&mut self, start: u64) -> Interval {
        Interval {
            start,
            end: self.now(),
        }
    }

    fn finish(&mut self, id: OpId, end: End<R>) {
        let record = &mut self.records[id.0];
        assert!(matches!(record.end, End::Open), "operation ended twice");
        record.end = end;
    }
}

impl<O: Debug, R: Debug> fmt::Display for History<O, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (id, record) in self.records.iter().enumerate() {
            write!(f, "  #{id} {:?}:", record.op)?;
            for poll in record.pending.iter().take(8) {
                let woken = if poll.woken { "woken, " } else { "" };
                write!(f, " {woken}pending {}-{};", poll.at.start, poll.at.end)?;
            }
            if let Some(more) = record.pending.len().checked_sub(8).filter(|&n| n > 0) {
                write!(f, " and {more} more polls;")?;
            }
            match &record.end {
                End::Ready(at, ret) => writeln!(f, " {ret:?} {}-{}", at.start, at.end)?,
                End::Dropped(at) => writeln!(f, " dropped {}-{}", at.start, at.end)?,
                End::Stuck => writeln!(f, " still pending when nothing could run")?,
                End::Kept => writeln!(f, " woken and only kept")?,
                End::Open => writeln!(f, " not finished")?,
            }
        }
        Ok(())
    }
}
