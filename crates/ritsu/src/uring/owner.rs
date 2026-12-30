//! One SQ and CQ owner. No SQPOLL, multishot or CQE skip.
use super::*;
use crate::channel::TrySendError;
use crate::files::isolate;
use io_uring::{opcode, types, IoUring};
use std::os::fd::AsRawFd;
#[path = "../ring_steps.rs"]
mod ring_steps;
use ring_steps::{
    advance_marker, after_drain, backup_step, can_fence, claim_completion, consumed_prefix,
    data_index, stage_one, withdraw, witnessed, Marker,
};
#[cfg(test)]
use ring_steps::{data_tag, replacement_due};
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
#[path = "../flight_pair.rs"]
mod flight_pair;
use flight_pair::{hold_pair, resolve_slot, thaw_pair};
#[path = "../active_count.rs"]
mod active_count;
use active_count::claim_active;
#[path = "../drain_steps.rs"]
mod drain_steps;
use drain_steps::{
    claim_batch, frozen_cut, observe_marker, pending_prefix, retire_prefix, return_suffix,
};
count_steps!(rust_items);
include!("../freeze_steps.rs");
freeze_steps!(rust_items);
use crate::files::submission_steps::plan;
include!("../reaper_steps.rs");
reaper_steps!(rust_items);

// Unknown kernel ownership on fatal error or unwind must never lead
// to early reuse. Only the file and bytes are retained on that path.
#[path = "recovery_steps.rs"]
mod recovery_steps;
pub(super) type Flight = recovery_steps::Loan<File, Storage, Reply<Completion<Storage>>>;
impl Request {
    pub(super) fn prepare(self, token: u64) -> Option<Flight> {
        let Self {
            kind,
            file,
            offset,
            buffer,
            reply,
        } = self;
        let (buffer, write) = match route_buffer(reply.start(), matches!(kind, Kind::Write), buffer)
        {
            Transfer::Cancelled(buffer) => {
                let buffer = crate::fs::release_descriptor(file, buffer);
                reply.complete(Completion {
                    buffer,
                    result: Err(io::ErrorKind::Interrupted.into()),
                });
                return None;
            }
            Transfer::Empty(buffer) => {
                let buffer = crate::fs::release_descriptor(file, buffer);
                reply.complete(Completion {
                    buffer,
                    result: Ok(0),
                });
                return None;
            }
            Transfer::Read(buffer, _) => (buffer, false),
            Transfer::Write(buffer) => (buffer, true),
        };
        Some(Flight {
            data: hold_pair(file, buffer),
            reply: Some(reply),
            offset,
            write,
            token,
        })
    }
}
impl Flight {
    #[allow(unsafe_code)]
    fn publish(&mut self, ring: &mut IoUring) -> io::Result<()> {
        let (file, bytes) = &mut *self.data;
        let fd = types::Fd(file.as_raw_fd());
        let len = bytes.len();
        let entry = plan(bytes.as_mut_ptr(), len, self.offset, self.token, self.write)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let entry = if entry.write {
            opcode::Write::new(fd, entry.base, entry.len)
                .offset(entry.offset)
                .build()
        } else {
            opcode::Read::new(fd, entry.base, entry.len)
                .offset(entry.offset)
                .build()
        }
        .user_data(entry.token);
        // SAFETY: one single-shot operation over initialized bytes. The
        // table retains the file and Vec without accessing its allocation
        // until the final CQE or a successful drain. On-demand table growth
        // moves only handles: the SQ references the fd number and separate
        // byte allocation, never the Flight. Interrupts keep the same SQ.
        // Recovery retains unresolved kernel-visible storage.
        // Only drive publishes, once per generation of a vacant slot.
        unsafe { ring.submission().push(&entry) }
            .map_err(|_| io::Error::other("ring capacity invariant"))
    }
    fn finish(self, result: io::Result<usize>) {
        let (file, buffer) = thaw_pair(self.data);
        let buffer = crate::fs::release_descriptor(file, buffer);
        let (buffer, result) = checked_buffer(buffer, result, io::ErrorKind::InvalidData.into());
        if let Some(reply) = self.reply {
            isolate(|| reply.complete(Completion { result, buffer }));
        } else {
            // The returned pool permit may wake another user even after
            // the original observer disconnected.
            isolate(|| drop(buffer));
        }
    }
}
fn complete(batch: &mut [Option<Flight>], token: u64, rc: i32) -> io::Result<()> {
    finish_slot(claim_batch(batch, token, |flight| flight.token), rc)
}

fn complete_active(
    batch: &mut [Option<Flight>],
    token: u64,
    rc: i32,
    left: &mut usize,
) -> io::Result<()> {
    let claimed = claim_active(batch, token, |flight| flight.token, left);
    finish_slot(claimed, rc)
}

// Do not read ahead. Recovery owns any CQEs after the first invalid tag.
fn active_window(
    batch: &mut [Option<Flight>],
    entries: impl Iterator<Item = (u64, i32)>,
    left: &mut usize,
) -> io::Result<()> {
    for (token, rc) in entries {
        complete_active(batch, token, rc, left)?;
    }
    Ok(())
}

fn finish_slot(item: Option<Flight>, rc: i32) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid or duplicate CQE");
    let (flight, status) = resolve_slot(item, rc).ok_or_else(invalid)?;
    let result = status.map_err(io::Error::from_raw_os_error);
    flight.finish(result);
    Ok(())
}
#[path = "../stall_steps.rs"]
mod stall_steps;
use stall_steps::{reset_after_progress, stall_remaining};

struct Watch {
    limit: u64,
    last: std::time::Instant,
}
impl Watch {
    fn new(limit: u64) -> Self {
        Self {
            limit,
            last: std::time::Instant::now(),
        }
    }
}

fn enter(ring: &IoUring, watch: Option<&Watch>) -> io::Result<usize> {
    let Some(watch) = watch else {
        return ring.submit_and_wait(1);
    };
    let elapsed = u64::try_from(watch.last.elapsed().as_nanos()).unwrap_or(u64::MAX);
    let left = stall_remaining(watch.limit, elapsed).ok_or(io::ErrorKind::TimedOut)?;
    let ts = types::Timespec::from(std::time::Duration::from_nanos(left));
    let args = types::SubmitArgs::new().timespec(&ts);
    match ring.submitter().submit_with_args(1, &args) {
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::TIME.raw_os_error()) => {
            Err(io::ErrorKind::TimedOut.into())
        }
        other => other,
    }
}

#[path = "refill.rs"]
mod refill;
use active_count::install;

// Payloads are protected by ManuallyDrop even if the driver unwinds.
// A final CQE, an unsubmitted slot or an acknowledged drain returns
// ownership. Never enter the kernel with an unconsumed data SQE.
fn drain_visible(ring: &mut IoUring, batch: &mut [Option<Flight>], consumed: usize) {
    for cqe in ring.completion() {
        // A corrupt or duplicate token cannot authorize a different slot.
        // The SQ tail is unreachable here, even for a fabricated CQE.
        let _ = complete(&mut batch[..consumed], cqe.user_data(), cqe.result());
    }
}

fn release_tail(batch: &mut [Option<Flight>], consumed: usize) {
    return_suffix(batch, consumed, |flight| {
        flight.finish(Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "request never submitted",
        )));
    });
}

impl Recovery {
    fn claim_drainer(&self, owner: RecoveryOwner) {
        let mut progress = self.0.status.lock().unwrap();
        progress.drainer = Some(thread::current().id());
        if let Some(entry) = progress.details.as_mut() {
            entry.owner = Some(owner);
        }
    }

    fn record(
        &self,
        batch: &[Option<Flight>],
        consumed: usize,
        deferred: bool,
        drain_armed: bool,
        retired_by_drain: usize,
    ) -> usize {
        let unresolved = outstanding(batch);
        self.report(RecoveryStatus {
            batch: batch.len(),
            consumed,
            unresolved,
            deferred,
            drain_armed,
            retired_by_drain,
        });
        unresolved
    }
}

type Reaper = Box<dyn FnOnce() + Send>;
fn spawn_reaper(work: Reaper) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("ritsu-cq-reaper".into())
        .spawn(work)
}

fn recover(ring: IoUring, batch: Vec<Option<Flight>>, entered: bool, recovery: Recovery) {
    recover_with(ring, batch, entered, recovery, spawn_reaper);
}

fn recover_with(
    mut ring: IoUring,
    batch: Vec<Option<Flight>>,
    entered: bool,
    recovery: Recovery,
    spawn: impl FnOnce(Reaper) -> io::Result<thread::JoinHandle<()>>,
) {
    // With no SQPOLL, the kernel consumes SQEs synchronously during
    // enter. The freshly borrowed SQ loads its head with Acquire. All
    // entries were published before the first enter, or none were entered.
    let pending = if entered { ring.submission().len() } else { 0 };
    let consumed = frozen_cut(batch.len(), entered, pending);
    recover_slots(ring, batch, consumed, recovery, spawn);
}

