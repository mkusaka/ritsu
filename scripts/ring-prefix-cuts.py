"""Match the ring prefix proof to the production status-lock boundaries."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
body, compact = helpers["body"], helpers["compact"]
exact = helpers["exact"]


def check(driver, budget, owner, limit, primitives, blocking, refill, wake, count, recovery, files):
    exact(files, "fn execute(self)", """
        let Self {file, buffer, offset, write, reply,} = self;
        let (buffer, result) = file_access::access(
            route_buffer(reply.start(), write, buffer),
            &file,
            || io::ErrorKind::Interrupted.into(),
            |file, mut buffer, len| {
                let result = positional(file, &mut buffer[..len], offset, false);
                (buffer, result)
            },
            |file, mut buffer| {
                let result = positional(file, &mut buffer, offset, true);
                (buffer, result)
            },
        );
        let buffer = crate::fs::release_descriptor(file, buffer);
        let (buffer, result) = checked_buffer(buffer, result, io::ErrorKind::InvalidData.into());
        reply.complete(Completion { result, buffer });
    """)
    exact(files, "pub(crate) fn complete(mut self, value: T)", """
        assert!(self.retirement.0.take().unwrap().finish());
        drop(self.permit);
        let response = self.response.0.take().unwrap();
        isolate(|| drop(response.send(value)));
    """)
    exact(driver, "pub async fn drain(", """
            crate::blocking::guarded_drain(
                || {
                    let me = thread::current().id();
                    let owner = self.worker.as_ref().is_some_and(|w| w.thread().id() == me);
                    let progress = self.recovery.0.status.lock().unwrap();
                    self_wait(
                        owner,
                        progress.drainer == Some(me),
                        progress.details.map_or(0, |d| d.status.unresolved),
                    )
                },
                self.drain_inner(),
            )
            .await
    """)
    exact(blocking, "fn guarded_drain(", """
        let mut wait = std::pin::pin!(wait);
        std::future::poll_fn(|cx| {
            drain_poll::poll_unless_blocked(blocked(), || wait.as_mut().poll(cx))
                .unwrap_or_else(|| Poll::Ready(Err(io::ErrorKind::WouldBlock.into())))
        })
        .await
    """)
    exact(blocking, "pub(crate) async fn drain(", """
            guarded_drain(
                || {
                    let me = thread::current().id();
                    workers.iter().any(|h| h.thread().id() == me)
                },
                async {
                    close();
                    self.remaining.wait().await;
                    if failed_worker(&self.failed) {
                        return Err(io::Error::other("blocking worker panicked"));
                    }
                    Ok(())
                },
            )
            .await
    """)
    exact(blocking, "fn pack<T:", """
        Box::new(move || {
            finish_job(
                tx,
                catch_unwind(AssertUnwindSafe(f)),
                |sender, value| {
                    let _ = sender.send(value);
                },
                |sender, payload| {
                    let _ = isolated(|| drop(sender));
                    dispose(payload);
                },
            )
        })
    """)
    exact(primitives, "fn notify_guarded(&self) -> usize", """
        EventQueue::notify_guarded(&self.0)
    """)
    exact(primitives, "fn batch(&mut self) -> (Head<Option<Waker>>", """
        detach_event(&mut self.head, &mut self.tail)
    """)
    exact(primitives, "fn notify_guarded(state:", """
        let (head, tail) = {
            let mut queue = state.lock().unwrap();
            if empty_event(&queue.head, &queue.tail) {
                return 0;
            }
            queue.batch()
        };
        let count = usize::from(head.is_some()) + tail.len();
        if let Some((_, Some(waker))) = head {
            wake_committed(waker);
        }
        for waker in tail.into_values().flatten() {
            wake_committed(waker);
        }
        count
    """)
    exact(primitives, "fn wake_committed(", """
        let _ = crate::blocking::isolated(|| waker.wake());
    """)
    exact(driver, "fn drain_inner(", """
        self.handle.tx.close();
        self.handle.wake.signal();
        let exit = &self.recovery.0.exit;
        let result = loop {
            let listener = {
                let mut state = exit.lock().unwrap();
                if let Some(result) = state.result {
                    break result;
                }
                state
                    .waiters
                    .get_or_insert_with(crate::primitives::Event::new)
                    .listen()
            };
            listener.await;
        };
        self.recovery.wait_for_retirement().await;
        result.map_err(io::Error::from)
    """)
    exact(driver, "fn wait_for_retirement(", """
        let current = self.snapshot()?;
        if current.unresolved == 0 {
            return Some(current);
        }
        let event = self.0.retired.get_or_init(crate::primitives::Event::new);
        let listener = event.listen();
        let checked = self.snapshot()?;
        if let Some(wait) = pending_report(checked.unresolved, listener) {
            wait.await;
            self.snapshot()
        } else {
            Some(checked)
        }
    """)
    exact(limit, "fn poll_race<F: Future>(", """
        let value = match operation.poll(cx) {
            Poll::Ready(v) => Some(v),
            Poll::Pending => None,
        };
        let expired = value.is_none()
            && !matches!(limit, Limit::At(None))
            && std::pin::Pin::new(limit.timer()).poll(cx).is_ready();
        match resolve(value, expired, Elapsed) {
            Some(v) => Poll::Ready(v),
            None => Poll::Pending,
        }
    """)
    exact(owner, "fn prepare(", """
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
    """)
    exact(owner, "fn publish(", """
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
        unsafe { ring.submission().push(&entry) }
            .map_err(|_| io::Error::other("ring capacity invariant"))
    """)
    exact(owner, "fn active_window(", """
    for (token, rc) in entries {
        complete_active(batch, token, rc, left)?;
    }
    Ok(())
    """)
    exact(owner, "fn complete_active(", """
    let claimed = claim_active(batch, token, |flight| flight.token, left);
    finish_slot(claimed, rc)
    """)
    exact(wake, "fn arm(", """
        self.0.store(true, Ordering::SeqCst);
        if ready() { self.take(); return false; }
        true
    """)
    exact(wake, "fn take(", """self.0.swap(false, Ordering::SeqCst)""")
    exact(driver, "fn signal(", """
        let Some(fd) = &self.fd else { return };
        if self.sleep.take() {
            while rustix::io::write(fd, &1u64.to_ne_bytes()) == Err(rustix::io::Errno::INTR) {}
        }
    """)
    if "})?;self.wake.signal();Ok(Operation{" not in driver:
        raise ValueError("review ring prefix: publication before wake")
    exact(count, "fn install<T>(", """
        assert!(slots[index].is_none()); slots[index] = Some(job); *left += 1;
        journal.push(index as u8);
    """)
    exact(refill, "fn fill(", """
        let mut index = 0;
        for _ in 0..self.depth - *left {
            let Ok(request) = inbox.try_recv() else { break };
            while index < slots.len() && slots[index].is_some() { index += 1; }
            let tag = ring_steps::data_tag(self.epoch, index)
                .ok_or_else(|| io::Error::other("ring token space exhausted"))?;
            if index == slots.len() { slots.push(None); }
            let Some(job) = request.prepare(tag) else { continue; };
            self.sparse = true;
            self.entered = false;
            install(slots, index, job, left, &mut self.journal);
            slots[index].as_mut().unwrap().publish(ring)?;
            index += 1;
        }
        if !self.journal.is_empty() { self.epoch += 1; }
        Ok(())
    """)
    if compact('''if !self.wake.sleep.arm(|| inbox.is_closed() || !inbox.is_empty()) {
        return Ok(());
    }
    let result = poll(&mut fds, timeout.as_ref());
    self.wake.sleep.take();''') not in body(refill, "fn wait("):
        raise ValueError("review ring prefix: armed poll")
    exact(refill, "fn freeze(", """
        if !self.sparse { return recover(ring, slots, self.entered, recovery); }
        let wave = self.journal.len();
        let pending = wave - frozen_cut(wave, self.entered, ring.submission().len());
        let total = outstanding(&slots);
        recovery.0.status.lock().unwrap().sparse = Some((total, total - pending));
        active_count::withdraw_pending(&mut slots, &self.journal, pending, |job| {
            job.finish(Err(io::ErrorKind::BrokenPipe.into()));
        });
        let extent = slots.len();
        recover_slots(ring, slots, extent, recovery, spawn_reaper);
    """)
    exact(refill, "fn run(", """
    for slot in &mut *slots { slot.as_mut().unwrap().publish(ring)?; }
    let mut left = slots.len();
    let mut watch = stall_ns.map(Watch::new);
    while left != 0 {
        let full = left == self.depth;
        self.entered = true;
        while full || !ring.submission().is_empty() {
            let result = if full { enter(ring, watch.as_ref()) } else { ring.submit() };
            match result {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
            if ring.submission().is_empty() { break; }
        }
        self.journal.clear();
        if !full && ring.completion().is_empty() {
            if inbox.is_closed() && inbox.is_empty() {
                match enter(ring, watch.as_ref()) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                    _ => {}
                }
            } else { self.wait(ring, inbox, watch.as_ref())?; }
        }
        let before = left;
        active_window(slots, ring.completion().map(|cqe| (cqe.user_data(), cqe.result())), &mut left,)?;
        if reset_after_progress(before, left) { watch = stall_ns.map(Watch::new); }
        if left != 0 { self.fill(ring, inbox, slots, &mut left)?; }
    }
    Ok(())
    """)
    exact(owner, "fn drive(", """
    let mut batch = Vec::with_capacity(reserve);
    let mut state = refill::Refill { depth, wake, epoch: 0, entered: false, sparse: false, journal: Vec::with_capacity(reserve), };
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
    """)
    exact(owner, "fn complete(", """
        finish_slot(claim_batch(batch, token, |flight| flight.token), rc)
    """)
    exact(owner, "fn finish_slot(", """
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid or duplicate CQE");
        let (flight, status) = resolve_slot(item, rc).ok_or_else(invalid)?;
        let result = status.map_err(io::Error::from_raw_os_error);
        flight.finish(result);
        Ok(())
    """)
    exact(owner, "fn finish(", """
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
    """)
    exact(owner, "fn handoff<F>(", """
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
    """)
    if not body(owner, "fn defer(").startswith(compact("""
        recovery.record(&batch, consumed, true, false, 0);
        recovery_steps::disconnect(&mut batch, |reply| isolate(|| drop(reply)));
        handoff(move |owner| {
            recovery.claim_drainer(owner);
            drain_visible(&mut ring, &mut batch, consumed);
    """)):
        raise ValueError("review ring prefix observer withdrawal before handoff")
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
        let pending = if entered { ring.submission().len() } else { 0 };
        let consumed = frozen_cut(batch.len(), entered, pending);
        recover_slots(ring, batch, consumed, recovery, spawn);
    """)
    exact(owner, "fn recover_slots(", """
        use std::time::{Duration, Instant};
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
    exact(owner, "impl BackupDrain", """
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
        #[cfg(test)]
        let events = events.filter(|&(tag, rc)| {
            !witnessed(armed, tag, rc)
                || !monitor.0.hide_first_drain.swap(false, std::sync::atomic::Ordering::SeqCst)
        });
        let mut events = events;
        recovery_steps::reap(prefix, armed, &mut events, |flight, rc| {
            let _ = finish_slot(Some(flight), rc);
        }, release_drained,)
    """)
    exact(owner, "fn release_drained(", """
        isolate(|| {
            let (file, buffer) = thaw_pair(flight.data);
            drop(crate::fs::release_descriptor(file, buffer));
        });
    """)
    for rule in ("abandon(entry.reply.take());", "letSome((tag,rc))=events.next()else{",
                 "if!observe_marker(&mutconfirmed,armed,tag,rc){",
                 "ifletSome(flight)=claimed{finish(flight,rc);}", "returnretire_prefix(slots,confirmed,release);"):
        if rule not in recovery:
            raise ValueError("review ring prefix receipt and disposal callbacks")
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
            if let Some((batch, consumed)) = slot.sparse {
                status.batch = batch;
                status.consumed = consumed;
            }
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
    exact(budget, "fn reserve(", """
        if !valid_depth(slots) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if !take_slots(&mut self.0.lock().unwrap(), slots) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(Charge {
            budget: self.clone(),
            slots,
        })
    """)
    exact(budget, "fn refund(", """
        refund_slots(&mut self.budget.0.lock().unwrap(), self.slots);
    """)


def verify():
    src = ROOT / "crates/ritsu/src"
    files = [compact((src / name).read_text()) for name in ("uring.rs", "uring/budget.rs", "uring/owner.rs", "time/limit.rs", "primitives.rs", "blocking.rs", "uring/refill.rs", "uring/wake.rs", "active_count.rs", "uring/recovery_steps.rs", "files.rs")]
    check(*files)
    for index, old, new in [
        (0, "progress.drainer==Some(me)", "false"),
        (0, "d.status.unresolved", "0"),
        (5, "poll_unless_blocked(blocked(),", "poll_unless_blocked(false,"),
        (5, "workers.iter().any(|h|h.thread().id()==me)", "false"),
        (5, "let_=sender.send(value);", "drop(value);"),
        (5, "let_=isolated(||drop(sender));", "drop(sender);"),
        (4, "EventQueue::notify_guarded(&self.0)", "0"),
        (4, "detach_event(&mutself.head,&mutself.tail)", "unreachable!()"),
        (4, "wake_committed(waker);", "waker.wake();"),
        (4, "tail.into_values().flatten()", "tail.into_values().flatten().take(1)"),
        (4, "let_=crate::blocking::isolated(||waker.wake());", "waker.wake();"),
        (0, "self.recovery.wait_for_retirement().await;", ""),
        (0, "letlistener=event.listen();letchecked=self.snapshot()?;", "letchecked=self.snapshot()?;letlistener=event.listen();"),
        (0, "pending_report(checked.unresolved,listener)", "pending_report(current.unresolved,listener)"),
        (0, "wait.await;self.snapshot()", "wait.await;Some(checked)"),
        (3, "value.is_none()&&!matches!(limit,Limit::At(None))", "value.is_some()&&!matches!(limit,Limit::At(None))"),
        (3, "!matches!(limit,Limit::At(None))", "matches!(limit,Limit::At(None))"),
        (3, "resolve(value,expired,Elapsed)", "resolve(None,expired,Elapsed)"),
        (2, "scans:5,marker:Marker::Absent", "scans:4,marker:Marker::Absent"),
        (2, "backup_step(first,self.marker,", "backup_step(self.marker,first,"),
        (2, "matches!(prior,Marker::Absent)", "matches!(prior,Marker::Queued)"),
        (2, "queue_marker(ring,total,consumed)", "queue_marker(ring,total,total)"),
        (2, "submit_marker(ring,marker,|r|", "submit_marker(ring,first,|r|"),
        (0, "entry.status=status;slot.settle();", "slot.settle();entry.status=status;"),
        (0, "if!thread::panicking(){letmutprogress=", "iftrue{letmutprogress="),
        (0, "progress.exited=true;progress.settle();", "progress.settle();progress.exited=true;"),
        (1, "self.details.map(|d|d.status.unresolved)", "None"),
        (1, "charge.refund()", "drop(charge)"),
        (1, "valid_depth(slots)", "valid_depth(1)"),
        (1, "take_slots(&mutself.0.lock().unwrap(),slots)", "take_slots(&mutself.0.lock().unwrap(),1)"),
        (1, "self.slots);", "0);"),
        (2, "letunresolved=outstanding(batch);", "letunresolved=0;"),
        (2, "unresolved=outstanding(&batch);", "unresolved=0;"),
        (2, "consumed,unresolved,deferred:true,", "consumed,unresolved:0,deferred:true,"),
        (2, "frozen_cut(batch.len(),entered,pending)", "batch.len()"),
        (2, "hold_pair(file,buffer)", "hold_pair(file,other)"),
        (2, "bytes.as_mut_ptr(),len,", "bytes.as_mut_ptr(),0,"),
        (2, ".user_data(entry.token)", ".user_data(0)"),
        (2, "claim_active(batch,token,", "claim_active(batch,0,"),
        (2, "resolve_slot(item,rc)", "resolve_slot(item,0)"),
        (6, "self.entered=true;", "self.entered=false;"),
        (6, "letmutleft=slots.len();", "letmutleft=0;"),
        (6, "slots[index].is_some()", "slots[index].is_none()"),
        (8, "assert!(slots[index].is_none());", ""),
        (7, "self.0.store(true,Ordering::SeqCst);ifready()", "letseen=ready();self.0.store(true,Ordering::SeqCst);ifseen"),
        (6, "inbox.is_closed()||!inbox.is_empty()", "inbox.is_closed()"),
        (0, "self.wake.signal();", ""),
        (6, "frozen_cut(wave,self.entered,ring.submission().len())", "0"),
        (6, "&self.journal,pending,",  "&self.journal,self.journal.len(),"),
        (8, "journal.push(indexasu8);", "journal.push(0);"),
        (2, "complete_active(batch,token,rc,left)?;", "complete_active(batch,0,rc,left)?;"),
        (2, "complete_active(batch,token,rc,left)?;", "let_=complete_active(batch,token,rc,left);"),
        (2, "state.freeze(ring,frozen,recovery)", "drop(frozen)"),
        (2, "epoch+=1;", "epoch+=0;"),
        (2, "flight.finish(result);", "drop(flight);"),
        (2, "isolate(||drop(buffer));", "drop(buffer);"),
        (9, "entry.reply.take()", "None"),
        (9, "events.next()", "events.nth(1)"),
        (2, "local(RecoveryOwner::HandoffFailed);", "drop(local);"),
        (2, "work(RecoveryOwner::SpawnFailed(error.kind()));", "drop(work);"),
        (2, "claim_batch(batch,token,", "claim_batch(batch,0,"),
        (2, "complete(&mutbatch[..consumed],", "complete(batch,"),
        (2, "return_suffix(batch,consumed,", "return_suffix(batch,0,"),
        (2, "if!can_fence(total,consumed,sq.len())", "iffalse"),
        (2, ".flags(io_uring::squeue::Flags::IO_DRAIN)", ""),
        (2, "let_=enter(ring);ring.submission().len()", "let_=enter(ring);0"),
        (9, "observe_marker(&mutconfirmed,armed,tag,rc)", "armed"),
        (9, "finish(flight,rc);", "if!confirmed{finish(flight,rc);}"),
        (9, "retire_prefix(slots,confirmed,", "retire_prefix(slots,true,"),
        (2, "reap(prefix,armed,", "reap(prefix,true,"),
        (2, "finish_slot(Some(flight),rc)", "finish_slot(None,rc)"),
        (10, "route_buffer(reply.start(),write,buffer)", "route_buffer(true,write,buffer)"),
        (10, "&mutbuffer[..len],offset,false", "&mutbuffer[..len],offset,true"),
        (10, "drop(self.permit);", ""),
        (10, "response.send(value)", "value"),
    ]:
        changed = files.copy()
        if old not in changed[index]:
            raise ValueError(f"missing control site: {old}")
        changed[index] = changed[index].replace(old, new)
        try:
            check(*changed)
        except ValueError as error:
            if not isinstance(error, helpers["Mismatch"]) and not str(error).startswith("review ring prefix"):
                raise
        else:
            raise ValueError(f"accepted ring mutation: {old}")
    print("Checked ring settlement order and rejected source mutations including refill, wake and withdrawal.")


if __name__ == "__main__":
    verify()
