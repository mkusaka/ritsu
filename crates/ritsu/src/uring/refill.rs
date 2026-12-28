//! A submission wave is dense until the first hole is reused. No SQPOLL:
//! between enters the SQ head is stable, even after an interrupted enter.
use super::*;
use rustix::event::{poll, PollFd, PollFlags, Timespec};

pub(super) struct Refill {
    pub(super) depth: usize,
    pub(super) wake: Arc<Wake>,
    pub(super) epoch: u64,
    pub(super) entered: bool,
    pub(super) sparse: bool,
    pub(super) journal: Vec<u8>,
}

impl Refill {
    fn fill(
        &mut self,
        ring: &mut IoUring,
        inbox: &Inbox<Request>,
        slots: &mut Vec<Option<Flight>>,
        left: &mut usize,
    ) -> io::Result<()> {
        let mut index = 0;
        // Bound work even if producers keep replacing cancelled requests.
        for _ in 0..self.depth - *left {
            let Ok(request) = inbox.try_recv() else { break };
            while index < slots.len() && slots[index].is_some() {
                index += 1;
            }
            let tag = ring_steps::data_tag(self.epoch, index)
                .ok_or_else(|| io::Error::other("ring token space exhausted"))?;
            if index == slots.len() {
                slots.push(None);
            }
            let Some(job) = request.prepare(tag) else {
                continue;
            };
            self.sparse = true;
            self.entered = false;
            install(slots, index, job, left, &mut self.journal);
            slots[index].as_mut().unwrap().publish(ring)?;
            index += 1;
        }
        if !self.journal.is_empty() {
            self.epoch += 1;
        }
        Ok(())
    }

    fn wait(
        &self,
        ring: &IoUring,
        inbox: &Inbox<Request>,
        watch: Option<&Watch>,
    ) -> io::Result<()> {
        let fd = self.wake.fd.as_ref().unwrap();
        let mut fds = [
            PollFd::new(ring, PollFlags::IN),
            PollFd::new(fd, PollFlags::IN),
        ];
        let timeout = watch
            .map(|w| {
                let ns = u64::try_from(w.last.elapsed().as_nanos()).unwrap_or(u64::MAX);
                let left = stall_remaining(w.limit, ns).ok_or(io::ErrorKind::TimedOut)?;
                Ok::<_, io::Error>(
                    Timespec::try_from(std::time::Duration::from_nanos(left)).unwrap(),
                )
            })
            .transpose()?;
        if !self
            .wake
            .sleep
            .arm(|| inbox.is_closed() || !inbox.is_empty())
        {
            return Ok(());
        }
        let result = poll(&mut fds, timeout.as_ref());
        self.wake.sleep.take();
        match result {
            Err(rustix::io::Errno::INTR) => return Ok(()),
            Err(e) => return Err(e.into()),
            Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
            Ok(_) => {}
        }
        if fds[1].revents().contains(PollFlags::IN) {
            rustix::io::retry_on_intr(|| rustix::io::read(fd, &mut [0; 8]))?;
        }
        Ok(())
    }

    pub(super) fn run(
        &mut self,
        ring: &mut IoUring,
        inbox: &Inbox<Request>,
        slots: &mut Vec<Option<Flight>>,
        stall_ns: Option<u64>,
    ) -> io::Result<()> {
        for slot in &mut *slots {
            slot.as_mut().unwrap().publish(ring)?;
        }
        let mut left = slots.len();
        let mut watch = stall_ns.map(Watch::new);
        while left != 0 {
            let full = left == self.depth;
            self.entered = true;
            while full || !ring.submission().is_empty() {
                let result = if full {
                    enter(ring, watch.as_ref())
                } else {
                    ring.submit()
                };
                match result {
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
                if ring.submission().is_empty() {
                    break;
                }
            }
            self.journal.clear();
            if !full && ring.completion().is_empty() {
                if inbox.is_closed() && inbox.is_empty() {
                    match enter(ring, watch.as_ref()) {
                        Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                        _ => {}
                    }
                } else {
                    self.wait(ring, inbox, watch.as_ref())?;
                }
            }
            let before = left;
            active_window(
                slots,
                ring.completion().map(|cqe| (cqe.user_data(), cqe.result())),
                &mut left,
            )?;
            if reset_after_progress(before, left) {
                watch = stall_ns.map(Watch::new);
            }
            if left != 0 {
                self.fill(ring, inbox, slots, &mut left)?;
            }
        }
        Ok(())
    }

    pub(super) fn freeze(
        &self,
        mut ring: IoUring,
        mut slots: Vec<Option<Flight>>,
        recovery: Recovery,
    ) {
        if !self.sparse {
            return recover(ring, slots, self.entered, recovery);
        }
        // An impossible SQ length, like a failed observation, cannot grant
        // permission to withdraw even one kernel-visible flight.
        let wave = self.journal.len();
        let pending = wave - frozen_cut(wave, self.entered, ring.submission().len());
        let total = outstanding(&slots);
        recovery.0.status.lock().unwrap().sparse = Some((total, total - pending));
        // No enter after withdrawal: queue_marker checks the real SQ length.
        active_count::withdraw_pending(&mut slots, &self.journal, pending, |job| {
            job.finish(Err(io::ErrorKind::BrokenPipe.into()));
        });
        let extent = slots.len();
        recover_slots(ring, slots, extent, recovery, spawn_reaper);
    }
}