fn recover_slots(
    mut ring: IoUring,
    mut batch: Vec<Option<Flight>>,
    consumed: usize,
    recovery: Recovery,
    spawn: impl FnOnce(Reaper) -> io::Result<thread::JoinHandle<()>>,
) {
    use std::time::{Duration, Instant};
    recovery.record(&batch, consumed, false, false, 0);
    drain_visible(&mut ring, &mut batch, consumed);
    if pending_prefix(&batch, consumed) {
        // Linux 6.0+. Unsupported, timed out and successful cancellation
        // all require the same CQE check. Never infer quiescence here.
        let _ = ring.submitter().register_sync_cancel(
            Some(types::Timespec::new().nsec(20_000_000)),
            types::CancelBuilder::any(),
        );
        let start = Instant::now();
        loop {
            drain_visible(&mut ring, &mut batch, consumed);
            if !pending_prefix(&batch, consumed) || start.elapsed() >= Duration::from_millis(80) {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    // No data SQE can be entered from here. The unsubmitted suffix is safe
    // to return, even if the consumed prefix needs a late CQE.
    release_tail(&mut batch, consumed);
    if recovery.record(&batch, consumed, false, false, 0) == 0 {
        return;
    }
    let _ = defer(ring, batch, consumed, recovery, spawn);
}

// An empty frozen SQ is essential. A marker behind an unentered suffix
// would execute writes that recovery already returned to the caller.
#[allow(unsafe_code)]
fn queue_marker(ring: &mut IoUring, total: usize, consumed: usize) -> Marker {
    let mut sq = ring.submission();
    if !can_fence(total, consumed, sq.len()) {
        return Marker::Absent;
    }
    let marker = opcode::Nop::new()
        .build()
        .flags(io_uring::squeue::Flags::IO_DRAIN)
        .user_data(u64::MAX);
    // SAFETY: NOP references no descriptor or user memory. The exclusive
    // ring owner has stopped all data submission and observed an empty SQ.
    if unsafe { sq.push(&marker) }.is_err() {
        return Marker::Absent;
    }
    Marker::Queued
}

// Retry only the marker already present. A failed enter can still
// consume it. Observe the SQ head before interpreting any marker CQE.
fn submit_marker(
    ring: &mut IoUring,
    marker: Marker,
    enter: impl FnOnce(&mut IoUring) -> io::Result<usize>,
) -> Marker {
    let pending = ring.submission().len();
    advance_marker(marker, pending, || {
        let _ = enter(ring);
        ring.submission().len()
    })
}

fn reap_visible(
    ring: &mut IoUring,
    batch: &mut [Option<Flight>],
    consumed: usize,
    armed: bool,
    #[cfg(test)] monitor: &Recovery,
) -> usize {
    // Tests can hold a real data CQE across the disconnect boundary.
    // Dispatch before a marker so this slot counts as a data completion.
    #[cfg(test)]
    {
        let held = monitor.0.delayed_data.lock().unwrap().take();
        if let Some((token, rc)) = held {
            complete(&mut batch[..consumed], token, rc).unwrap();
        }
    }
    reap_window(
        &mut batch[..consumed],
        armed,
        ring.completion().map(|cqe| (cqe.user_data(), cqe.result())),
        #[cfg(test)]
        monitor,
    )
}

fn reap_window(
    prefix: &mut [Option<Flight>],
    armed: bool,
    events: impl Iterator<Item = (u64, i32)>,
    #[cfg(test)] monitor: &Recovery,
) -> usize {
    #[cfg(test)]
    let events = events.filter(|&(tag, rc)| {
        !witnessed(armed, tag, rc)
            || !monitor
                .0
                .hide_first_drain
                .swap(false, std::sync::atomic::Ordering::SeqCst)
    });
    let mut events = events;
    recovery_steps::reap(
        prefix,
        armed,
        &mut events,
        |flight, rc| {
            let _ = finish_slot(Some(flight), rc);
        },
        release_drained,
    )
}

// Only the disconnected reaper can dispose of a flight without a result.
fn release_drained(flight: Flight) {
    isolate(|| {
        let (file, buffer) = thaw_pair(flight.data);
        drop(crate::fs::release_descriptor(file, buffer));
    });
}

#[cfg(test)]
fn retire_drained(prefix: &mut [Option<Flight>], confirmed: bool) -> usize {
    retire_prefix(prefix, confirmed, release_drained)
}

// The original arm remains valid while issuing one redundant NOP.
// Either successful marker covers exactly the same frozen prefix.
struct BackupDrain {
    #[cfg(test)]
    interrupt_next: bool,
    scans: u8,
    marker: Marker,
}
impl BackupDrain {
    fn new() -> Self {
        Self {
            #[cfg(test)]
            interrupt_next: false,
            scans: 5,
            marker: Marker::Absent,
        }
    }
    fn advance(&mut self, ring: &mut IoUring, total: usize, consumed: usize, first: Marker) {
        self.marker = backup_step(first, self.marker, &mut self.scans, |prior| {
            let marker = if matches!(prior, Marker::Absent) {
                queue_marker(ring, total, consumed)
            } else {
                prior
            };
            if matches!(marker, Marker::Queued) {
                submit_marker(ring, marker, |r| {
                    #[cfg(test)]
                    if std::mem::take(&mut self.interrupt_next) {
                        assert_eq!(r.submission().len(), 1);
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    r.submit()
                })
            } else {
                marker
            }
        });
    }
}

fn defer(
    mut ring: IoUring,
    mut batch: Vec<Option<Flight>>,
    consumed: usize,
    recovery: Recovery,
    spawn: impl FnOnce(Reaper) -> io::Result<thread::JoinHandle<()>>,
) -> io::Result<thread::JoinHandle<()>> {
    recovery.record(&batch, consumed, true, false, 0);
    // Disconnect observers now, before moving the ring to the reaper.
    // Closing a reply cannot release the allocation or descriptor.
    recovery_steps::disconnect(&mut batch, |reply| isolate(|| drop(reply)));
    // Establish the receiver before moving ownership to a new thread.
    // On resource exhaustion, the existing owner continues the drain.
    handoff(
        move |owner| {
            recovery.claim_drainer(owner);
            drain_visible(&mut ring, &mut batch, consumed);
            if !pending_prefix(&batch, consumed) {
                recovery.record(&batch, consumed, true, false, 0);
                return;
            }
            let mut marker = queue_marker(&mut ring, batch.len(), consumed);
            marker = submit_marker(&mut ring, marker, |r| r.submit());
            // The suffix is empty. Reuse the local scan, never a monitor
            // snapshot that another thread could observe out of date.
            let mut unresolved =
                recovery.record(&batch, consumed, true, matches!(marker, Marker::Armed), 0);
            let mut backup = BackupDrain::new();
            #[cfg(test)]
            {
                backup.interrupt_next = recovery
                    .0
                    .hide_first_drain
                    .load(std::sync::atomic::Ordering::SeqCst);
            }
            while unresolved != 0 {
                thread::sleep(std::time::Duration::from_millis(20));
                if matches!(marker, Marker::Queued) {
                    marker = submit_marker(&mut ring, marker, |r| r.submit());
                }
                let retired = reap_visible(
                    &mut ring,
                    &mut batch,
                    consumed,
                    matches!(marker, Marker::Armed),
                    #[cfg(test)]
                    &recovery,
                );
                unresolved = outstanding(&batch);
                if unresolved != 0 {
                    backup.advance(&mut ring, batch.len(), consumed, marker);
                }
                recovery.observe(
                    RecoveryStatus {
                        batch: batch.len(),
                        consumed,
                        unresolved,
                        deferred: true,
                        drain_armed: matches!(marker, Marker::Armed),
                        retired_by_drain: retired,
                    },
                    Some(backup.marker != Marker::Absent),
                );
            }
        },
        spawn,
    )
}

fn handoff<F>(
    work: F,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<thread::JoinHandle<()>>,
) -> io::Result<thread::JoinHandle<()>>
where
    F: FnOnce(RecoveryOwner) + Send + 'static,
{
    let (tx, rx) = crate::channel::bounded::<F>(1);
    let worker = spawn(Box::new(move || {
        if let Ok(work) = rx.recv_blocking() {
            work(RecoveryOwner::Reaper);
        }
    }));
    match worker {
        Ok(worker) => {
            if let Some(local) = fallback(tx.try_send(work)) {
                local(RecoveryOwner::HandoffFailed);
            }
            Ok(worker)
        }
        Err(error) => {
            work(RecoveryOwner::SpawnFailed(error.kind()));
            Err(error)
        }
    }
}

fn stage(
    batch: &mut Vec<Option<Flight>>,
    incoming: &mut std::collections::VecDeque<Request>,
    epoch: u64,
) -> io::Result<()> {
    // Start dense only after the previous live set reached zero. Refill
    // grows the table separately, without compacting any occupied slots.
    debug_assert!(batch.iter().all(Option::is_none));
    batch.clear();
    if batch.capacity() == 0 && incoming.len() == 1 {
        batch.reserve_exact(1);
    } else {
        batch.reserve(incoming.len());
    }
    for request in incoming.drain(..) {
        if !stage_one(batch, epoch, |tag| request.prepare(tag)) {
            return Err(io::Error::other("ring token space exhausted"));
        }
    }
    Ok(())
}

pub(super) fn drive(
    mut ring: IoUring,
    inbox: Inbox<Request>,
    recovery: Recovery,
    stall_ns: Option<u64>,
    reserve: usize,
    depth: usize,
    wake: Arc<Wake>,
) -> io::Result<()> {
    let mut batch = Vec::with_capacity(reserve);
    let mut state = refill::Refill {
        depth,
        wake,
        epoch: 0,
        entered: false,
        sparse: false,
        journal: Vec::with_capacity(reserve),
    };
    let mut incoming = std::collections::VecDeque::with_capacity(reserve);
    while inbox.recv_batch_blocking(&mut incoming).is_ok() {
        state.entered = false;
        state.sparse = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            stage(&mut batch, &mut incoming, state.epoch)?;
            state.epoch += 1;
            state.run(&mut ring, &inbox, &mut batch, stall_ns)
        }))
        .unwrap_or_else(|_| Err(io::Error::other("ring batch panicked")));
        if let Err(err) = result {
            let frozen = freeze(inbox, batch);
            state.freeze(ring, frozen, recovery);
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(all(test, not(miri)))]
#[path = "owner_properties.rs"]
mod owner_properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalExecutor;
    #[test]
    fn frozen_batch_returns_each_live_slot_to_one_destination() {
        use std::cell::Cell;
        let n = if cfg!(miri) { 3 } else { 8 };
        for pending in (0..=n + 1).chain([usize::MAX]) {
            for entered in [false, true] {
                let cut = frozen_cut(n, entered, pending);
                assert_eq!(
                    cut,
                    if entered {
                        n.checked_sub(pending).unwrap_or(n)
                    } else {
                        0
                    }
                );
                for mask in 0..1usize << n {
                    let mut slots: Vec<_> = (0..n)
                        .map(|i| (mask & (1 << i) != 0).then_some(i))
                        .collect();
                    let tail = Cell::new(0usize);
                    let terminal = Cell::new(0usize);
                    let record = |seen: &Cell<usize>, i: usize| {
                        let bit = 1usize << i;
                        assert_eq!(seen.get() & bit, 0);
                        seen.set(seen.get() | bit);
                    };
                    return_suffix(&mut slots, cut, |i| record(&tail, i));
                    return_suffix(&mut slots, cut, |_| panic!("suffix returned twice"));
                    let prefix = &mut slots[..cut];
                    assert_eq!(
                        retire_prefix(prefix, false, |_| panic!("missing witness")),
                        0
                    );
                    let retired = retire_prefix(prefix, true, |i| record(&terminal, i));
                    assert_eq!(
                        retire_prefix(prefix, true, |_| panic!("duplicate drain")),
                        0
                    );
                    let consumed = mask & ((1 << cut) - 1);
                    assert_eq!(terminal.get(), consumed);
                    assert_eq!(retired, consumed.count_ones() as usize);
                    assert_eq!(tail.get(), mask ^ consumed);
                    assert!(slots.iter().all(Option::is_none));
                }
            }
        }
    }
    #[test]
    fn submission_uses_only_the_initialized_extent() {
        let mut bytes = Vec::with_capacity(64);
        bytes.resize(5, 1u8);
        let p = bytes.as_mut_ptr();
        for write in [false, true] {
            let e = plan(p, bytes.len(), i64::MAX as u64, 77, write).unwrap();
            assert_eq!(
                (e.base, e.len, e.offset, e.token, e.write),
                (p, 5, i64::MAX as u64, 77, write)
            );
            assert!(plan(p, 0, 0, 77, write).is_none());
            assert!(plan(p, i32::MAX as usize + 1, 0, 77, write).is_none());
            assert!(plan(p, 5, i64::MAX as u64 + 1, 77, write).is_none());
            assert!(plan(p, 5, 0, u64::MAX, write).is_none());
        }
    }

    #[test]
    fn staging_reuses_peak_storage_and_compacts_cancellations() {
        let (handle, rx) = Handle::pair(256);
        let mut incoming = std::collections::VecDeque::new();
        let mut batch = Vec::new();
        let ex = LocalExecutor::new();
        let mut peak = 0;
        for (epoch, width) in [1, 17, 2, 17].into_iter().enumerate() {
            let mut ops = Vec::new();
            for n in 0..width {
                let op = handle
                    .read_at(File::open("/dev/null").unwrap(), vec![n; 4], 0)
                    .unwrap();
                if n % 3 == 1 {
                    assert!(op.cancel());
                }
                ops.push(op);
            }
            rx.recv_batch_blocking(&mut incoming).unwrap();
            stage(&mut batch, &mut incoming, epoch as u64).unwrap();
            if epoch == 0 {
                assert!(batch.capacity() < 256);
            }
            if epoch == 1 {
                peak = batch.capacity();
            }
            if epoch > 1 {
                assert_eq!(batch.capacity(), peak);
            }
            assert!(incoming.is_empty());
            let mut remaining = batch.len();
            for slot in (0..batch.len()).rev() {
                complete_active(
                    &mut batch,
                    data_tag(epoch as u64, slot).unwrap(),
                    0,
                    &mut remaining,
                )
                .unwrap();
            }
            assert_eq!(remaining, 0);
            for (n, op) in ops.into_iter().enumerate() {
                let out = ex.run_until(op).unwrap();
                assert_eq!(out.buffer, vec![n as u8; 4]);
                if n % 3 == 1 {
                    assert_eq!(out.result.unwrap_err().kind(), io::ErrorKind::Interrupted);
                } else {
                    assert_eq!(out.result.unwrap(), 0);
                }
            }
            assert_eq!(handle.permits.available_permits(), 256);
        }
    }

    #[test]
    fn final_epoch_drains_and_exhaustion_returns_every_unstarted_loan() {
        let n = if cfg!(miri) { 2 } else { 256 };
        let (handle, rx) = Handle::pair(n);
        let pool = crate::io::BufferPool::new(n, 4).unwrap();
        let ex = LocalExecutor::new();
        let mut batch = Vec::new();
        let mut incoming = std::collections::VecDeque::new();
        let exhausted = u64::MAX / 256;
        for epoch in [exhausted - 1, exhausted] {
            let mut ops = Vec::with_capacity(n);
            for _ in 0..n {
                let loan = pool.try_acquire().unwrap();
                ops.push(
                    handle
                        .read_pooled(File::open("/dev/null").unwrap(), loan, 0)
                        .map_err(|e| e.error)
                        .unwrap(),
                );
            }
            assert!(pool.try_acquire().is_none());
            rx.recv_batch_blocking(&mut incoming).unwrap();
            let prepared = stage(&mut batch, &mut incoming, epoch);
            assert!(incoming.is_empty());
            if epoch < exhausted {
                prepared.unwrap();
                let mut left = n;
                assert!(complete_active(&mut batch, u64::MAX, 0, &mut left).is_err());
                assert_eq!(left, n);
                for slot in (0..n).rev() {
                    let tag = data_tag(epoch, slot).unwrap();
                    complete_active(&mut batch, tag, 0, &mut left).unwrap();
                    assert!(complete_active(&mut batch, tag, 0, &mut left).is_err());
                    assert_eq!(left, slot);
                }
                for op in ops {
                    assert_eq!(ex.run_until(op).unwrap().result.unwrap(), 0);
                }
            } else {
                assert_eq!(prepared.unwrap_err().kind(), io::ErrorKind::Other);
                assert!(batch.is_empty());
                for op in ops {
                    assert_eq!(
                        ex.run_until(op).err().unwrap().kind(),
                        io::ErrorKind::BrokenPipe
                    );
                }
            }
            assert_eq!(handle.permits.available_permits(), n);
            let recovered: Vec<_> = (0..n).map(|_| pool.try_acquire().unwrap()).collect();
            assert_eq!(recovered.len(), n);
        }
    }

    #[test]
    fn completion_status_preserves_extent_or_errno() {
        for rc in [i32::MIN, i32::MIN + 1, -4095, -1, 0, 1, i32::MAX] {
            let expected = if rc < 0 {
                Err(rc.saturating_neg())
            } else {
                Ok(rc as usize)
            };
            assert_eq!(resolve_slot(Some(7), rc), Some((7, expected)));
            assert_eq!(resolve_slot::<usize>(None, rc), None);
        }
    }

    #[test]
    fn reordered_completion_returns_each_buffer_once() {
        let (handle, rx) = Handle::pair(2);
        let mut jobs = vec![];
        let mut ops = vec![];
        for id in 0..2 {
            let bytes = vec![id as u8; 4];
            let address = bytes.as_ptr();
            let op = handle
                .read_at(File::open("/dev/null").unwrap(), bytes, 0)
                .unwrap();
            jobs.push(rx.try_recv().unwrap().prepare(id));
            ops.push((op, address));
        }
        let mut left = jobs.len();
        assert!(complete_active(&mut jobs, 9, 0, &mut left).is_err());
        assert!(complete_active(&mut jobs, 257, 0, &mut left).is_err());
        assert_eq!(left, 2);
        complete_active(&mut jobs, 1, -5, &mut left).unwrap();
        assert_eq!(left, 1);
        assert!(complete_active(&mut jobs, 1, 1, &mut left).is_err());
        assert_eq!(left, 1);
        complete_active(&mut jobs, 0, 5, &mut left).unwrap();
        assert_eq!(left, 0);
        assert!(complete_active(&mut jobs, 0, 0, &mut left).is_err());
        assert_eq!(left, 0);
        let ex = LocalExecutor::new();
        for (i, (op, address)) in ops.into_iter().enumerate() {
            let out = ex.run_until(op).unwrap();
            assert_eq!(address, out.buffer.as_ptr());
            assert_eq!(out.buffer, vec![i as u8; 4]);
            let e = out.result.unwrap_err();
            if i == 0 {
                assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            } else {
                assert_eq!(e.raw_os_error(), Some(5));
            }
        }
        assert_eq!(handle.permits.available_permits(), 2);
    }

    #[test]
    fn pool_callback_cannot_await_its_own_retirement() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::task::{Wake, Waker};
        struct Probe(Driver, AtomicBool);
        impl Wake for Probe {
            fn wake(self: Arc<Self>) {
                let mut cx = Context::from_waker(Waker::noop());
                let result = std::pin::pin!(self.0.drain()).poll(&mut cx);
                self.1.store(
                    matches!(result, Poll::Ready(Err(e)) if e.kind()==io::ErrorKind::WouldBlock),
                    Ordering::Release,
                );
            }
        }
        for marker in [false, true] {
            let pool = crate::io::BufferPool::new(1, 8).unwrap();
            let (handle, rx) = Handle::pair(1);
            let op = handle
                .read_pooled(
                    File::open("/dev/null").unwrap(),
                    pool.try_acquire().unwrap(),
                    0,
                )
                .unwrap();
            let mut job = rx.try_recv().unwrap().prepare(0).unwrap();
            drop(job.reply.take());
            drop(op);
            let mut batch = [Some(job)];
            let recovery = Recovery::default();
            recovery.record(&batch, 1, true, marker, 0);
            recovery.claim_drainer(RecoveryOwner::Reaper);
            let probe = Arc::new(Probe(
                Driver {
                    handle,
                    worker: None,
                    recovery: recovery.clone(),
                },
                AtomicBool::new(false),
            ));
            let waker = Waker::from(probe.clone());
            {
                let mut waiter = std::pin::pin!(pool.acquire());
                assert!(waiter
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                if marker {
                    assert_eq!(retire_drained(&mut batch, true), 1);
                } else {
                    complete(&mut batch, 0, 8).unwrap();
                }
                assert!(probe.1.load(Ordering::Acquire));
                assert_eq!(recovery.snapshot().unwrap().unresolved, 1);
            }
            assert_eq!(pool.available(), 1);
            assert_eq!(
                recovery.record(&batch, 1, true, marker, usize::from(marker)),
                0
            );
        }
    }

    #[test]
    fn panicking_pool_waiter_cannot_strand_other_flights() {
        use std::task::{Wake, Waker};
        struct Fault;
        impl Wake for Fault {
            fn wake(self: Arc<Self>) {
                struct Payload;
                impl Drop for Payload {
                    fn drop(&mut self) {
                        panic!("secondary callback fault");
                    }
                }
                std::panic::panic_any(Payload)
            }
        }
        for marker in [true, false] {
            let pool = crate::io::BufferPool::new(2, 16).unwrap();
            let (handle, rx) = Handle::pair(2);
            let mut batch = Vec::new();
            for id in 0..2 {
                let op = handle
                    .read_pooled(
                        File::open("/dev/null").unwrap(),
                        pool.try_acquire().unwrap(),
                        0,
                    )
                    .unwrap();
                let mut flight = rx.try_recv().unwrap().prepare(id).unwrap();
                drop(flight.reply.take());
                drop(op);
                batch.push(Some(flight));
            }
            {
                let mut waiter = std::pin::pin!(pool.acquire());
                let waker = Waker::from(Arc::new(Fault));
                assert!(waiter
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending());
                assert_eq!(retire_drained(&mut batch, false), 0);
                assert_eq!(pool.available(), 0);
                if marker {
                    complete(&mut batch, 0, 0).unwrap();
                    assert_eq!(retire_drained(&mut batch, true), 1);
                    assert_eq!(retire_drained(&mut batch, true), 0);
                } else {
                    complete(&mut batch, 0, 0).unwrap();
                    complete(&mut batch, 1, 0).unwrap();
                }
                assert!(batch.iter().all(Option::is_none));
                assert_eq!(pool.available(), 1);
            }
            assert_eq!(pool.available(), 2);
        }
    }

    #[test]
    fn active_replays_preserve_a_reissued_loan_and_the_live_peer() {
        let (pool, mut batch, epoch) = detached_boundary_pair();
        let mut left = outstanding(&batch);
        assert_eq!(left, 2);
        let tag = data_tag(epoch, 255).unwrap();
        complete_active(&mut batch, tag, i32::MIN, &mut left).unwrap();
        let mut reused = pool.try_acquire().unwrap();
        assert_eq!(&*reused, &[0; 16]);
        reused.fill(9);
        for invalid in [tag, data_tag(epoch - 1, 0).unwrap(), u64::MAX] {
            assert!(complete_active(&mut batch, invalid, 8, &mut left).is_err());
            assert_eq!(left, 1);
            assert_eq!(outstanding(&batch), 1);
            assert_eq!(pool.available(), 0);
            assert_eq!(&*reused, &[9; 16]);
        }
        let first = data_tag(epoch, 0).unwrap();
        complete_active(&mut batch, first, 3, &mut left).unwrap();
        assert_eq!(left, 0);
        assert_eq!(pool.available(), 1);
        assert_eq!(&*reused, &[9; 16]);
        drop(reused);
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn active_window_stops_before_a_later_valid_completion() {
        let (pool, mut batch, epoch) = detached_boundary_pair();
        let mut left = outstanding(&batch);
        let first = data_tag(epoch, 255).unwrap();
        let last = data_tag(epoch, 0).unwrap();
        let mut entries = [(first, 8), (first, 8), (last, 8)].into_iter();
        let error = active_window(&mut batch, &mut entries, &mut left).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(left, 1);
        assert_eq!(entries.len(), 1);
        assert_eq!(pool.available(), 1);
        let mut reused = pool.try_acquire().unwrap();
        reused.fill(11);

        let monitor = Recovery::default();
        assert_eq!(reap_window(&mut batch, false, entries, &monitor), 0);
        assert_eq!(outstanding(&batch), 0);
        assert_eq!(pool.available(), 1);
        assert_eq!(&*reused, &[11; 16]);
        drop(reused);
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn stale_batch_cannot_retire_a_reused_slot() {
        let (handle, rx) = Handle::pair(1);
        let pool = crate::io::BufferPool::new(1, 8).unwrap();
        let op = handle
            .read_pooled(
                File::open("/dev/null").unwrap(),
                pool.try_acquire().unwrap(),
                0,
            )
            .unwrap();
        let last = u64::MAX / 256 - 1;
        let tag = data_tag(last, 0).unwrap();
        let mut batch = [rx.try_recv().unwrap().prepare(tag)];
        for stale in [0, data_tag(last - 1, 0).unwrap(), u64::MAX] {
            assert!(complete(&mut batch, stale, 8).is_err());
            assert!(batch[0].is_some());
            assert!(pool.try_acquire().is_none());
        }
        complete(&mut batch, tag, 0).unwrap();
        let result = LocalExecutor::new().run_until(op).unwrap();
        assert_eq!(result.result.unwrap(), 0);
        drop(result.buffer);
        assert_eq!(pool.available(), 1);
        assert!(data_tag(last + 1, 0).is_none());
        assert!(data_tag(last, 256).is_none());
    }

    // The reserved NOP and the last data slot have the same low byte.
    // Keep a returned loan checked out while replaying both kinds of CQE.
    pub(super) fn detached_boundary_pair() -> (crate::io::BufferPool, Vec<Option<Flight>>, u64) {
        let (handle, rx) = Handle::pair(2);
        let pool = crate::io::BufferPool::new(2, 16).unwrap();
        let epoch = u64::MAX / 256 - 1;
        let mut batch: Vec<_> = (0..256).map(|_| None).collect();
        for index in [0, 255] {
            let mut bytes = pool.try_acquire().unwrap();
            bytes.fill(7);
            let op = handle
                .read_pooled(File::open("/dev/null").unwrap(), bytes, 0)
                .unwrap();
            let token = data_tag(epoch, index).unwrap();
            let mut flight = rx.try_recv().unwrap().prepare(token).unwrap();
            drop(flight.reply.take());
            assert_eq!(
                LocalExecutor::new().run_until(op).err().unwrap().kind(),
                io::ErrorKind::BrokenPipe
            );
            batch[index] = Some(flight);
        }
        assert_eq!(handle.permits.available_permits(), 2);
        (pool, batch, epoch)
    }

    #[test]
    fn drain_window_keeps_confirmation_and_dispatches_later_data_first() {
        let (pool, mut batch, epoch) = detached_boundary_pair();
        let monitor = Recovery::default();
        let stale = data_tag(epoch - 1, 255).unwrap();
        let first = [(u64::MAX, -5), (stale, 0)];
        assert_eq!(
            reap_window(&mut batch, true, first.into_iter(), &monitor),
            0
        );
        assert_eq!(pool.available(), 0);
        let tag = data_tag(epoch, 0).unwrap();
        let late = [(u64::MAX, 0), (tag, 0), (tag, 0), (u64::MAX, -5)];
        assert_eq!(reap_window(&mut batch, true, late.into_iter(), &monitor), 1);
        assert_eq!(outstanding(&batch), 0);
        assert_eq!(pool.available(), 2);
        assert_eq!(reap_window(&mut batch, true, late.into_iter(), &monitor), 0);
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn failed_drain_cannot_claim_slot_255_or_recycle_a_new_loan() {
        let (pool, mut batch, epoch) = detached_boundary_pair();
        let token = data_tag(epoch, 0).unwrap();
        complete(&mut batch, token, 0).unwrap();
        let mut reused = pool.try_acquire().unwrap();
        reused.fill(9);
        for (armed, tag, rc) in [
            (true, token, 0),
            (true, data_tag(epoch - 1, 255).unwrap(), 0),
            (false, u64::MAX, 0),
            (true, u64::MAX, -5),
        ] {
            assert!(!witnessed(armed, tag, rc));
            assert!(complete(&mut batch, tag, rc).is_err());
            assert_eq!(outstanding(&batch), 1);
            assert!(batch[255].is_some());
            assert!(pool.try_acquire().is_none());
        }
        assert_eq!(retire_drained(&mut batch, witnessed(true, u64::MAX, 0)), 1);
        assert_eq!(retire_drained(&mut batch, true), 0);
        let late = data_tag(epoch, 255).unwrap();
        assert!(complete(&mut batch, late, 0).is_err());
        assert_eq!(pool.available(), 1);
        assert_eq!(&*pool.try_acquire().unwrap(), &[0; 16]);
        assert_eq!(&*reused, &[9; 16]);
        drop(reused);
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn lost_reply_cannot_recycle_a_kernel_owned_lease() {
        let (handle, rx) = Handle::pair(1);
        let pool = crate::io::BufferPool::new(1, 16).unwrap();
        for marker in [false, true] {
            let mut bytes = pool.try_acquire().unwrap();
            let addr = bytes.as_ptr();
            bytes.fill(7);
            let op = handle
                .read_pooled(File::open("/dev/null").unwrap(), bytes, 0)
                .ok()
                .unwrap();
            let mut batch = [rx.try_recv().unwrap().prepare(0)];
            drop(batch[0].as_mut().unwrap().reply.take());
            assert_eq!(
                LocalExecutor::new().run_until(op).err().unwrap().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert_eq!(handle.permits.available_permits(), 1);
            assert!(pool.try_acquire().is_none());
            assert!(after_drain(&mut batch[0], false).is_none());
            if marker {
                let flight = after_drain(&mut batch[0], true).unwrap();
                drop(thaw_pair(flight.data));
            } else {
                complete(&mut batch, 0, -5).unwrap();
            }
            assert!(complete(&mut batch, 0, 0).is_err());
            let next = pool.try_acquire().unwrap();
            assert_eq!(addr, next.as_ptr());
            assert_eq!(&*next, &[0; 16]);
        }
    }

    #[test]
    fn late_success_after_owner_loss_reclaims_only_the_consumed_slot() {
        let (handle, rx) = Handle::pair(2);
        let mut batch = Vec::new();
        let mut operations = Vec::new();
        for token in 0..2 {
            let bytes = vec![token as u8; 16];
            let ptr = bytes.as_ptr();
            let op = handle
                .read_at(File::open("/dev/null").unwrap(), bytes, 0)
                .unwrap();
            batch.push(rx.try_recv().unwrap().prepare(token));
            operations.push((op, ptr));
        }
        let consumed = consumed_prefix(2, 1);
        release_tail(&mut batch, consumed);
        assert_eq!(handle.permits.available_permits(), 1);
        let ex = LocalExecutor::new();
        let (tail, ptr) = operations.pop().unwrap();
        let out = ex.run_until(tail).unwrap();
        assert_eq!(out.buffer.as_ptr(), ptr);
        assert_eq!(out.result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        let flight = batch[0].as_mut().unwrap();
        drop(flight.reply.take());
        let (lost, ptr) = operations.pop().unwrap();
        assert_eq!(
            ex.run_until(lost).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(handle.permits.available_permits(), 2);
        assert!(pending_prefix(&batch, consumed));
        assert_eq!(batch[0].as_ref().unwrap().data.1.as_ptr(), ptr);
        complete(&mut batch, 0, 8).unwrap();
        assert!(!pending_prefix(&batch, consumed));
        assert!(complete(&mut batch, 0, 8).is_err());
        assert_eq!(consumed_prefix(2, 3), 2);
    }

    #[cfg(not(miri))]
    #[test]
    fn native_loss_with_unentered_tail_never_replays_writes() -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        for (submitted, delayed) in [
            (0, None),
            (1, None),
            (2, None),
            (1, Some(false)),
            (1, Some(true)),
        ] {
            let mut ring = match IoUring::new(8) {
                Ok(ring) => ring,
                Err(e)
                    if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                        && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
                {
                    return Ok(())
                }
                Err(e) => return Err(e),
            };
            let path = std::env::temp_dir().join(format!("ritsu-loss-{}", std::process::id()));
            let file = File::create_new(&path)?;
            std::fs::remove_file(path)?;
            file.set_len(2)?;
            let (handle, rx) = Handle::pair(2);
            let mut batch = Vec::new();
            let mut operations = Vec::new();
            for token in 0..2 {
                let bytes = vec![token as u8 + 1];
                let ptr = bytes.as_ptr();
                let op = handle.write_at(file.try_clone()?, bytes, token).unwrap();
                let mut flight = rx.try_recv().unwrap().prepare(token).unwrap();
                flight.publish(&mut ring)?;
                batch.push(Some(flight));
                operations.push((op, ptr));
                if token + 1 == submitted {
                    assert_eq!(
                        ring.submit_and_wait(submitted as usize)?,
                        submitted as usize
                    );
                }
            }
            // Inject loss immediately before reading any available CQEs.
            // The frozen SQ still has the second write for a partial enter.
            let monitor = Recovery::default();
            assert!(monitor.snapshot().is_none());
            let owner = LocalExecutor::new();
            if let Some(denied) = delayed {
                // The second write is still queued. Hide the real first
                // completion until after observer disconnection. A marker
                // here would also execute the second write.
                let cqe = ring.completion().next().unwrap();
                assert_eq!((cqe.user_data(), cqe.result()), (0, 1));
                *monitor.0.delayed_data.lock().unwrap() = Some((cqe.user_data(), cqe.result()));
                file.write_all_at(&[7, 8], 0)?;
                recover_with(ring, batch, true, monitor.clone(), |work| {
                    if denied {
                        Err(io::ErrorKind::WouldBlock.into())
                    } else {
                        spawn_reaper(work)
                    }
                });
                owner
                    .run_until(crate::time::timeout(
                        std::time::Duration::from_secs(5),
                        monitor.wait_for_retirement(),
                    ))
                    .unwrap()
                    .unwrap();
                let details = monitor.details().unwrap();
                assert_eq!(
                    details.owner,
                    Some(if denied {
                        RecoveryOwner::SpawnFailed(io::ErrorKind::WouldBlock)
                    } else {
                        RecoveryOwner::Reaper
                    })
                );
                assert_eq!(
                    (details.initially_live, details.quarantined, details.scans),
                    (2, 1, 1)
                );
                assert!(!details.backup_queued);
            } else {
                recover(ring, batch, submitted != 0, monitor.clone());
            }
            let status = monitor.snapshot().unwrap();
            assert_eq!(status.batch, 2);
            assert_eq!(status.consumed, submitted as usize);
            assert_eq!(status.unresolved, 0);
            assert_eq!(status.deferred, delayed.is_some());
            assert!(!status.drain_armed);
            assert_eq!(
                status.retirement(),
                Some(Retirement {
                    unsubmitted: 2 - status.consumed,
                    completed_by_cqe: status.consumed,
                    retired_by_drain: 0
                })
            );
            let mut actual = [0u8; 2];
            file.read_exact_at(&mut actual, 0)?;
            for (id, (op, ptr)) in operations.into_iter().enumerate() {
                if delayed.is_some() && id == 0 {
                    assert_eq!(
                        owner.run_until(op).err().unwrap().kind(),
                        io::ErrorKind::BrokenPipe
                    );
                    assert_eq!(actual, [7, 8]);
                    continue;
                }
                let out = owner.run_until(op)?;
                assert_eq!(out.buffer.as_ptr(), ptr);
                if id < submitted as usize {
                    assert_eq!(out.result?, 1);
                    assert_eq!(actual[id], id as u8 + 1);
                } else {
                    assert_eq!(out.result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
                    assert_eq!(actual[id], if delayed.is_some() { 8 } else { 0 });
                }
            }
            assert_eq!(handle.permits.available_permits(), 2);
        }
        Ok(())
    }

    #[cfg(not(miri))]
    #[test]
    fn native_reaper_closes_descriptor_after_abandoned_reply() -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let mut ring = match IoUring::new(8) {
            Ok(r) => r,
            Err(e)
                if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                    && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        let path = std::env::temp_dir().join(format!("ritsu-reaper-{}", std::process::id()));
        let file = File::create_new(&path)?;
        std::fs::remove_file(&path)?;
        let fd = format!("/proc/self/fd/{}", file.as_raw_fd());
        let original = std::fs::read_link(&fd)?;
        let (handle, rx) = Handle::pair(1);
        let op = handle.write_at(file, vec![7; 4096], 0).unwrap();
        let mut job = rx.try_recv().unwrap().prepare(0).unwrap();
        job.publish(&mut ring)?;
        assert_eq!(ring.submit()?, 1);
        // Force the late-CQE path without relying on filesystem timing.
        let monitor = Recovery::default();
        let reaper = defer(ring, vec![Some(job)], 1, monitor.clone(), spawn_reaper)?;
        let out = LocalExecutor::new().run_until(op);
        assert_eq!(out.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(handle.permits.available_permits(), 1);
        reaper.join().unwrap();
        let status = monitor.snapshot().unwrap();
        assert!(status.deferred);
        assert_eq!(status.unresolved, 0);
        assert_ne!(std::fs::read_link(fd).ok(), Some(original));
        Ok(())
    }

    #[test]
    fn failed_owner_rejects_queue_before_any_reaping() {
        let (handle, inbox) = Handle::pair(2);
        let pool = crate::io::BufferPool::new(2, 8).unwrap();
        let read = || {
            handle
                .read_pooled(
                    File::open("/dev/null").unwrap(),
                    pool.try_acquire().unwrap(),
                    0,
                )
                .unwrap()
        };
        let first = read();
        let job = inbox.try_recv().unwrap().prepare(0).unwrap();
        let queued = read();
        let mut batch = freeze(inbox, [Some(job)]);
        assert!(handle.tx.is_closed());
        assert_eq!(pool.available(), 1);
        assert_eq!(handle.permits.available_permits(), 1);
        let ex = LocalExecutor::new();
        assert_eq!(
            ex.run_until(queued).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(!first.cancel());
        complete(&mut batch, 0, 0).unwrap();
        drop(ex.run_until(first).unwrap());
        assert_eq!(pool.available(), 2);
        assert_eq!(handle.permits.available_permits(), 2);
    }

    #[test]
    fn disconnected_reaper_returns_the_exact_loan_to_the_owner() {
        let pool = crate::io::BufferPool::new(1, 8).unwrap();
        let loan = pool.try_acquire().unwrap();
        let address = loan.as_ptr();
        let owner = thread::current().id();
        let ran = Arc::new(std::sync::OnceLock::new());
        let mark = ran.clone();
        let worker = handoff(
            move |route| {
                assert_eq!(route, RecoveryOwner::HandoffFailed);
                assert_eq!(thread::current().id(), owner);
                mark.set(()).unwrap();
                drop(loan);
            },
            |task| {
                // Simulate successful spawn followed by exit before receive.
                drop(task);
                thread::Builder::new().spawn(|| {})
            },
        )
        .unwrap();
        worker.join().unwrap();
        assert!(ran.get().is_some());
        assert_eq!(pool.available(), 1);
        assert_eq!(pool.try_acquire().unwrap().as_ptr(), address);
    }

    #[test]
    fn failed_thread_creation_keeps_ownership_on_caller() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = Arc::new(AtomicUsize::new(0));
        let probe = count.clone();
        let owner = thread::current().id();
        let error = handoff(
            move |route| {
                assert_eq!(route, RecoveryOwner::SpawnFailed(io::ErrorKind::WouldBlock));
                assert_eq!(thread::current().id(), owner);
                probe.fetch_add(1, Ordering::Relaxed);
            },
            |_| Err(io::Error::from(io::ErrorKind::WouldBlock)),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn retirement_requires_a_successful_armed_marker() {
        let mut scans = BackupDrain::new().scans;
        assert!(!replacement_due(false, &mut scans));
        assert_eq!(
            (0..100)
                .filter(|_| replacement_due(true, &mut scans))
                .count(),
            1
        );
        let mut slot = Some(Box::new(19u64));
        assert!(!can_fence(2, 1, 0));
        assert!(!can_fence(2, 2, 1));
        assert!(can_fence(2, 2, 0));
        for (armed, token, rc) in [
            (false, u64::MAX, 0),
            (true, 0, 0),
            (true, u64::MAX, -1),
            (true, u64::MAX, 1),
        ] {
            assert!(after_drain(&mut slot, witnessed(armed, token, rc)).is_none());
        }
        assert_eq!(
            *after_drain(&mut slot, witnessed(true, u64::MAX, 0)).unwrap(),
            19
        );
        assert!(after_drain(&mut slot, true).is_none());
    }

    #[cfg(not(miri))]
    #[test]
    fn native_stalled_completion_enters_recovery() -> io::Result<()> {
        stalled_write(0, false, Fault::Missing)
    }

    #[cfg(not(miri))]
    #[test]
    fn native_concurrent_stall_latency() -> io::Result<()> {
        if std::env::var_os("RITSU_REQUIRE_URING").is_none() {
            return Ok(());
        }
        for denied in [false, true] {
            let workers: Vec<_> = (1..=4)
                .map(|lane| {
                    thread::spawn(move || {
                        let mut samples = Vec::new();
                        for _ in 0..8 {
                            let start = std::time::Instant::now();
                            stalled_write(lane, denied, Fault::Missing)?;
                            samples.push(start.elapsed().as_micros());
                        }
                        Ok::<_, io::Error>(samples)
                    })
                })
                .collect();
            let mut times = Vec::new();
            for worker in workers {
                times.extend(worker.join().unwrap()?);
            }
            times.sort_unstable();
            eprintln!(
                "native_stall spawn_denied={denied} lanes=4 samples={} p50_us={} max_us={}",
                times.len(),
                times[15],
                times[31]
            );
        }
        Ok(())
    }

    // The long test runs alone so process-wide descriptor and thread
    // counts are meaningful. Each wave pairs both ownership modes
    // with four missing-CQE and two delayed-CQE scenarios.
    #[cfg(not(miri))]
    #[test]
    fn native_double_loss_endurance() -> io::Result<()> {
        use std::time::{Duration, Instant};
        let seconds = std::env::var("RITSU_FAULT_SECONDS").map_or(0, |s| s.parse::<u64>().unwrap());
        if seconds > 0 {
            assert!(std::env::var_os("RITSU_REQUIRE_URING").is_some());
        }
        let before = if seconds > 0 {
            Some(resources()?)
        } else {
            None
        };
        let start = Instant::now();
        // Bound measurement storage independently of the soak length.
        // The last bin records all waves taking at least ten seconds.
        let mut bins = vec![0u64; 10_001];
        let mut waves = 0u64;
        let mut worst = Duration::ZERO;
        let mut class_worst = [Duration::ZERO; 4];
        loop {
            let round = Instant::now();
            thread::scope(|scope| -> io::Result<()> {
                let mut workers = Vec::new();
                for lane in 5..=10 {
                    workers.push(scope.spawn(move || {
                        let denied = lane % 2 == 0;
                        let delayed = lane >= 9;
                        let fault = if delayed {
                            Fault::Delayed
                        } else {
                            Fault::DoubleLoss
                        };
                        let started = Instant::now();
                        stalled_write(lane, denied, fault)?;
                        Ok::<_, io::Error>((
                            2 * usize::from(delayed) + usize::from(denied),
                            started.elapsed(),
                        ))
                    }));
                }
                for worker in workers {
                    let (class, time) = worker.join().unwrap()?;
                    class_worst[class] = class_worst[class].max(time);
                }
                Ok(())
            })?;
            let elapsed = round.elapsed();
            bins[elapsed.as_millis().min(10_000) as usize] += 1;
            worst = worst.max(elapsed);
            waves += 1;
            if waves.is_multiple_of(256) {
                eprintln!(
                    "fault_progress waves={waves} worst_ms={} resources={:?}",
                    worst.as_millis(),
                    resources()?
                );
            }
            if start.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
        }
        if let Some(expected) = before {
            crate::io::time::shutdown_idle_timer()?;
            let end = Instant::now();
            loop {
                let observed = resources()?;
                if observed.0 <= expected.0 && observed.1 <= expected.1 {
                    let quantile = |p: u64| {
                        let target = (u128::from(waves) * u128::from(p)).div_ceil(100);
                        let mut seen = 0u128;
                        bins.iter()
                            .position(|&count| {
                                seen += u128::from(count);
                                seen >= target
                            })
                            .unwrap()
                    };
                    eprintln!(
                        "wave_ms p50={} p95={} p99={} overflow={}",
                        quantile(50),
                        quantile(95),
                        quantile(99),
                        bins[10_000]
                    );
                    let [lost, fallback, delayed, delayed_fallback] =
                        class_worst.map(|t| t.as_millis());
                    eprintln!("fault_max_ms lost={lost} lost_denied={fallback} delayed={delayed} delayed_denied={delayed_fallback} delayed_requests={}",waves*2);
                    eprintln!("double_loss waves={waves} requests={} worst_ms={} elapsed_ms={} before={expected:?} after={observed:?}",waves*4,worst.as_millis(),start.elapsed().as_millis());
                    break;
                }
                assert!(
                    end.elapsed() < Duration::from_secs(5),
                    "resource growth {expected:?} to {observed:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }

    #[cfg(not(miri))]
    fn descriptor_count() -> io::Result<usize> {
        Ok(std::fs::read_dir("/proc/self/fd")?.count())
    }

    #[cfg(not(miri))]
    fn resources() -> io::Result<(usize, usize)> {
        let descriptors = descriptor_count()?;
        let leader = std::process::id().to_string();
        let mut threads = 0;
        // Idle kernel io-wq workers share this task directory but are not Ritsu threads.
        for task in std::fs::read_dir("/proc/self/task")? {
            let task = task?;
            // The test binary itself can also have the ritsu- prefix.
            if task.file_name() == leader.as_str() {
                continue;
            }
            match std::fs::read(task.path().join("comm")) {
                Ok(name) => threads += usize::from(name.starts_with(b"ritsu-")),
                // A task can exit between readdir, open and read.
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) => {}
                Err(e) => return Err(e),
            }
        }
        Ok((descriptors, threads))
    }

    #[cfg(not(miri))]
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        Missing,
        DoubleLoss,
        Exhausted,
        Delayed,
    }

    // Isolate the process-wide soft limit from parallel test harnesses.
    #[cfg(not(miri))]
    #[test]
    fn native_descriptor_exhaustion() -> io::Result<()> {
        const CHILD: &str = "RITSU_FD_LIMIT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output=std::process::Command::new("/bin/sh")
                .args(["-c", r#"ulimit -Sn 64 && exec "$1" --exact uring::owner::tests::native_descriptor_exhaustion --nocapture"#, "ritsu-fd-limit"])
                .arg(std::env::current_exe()?)
                .env(CHILD,"1")
                .output()?;
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("descriptor pressure checked"),
                "{output:?}"
            );
            print!("{}", String::from_utf8_lossy(&output.stdout));
            return Ok(());
        }
        let held = fill_descriptors()?;
        assert_eq!(
            File::open("/dev/null").unwrap_err().raw_os_error(),
            Some(rustix::io::Errno::MFILE.raw_os_error())
        );
        drop(held);
        File::open("/dev/null")?;
        use std::time::{Duration, Instant};
        let seconds = std::env::var("RITSU_FD_SECONDS").map_or(0, |s| s.parse::<u64>().unwrap());
        if seconds > 0 {
            assert!(std::env::var_os("RITSU_REQUIRE_URING").is_some());
        }
        let paired = std::env::var_os("RITSU_PAIRED_PRESSURE").is_some();
        let mixed = std::env::var_os("RITSU_MIXED_PRESSURE").is_some();
        assert!(!mixed || paired);
        if paired {
            assert!(std::env::var_os("RITSU_REQUIRE_URING").is_some());
        }
        let before = resources()?;
        // Both sample threads stay alive during the second snapshot.
        let (foreign, owned) = thread::Builder::new()
            .name("iou-wrk-test".into())
            .spawn(|| -> io::Result<_> {
                let foreign = resources()?;
                let owned = thread::Builder::new()
                    .name("ritsu-test".into())
                    .spawn(resources)?
                    .join()
                    .unwrap()?;
                Ok((foreign, owned))
            })?
            .join()
            .unwrap()?;
        assert_eq!(foreign, before, "non-Ritsu thread counted");
        assert_eq!(owned, (before.0, 1), "expected just the named Ritsu thread");
        let start = Instant::now();
        let mut count = 0u64;
        let mut worst = Duration::ZERO;
        let mut peak_fd = before.0;
        loop {
            let round = Instant::now();
            if paired {
                grouped_pressure(mixed)?;
            } else {
                stalled_write(11, true, Fault::Exhausted)?;
            }
            count += 1;
            // Retirement can precede the last reaper dropping its ring.
            // Sample after bounded quiescence, before admitting another wave.
            let mut fd = descriptor_count()?;
            while mixed && fd > before.0 && round.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(1));
                fd = descriptor_count()?;
            }
            worst = worst.max(round.elapsed());
            peak_fd = peak_fd.max(fd);
            assert!(fd <= before.0, "descriptor survived pressure round {count}");
            if start.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
        }
        crate::io::time::shutdown_idle_timer()?;
        let end = Instant::now();
        loop {
            let after = resources()?;
            if after.0 <= before.0 && after.1 <= before.1 {
                let count = if mixed {
                    println!("mixed waves={count} reaper_lost={count} reaper_delayed={count} local_lost={count} local_delayed={count}");
                    count * 4
                } else if paired {
                    println!("paired waves={count} lost={count} delayed={count}");
                    count * 2
                } else {
                    count
                };
                println!("descriptor pressure checked requests={count} elapsed_ms={} worst_ms={} peak_idle_fd={peak_fd} before={before:?} after={after:?}",start.elapsed().as_millis(),worst.as_millis());
                break;
            }
            assert!(
                end.elapsed() < Duration::from_secs(5),
                "pressure leak {before:?} to {after:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    #[cfg(not(miri))]
    fn fill_descriptors() -> io::Result<Vec<File>> {
        let mut held = Vec::new();
        for _ in 0..=64 {
            match File::open("/dev/null") {
                Ok(file) => held.push(file),
                Err(e) if e.raw_os_error() == Some(rustix::io::Errno::MFILE.raw_os_error()) => {
                    return Ok(held)
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("child descriptor limit missing"))
    }

    // All real writes and their timeout probes must complete before
    // lowering available descriptors to zero. Keep the fillers alive
    // until all workers check pool identity and the no-replay sentinel.
    #[cfg(not(miri))]
    fn grouped_pressure(mixed: bool) -> io::Result<()> {
        use std::sync::mpsc;
        thread::scope(|scope| {
            let (ready, arrivals) = mpsc::channel();
            let mut workers = Vec::new();
            let lanes = [
                (12, true, Fault::DoubleLoss),
                (13, true, Fault::Delayed),
                (14, false, Fault::DoubleLoss),
                (15, false, Fault::Delayed),
            ];
            let width = if mixed { 4 } else { 2 };
            for &(lane, denied, fault) in &lanes[..width] {
                let ready = ready.clone();
                workers.push(scope.spawn(move || {
                    stalled_with(lane, denied, fault, || {
                        let (start, wait) = mpsc::channel();
                        ready.send(start).map_err(|_| io::ErrorKind::BrokenPipe)?;
                        drop(ready);
                        wait.recv().map_err(|_| io::ErrorKind::BrokenPipe)?;
                        Ok(())
                    })
                }));
            }
            // A setup failure disconnects the channel and releases the
            // other caller instead of leaving a barrier short one party.
            drop(ready);
            let mut gates = Vec::new();
            for _ in 0..width {
                gates.push(arrivals.recv().map_err(|_| io::ErrorKind::BrokenPipe)?);
            }
            let held = fill_descriptors()?;
            assert_eq!(
                File::open("/dev/null").unwrap_err().raw_os_error(),
                Some(rustix::io::Errno::MFILE.raw_os_error())
            );
            for gate in gates {
                gate.send(()).map_err(|_| io::ErrorKind::BrokenPipe)?;
            }
            for worker in workers {
                worker.join().unwrap()?;
            }
            File::open("/dev/null")?;
            drop(held);
            Ok(())
        })
    }

    #[cfg(not(miri))]
    fn stalled_write(lane: usize, denied: bool, fault: Fault) -> io::Result<()> {
        stalled_with(lane, denied, fault, || Ok(()))
    }

    #[cfg(not(miri))]
    fn stalled_with(
        lane: usize,
        denied: bool,
        fault: Fault,
        before_recovery: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        use std::{os::unix::fs::FileExt, time::Duration};
        let mut ring = match IoUring::new(8) {
            Ok(ring) => ring,
            Err(e)
                if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                    && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        if !ring.params().is_feature_ext_arg() && std::env::var_os("RITSU_REQUIRE_URING").is_none()
        {
            return Ok(());
        }
        let path = std::env::temp_dir().join(format!("ritsu-stall-{}-{lane}", std::process::id()));
        let file = File::create_new(&path)?;
        std::fs::remove_file(path)?;
        let (handle, rx) = Handle::pair(1);
        let pool = crate::io::BufferPool::new(1, 4)?;
        let mut lease = pool.try_acquire().unwrap();
        lease.fill(8);
        let address = lease.as_ptr();
        let op = handle
            .write_pooled(file.try_clone()?, lease, 0)
            .map_err(|e| e.error)?;
        let mut job = rx.try_recv().unwrap().prepare(0).unwrap();
        let flight_fd = job.data.0.as_raw_fd();
        job.publish(&mut ring)?;
        assert_eq!(ring.submit_and_wait(1)?, 1);
        let cqe = ring.completion().next().unwrap();
        assert_eq!((cqe.user_data(), cqe.result()), (0, 4));
        file.write_all_at(&[5; 4], 0)?;
        let watch = Watch::new(5_000_000);
        loop {
            match enter(&ring, Some(&watch)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => break,
                other => panic!("expected timeout with empty CQ, got {other:?}"),
            }
        }
        assert!(pool.try_acquire().is_none());
        let monitor = Recovery::default();
        monitor.0.hide_first_drain.store(
            matches!(fault, Fault::DoubleLoss | Fault::Exhausted),
            std::sync::atomic::Ordering::SeqCst,
        );
        if fault == Fault::Delayed {
            *monitor.0.delayed_data.lock().unwrap() = Some((cqe.user_data(), cqe.result()));
        }
        before_recovery()?;
        let pressure = if fault == Fault::Exhausted {
            let held = fill_descriptors()?;
            assert_eq!(
                file.try_clone().unwrap_err().raw_os_error(),
                Some(rustix::io::Errno::MFILE.raw_os_error())
            );
            Some(held)
        } else {
            None
        };
        if denied {
            let mut attempted = false;
            recover_with(ring, vec![Some(job)], true, monitor.clone(), |_| {
                attempted = true;
                Err(io::ErrorKind::WouldBlock.into())
            });
            assert!(attempted);
            assert_eq!(monitor.snapshot().unwrap().unresolved, 0);
        } else {
            recover(ring, vec![Some(job)], true, monitor.clone());
        }
        if let Some(held) = pressure {
            // Retirement itself must free a descriptor without dropping
            // any of the filler files or opening another ring.
            let path = format!("/proc/self/fd/{flight_fd}");
            assert_eq!(
                std::fs::read_link(path).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            file.try_clone()?;
            drop(held);
        }
        let ex = LocalExecutor::new();
        assert!(ex.run_until(op).is_err());
        let final_state = ex
            .run_until(crate::time::timeout(
                Duration::from_secs(5),
                monitor.wait_for_retirement(),
            ))
            .unwrap()
            .unwrap();
        assert_eq!((final_state.consumed, final_state.unresolved), (1, 0));
        assert!(final_state.deferred);
        assert!(fault == Fault::Delayed || final_state.drain_armed);
        let details = monitor.details().unwrap();
        assert_eq!(details.status, final_state);
        assert_eq!((details.initially_live, details.quarantined), (1, 1));
        if denied {
            assert_eq!(
                details.owner,
                Some(RecoveryOwner::SpawnFailed(io::ErrorKind::WouldBlock))
            );
        } else {
            assert_eq!(details.owner, Some(RecoveryOwner::Reaper));
        }
        if matches!(fault, Fault::DoubleLoss | Fault::Exhausted) {
            assert!(details.backup_queued && details.scans >= 7);
        }
        assert!(!monitor
            .0
            .hide_first_drain
            .load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            final_state.retirement(),
            Some(Retirement {
                unsubmitted: 0,
                completed_by_cqe: usize::from(fault == Fault::Delayed),
                retired_by_drain: usize::from(fault != Fault::Delayed)
            })
        );
        let returned = pool.try_acquire().unwrap();
        assert_eq!(returned.as_ptr(), address);
        let mut image = [0; 4];
        file.read_exact_at(&mut image, 0)?;
        assert_eq!(image, [5; 4]);
        Ok(())
    }

    #[cfg(not(miri))]
    #[test]
    fn native_drain_reclaims_a_missing_completion_without_replay() -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        let mut ring = match IoUring::new(8) {
            Ok(ring) => ring,
            Err(e)
                if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                    && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        let path = std::env::temp_dir().join(format!("ritsu-fence-{}", std::process::id()));
        let file = File::create_new(&path)?;
        std::fs::remove_file(path)?;
        let (handle, rx) = Handle::pair(1);
        let fd = file.try_clone()?;
        let link = format!("/proc/self/fd/{}", fd.as_raw_fd());
        let original = std::fs::read_link(&link)?;
        let pool = crate::io::BufferPool::new(1, 4)?;
        let mut lease = pool.try_acquire().unwrap();
        lease.fill(8);
        let addr = lease.as_ptr();
        let op = handle.write_pooled(fd, lease, 0).map_err(|e| e.error)?;
        let mut job = rx.try_recv().unwrap().prepare(0).unwrap();
        job.publish(&mut ring)?;
        assert_eq!(queue_marker(&mut ring, 1, 1), Marker::Absent);
        assert_eq!(ring.submission().len(), 1);
        assert_eq!(ring.submit_and_wait(1)?, 1);
        // Simulate losing the only CQE before dispatching it.
        let dropped = ring.completion().next().unwrap();
        assert_eq!(dropped.user_data(), 0);
        assert_eq!(dropped.result(), 4);
        file.write_all_at(&[5; 4], 0)?;
        let mut batch = [Some(job)];
        drop(batch[0].as_mut().unwrap().reply.take());
        assert!(LocalExecutor::new().run_until(op).is_err());
        assert!(pool.try_acquire().is_none());
        let marker = queue_marker(&mut ring, 1, 1);
        let marker = submit_marker(
            &mut ring,
            marker,
            |_| Err(io::ErrorKind::Interrupted.into()),
        );
        assert_eq!(marker, Marker::Queued);
        assert_eq!(ring.submission().len(), 1);
        assert!(pool.try_acquire().is_none());
        let marker = submit_marker(&mut ring, marker, |r| {
            assert_eq!(r.submit()?, 1);
            Err(io::ErrorKind::Interrupted.into())
        });
        assert_eq!(marker, Marker::Armed);
        // Suppress the first successful drain as well as the data CQE.
        ring.submit_and_wait(1)?;
        let lost = ring.completion().next().unwrap();
        assert!(witnessed(true, lost.user_data(), lost.result()));
        let mut backup = BackupDrain::new();
        for _ in 0..4 {
            backup.advance(&mut ring, 1, 1, marker);
            assert_eq!(backup.marker, Marker::Absent);
            assert!(pool.try_acquire().is_none());
        }
        backup.interrupt_next = true;
        backup.advance(&mut ring, 1, 1, marker);
        assert_eq!(backup.marker, Marker::Queued);
        assert_eq!(ring.submission().len(), 1);
        assert!(pool.try_acquire().is_none());
        backup.advance(&mut ring, 1, 1, marker);
        assert_eq!(backup.marker, Marker::Armed);
        assert_eq!(ring.submission().len(), 0);
        let armed = matches!(marker, Marker::Armed);
        let start = std::time::Instant::now();
        while pending_prefix(&batch, 1) && start.elapsed() < std::time::Duration::from_secs(3) {
            reap_visible(&mut ring, &mut batch, 1, armed, &Recovery::default());
            thread::yield_now();
        }
        assert!(!pending_prefix(&batch, 1));
        assert_ne!(std::fs::read_link(link).ok(), Some(original));
        let lease = pool.try_acquire().unwrap();
        assert_eq!(lease.as_ptr(), addr);
        assert_eq!(&*lease, &[0; 4]);
        let mut bytes = [0; 4];
        file.read_exact_at(&mut bytes, 0)?;
        assert_eq!(bytes, [5; 4]);
        assert_eq!(handle.permits.available_permits(), 1);
        Ok(())
    }
    #[cfg(not(miri))]
    #[test]
    fn native_mixed_loss_recovers_full_batch_after_observer_disconnect() -> io::Result<()> {
        use std::{os::unix::fs::FileExt, time::Duration};
        let mut ring = match IoUring::new(8) {
            Ok(ring) => ring,
            Err(e)
                if matches!(e.raw_os_error(), Some(1 | 13 | 38))
                    && std::env::var_os("RITSU_REQUIRE_URING").is_none() =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        let path = std::env::temp_dir().join(format!("ritsu-mixed-{}", std::process::id()));
        let file = File::create_new(&path)?;
        std::fs::remove_file(path)?;
        let (handle, rx) = Handle::pair(8);
        let pool = crate::io::BufferPool::new_aligned(8, 512, 512)?;
        let mut operations = Vec::new();
        let mut batch = Vec::new();
        for i in 0..8 {
            let mut bytes = pool.try_acquire().unwrap();
            bytes.fill(i as u8 + 1);
            let op = handle
                .write_pooled(file.try_clone()?, bytes, i as u64 * 512)
                .unwrap();
            let mut flight = rx
                .try_recv()
                .unwrap()
                .prepare(data_tag(7, i).unwrap())
                .unwrap();
            flight.publish(&mut ring)?;
            batch.push(Some(flight));
            operations.push(op);
        }
        assert_eq!(ring.submit_and_wait(8)?, 8);
        // CQ order is arbitrary. Drop exactly the first three observed
        // completions, leaving five queued for normal recovery.
        let mut missing = [false; 8];
        for cqe in ring.completion().take(3) {
            assert_eq!(cqe.result(), 512);
            missing[data_index(cqe.user_data())] = true;
        }
        assert_eq!(missing.iter().filter(|lost| **lost).count(), 3);
        file.write_all_at(&[9; 4096], 0)?;
        let monitor = Recovery::default();
        // Stop the reaper before it can submit a marker. The exiting
        // owner must not make room for a replacement ring yet.
        let budget = RingBudget::new(8);
        monitor.0.status.lock().unwrap().charge = Some(Box::new(budget.reserve(8)?));
        let exit = ExitGuard {
            recovery: monitor.clone(),
            result: Err(io::ErrorKind::TimedOut),
        };
        let (resume, gate) = std::sync::mpsc::channel();
        recover_with(ring, batch, true, monitor.clone(), |work| {
            spawn_reaper(Box::new(move || {
                gate.recv().unwrap();
                work();
            }))
        });
        drop(exit);
        assert_eq!(monitor.snapshot().unwrap().unresolved, 3);
        assert_eq!(budget.available(), 0);
        assert!(
            matches!(budget.open(1, None, Staging::Eager), Err(e) if e.kind()==io::ErrorKind::WouldBlock)
        );
        let ex = LocalExecutor::new();
        let driver = Driver {
            handle: handle.clone(),
            recovery: monitor.clone(),
            worker: None,
        };
        // Keep the first registration through every later cancellation.
        struct Survivor(std::sync::mpsc::Sender<()>);
        impl std::task::Wake for Survivor {
            fn wake(self: Arc<Self>) {
                let _ = self.0.send(());
            }
        }
        let (signal, received) = std::sync::mpsc::channel();
        let waker = std::task::Waker::from(Arc::new(Survivor(signal)));
        let mut survivor = std::pin::pin!(driver.drain());
        assert!(survivor
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        // Owner exit is already visible. A caller deadline must not
        // release the three unconfirmed loans or refund the ring.
        for _ in 0..3 {
            let wait = crate::time::timeout(Duration::from_millis(2), driver.drain());
            assert!(ex.run_until(wait).is_err());
            assert!(handle.tx.is_closed());
            assert_eq!(monitor.snapshot().unwrap().unresolved, 3);
            assert_eq!(budget.available(), 0);
        }
        for (i, op) in operations.into_iter().enumerate() {
            let result = ex
                .run_until(crate::time::timeout(Duration::from_secs(5), op))
                .expect("reply still attached to parked reaper");
            if missing[i] {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            } else {
                assert_eq!(result?.result?, 512);
            }
        }
        assert_eq!(pool.available(), 5);
        assert!(received.try_recv().is_err());
        resume.send(()).unwrap();
        received
            .recv_timeout(Duration::from_secs(5))
            .expect("retirement lost the first waiter");
        let first = ex
            .run_until(crate::time::timeout(Duration::from_secs(5), survivor))
            .expect("first drain stalled after notification")
            .unwrap_err();
        assert_eq!(first.kind(), io::ErrorKind::TimedOut);
        let error = ex
            .run_until(crate::time::timeout(Duration::from_secs(5), driver.drain()))
            .expect("drain failed to resume")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        let state = ex
            .run_until(crate::time::timeout(
                Duration::from_secs(5),
                monitor.wait_for_retirement(),
            ))
            .expect("stalled reaper")
            .unwrap();
        assert_eq!((state.batch, state.consumed, state.unresolved), (8, 8, 0));
        assert!(state.deferred && state.drain_armed);
        assert_eq!(budget.available(), 8);
        let replacement = budget.open(8, None, Staging::OnDemand)?;
        assert_eq!(budget.available(), 0);
        replacement.shutdown()?;
        assert_eq!(budget.available(), 8);
        assert_eq!(pool.available(), 8);
        assert_eq!(handle.permits.available_permits(), 8);
        let mut data = [0; 4096];
        file.read_exact_at(&mut data, 0)?;
        assert_eq!(data, [9; 4096]);
        Ok(())
    }
}
