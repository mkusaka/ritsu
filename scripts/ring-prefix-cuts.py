"""Match the ring prefix proof to the production status-lock boundaries."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
body, compact = helpers["body"], helpers["compact"]


def exact(text, signature, statements):
    if body(text, signature) != compact(statements):
        raise ValueError(f"review ring prefix projection in {signature}")


def check(driver, budget, owner):
    exact(owner, "fn complete(", """
        finish_slot(claim_batch(batch, token, |flight| flight.token), rc)
    """)
    exact(owner, "fn drain_visible(", """
        for cqe in ring.completion() {
            let _ = complete(&mut batch[..consumed], cqe.user_data(), cqe.result());
        }
    """)
    exact(owner, "fn release_tail(", """
        return_suffix(batch, consumed, |flight| {
            flight.finish(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "request never submitted",
            )));
        });
    """)
    exact(owner, "fn recover_with(", """
        use std::time::{Duration, Instant};
        let pending = if entered { ring.submission().len() } else { 0 };
        let consumed = frozen_cut(batch.len(), entered, pending);
        recovery.record(&batch, consumed, false, false, 0);
        drain_visible(&mut ring, &mut batch, consumed);
        if pending_prefix(&batch, consumed) {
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

        release_tail(&mut batch, consumed);
        if recovery.record(&batch, consumed, false, false, 0) == 0 {
            return;
        }
        let _ = defer(ring, batch, consumed, recovery, spawn);
    """)
    exact(owner, "fn queue_marker(", """
        let mut sq = ring.submission();
        if !can_fence(total, consumed, sq.len()) {
            return Marker::Absent;
        }
        let marker = opcode::Nop::new()
            .build()
            .flags(io_uring::squeue::Flags::IO_DRAIN)
            .user_data(u64::MAX);
        if unsafe { sq.push(&marker) }.is_err() {
            return Marker::Absent;
        }
        Marker::Queued
    """)
    exact(owner, "fn submit_marker(", """
        let pending = ring.submission().len();
        advance_marker(marker, pending, || {
            let _ = enter(ring);
            ring.submission().len()
        })
    """)
    exact(owner, "fn reap_visible(", """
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
    """)
    exact(owner, "fn reap_window(", """
        let mut confirmed = false;
        for (tag, rc) in events {
            #[cfg(test)]
            if witnessed(armed, tag, rc)
                && monitor
                    .0
                    .hide_first_drain
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                continue;
            }
            if !observe_marker(&mut confirmed, armed, tag, rc) {
                let _ = complete(prefix, tag, rc);
            }
        }
        retire_drained(prefix, confirmed)
    """)
    exact(owner, "fn retire_drained(", """
        retire_prefix(prefix, confirmed, |flight| {
            isolate(|| {
                let (file, buffer) = thaw_pair(flight.data);
                drop(crate::fs::release_descriptor(file, buffer));
            });
        })
    """)
    exact(owner, "fn record(", """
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
    """)
    exact(owner, "while unresolved != 0", """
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
    """)
    exact(driver, "fn report(", """
        self.observe(status, None);
    """)
    exact(driver, "fn observe(", """
        {
            let mut slot = self.0.status.lock().unwrap();
            let entry = slot.details.get_or_insert(RecoveryDetails {
                status,
                initially_live: status.unresolved,
                quarantined: if status.deferred {
                    status.unresolved
                } else {
                    0
                },
                owner: None,
                scans: 0,
                backup_queued: false,
            });
            if status.deferred && !entry.status.deferred {
                entry.quarantined = status.unresolved;
            }
            (entry.scans, entry.backup_queued) = next_scan(entry.scans, entry.backup_queued, scan);
            entry.status = status;
            slot.settle();
        }
        if status.unresolved == 0 {
            if let Some(event) = self.0.retired.get() {
                event.notify_guarded();
            }
        }
    """)
    exact(body(driver, "impl Drop for ExitGuard"), "fn drop(", """
        let waiters = {
            let mut state = self
                .recovery
                .0
                .exit
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !thread::panicking() {
                let mut progress = self
                    .recovery
                    .0
                    .status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                progress.exited = true;
                progress.settle();
            }
            let OwnerState { result, waiters } = &mut *state;
            exit_signal(result, waiters, self.result)
        };
        if let Some(event) = waiters {
            event.notify_guarded();
        }
    """)
    exact(budget, "fn settle(", """
        let pending = self.details.map(|d| d.status.unresolved);
        let _ = settle_charge(&mut self.charge, self.exited, pending, |charge| {
            charge.refund()
        });
    """)
    exact(budget, "fn refund(", """
        refund_slots(&mut self.budget.0.lock().unwrap(), self.slots);
    """)


def verify():
    src = ROOT / "crates/ritsu/src"
    files = [compact((src / name).read_text()) for name in ("uring.rs", "uring/budget.rs", "uring/owner.rs")]
    check(*files)
    for index, old, new in [
        (0, "entry.status=status;slot.settle();", "slot.settle();entry.status=status;"),
        (0, "if!thread::panicking(){letmutprogress=", "iftrue{letmutprogress="),
        (0, "progress.exited=true;progress.settle();", "progress.settle();progress.exited=true;"),
        (1, "self.details.map(|d|d.status.unresolved)", "None"),
        (1, "charge.refund()", "drop(charge)"),
        (1, "self.slots);", "0);"),
        (2, "letunresolved=outstanding(batch);", "letunresolved=0;"),
        (2, "unresolved=outstanding(&batch);", "unresolved=0;"),
        (2, "consumed,unresolved,deferred:true,", "consumed,unresolved:0,deferred:true,"),
        (2, "frozen_cut(batch.len(),entered,pending)", "batch.len()"),
        (2, "claim_batch(batch,token,", "claim_batch(batch,0,"),
        (2, "complete(&mutbatch[..consumed],", "complete(batch,"),
        (2, "return_suffix(batch,consumed,", "return_suffix(batch,0,"),
        (2, "if!can_fence(total,consumed,sq.len())", "iffalse"),
        (2, ".flags(io_uring::squeue::Flags::IO_DRAIN)", ""),
        (2, "let_=enter(ring);ring.submission().len()", "let_=enter(ring);0"),
        (2, "observe_marker(&mutconfirmed,armed,tag,rc)", "armed"),
        (2, "let_=complete(prefix,tag,rc);", "if!confirmed{let_=complete(prefix,tag,rc);}"),
        (2, "retire_prefix(prefix,confirmed,", "retire_prefix(prefix,true,"),
    ]:
        changed = files.copy()
        if old not in changed[index]:
            raise ValueError(f"missing control site: {old}")
        changed[index] = changed[index].replace(old, new)
        try:
            check(*changed)
        except ValueError as error:
            if not str(error).startswith("review ring prefix"):
                raise
        else:
            raise ValueError(f"accepted ring mutation: {old}")
    print("Checked ring settlement order and rejected nineteen source mutations.")


if __name__ == "__main__":
    verify()
