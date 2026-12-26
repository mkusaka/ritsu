//! Reaps children whose handles were dropped while they were running.
use signal_hook::{consts::SIGCHLD, low_level, SigId};
use std::{
    io::{self, Read},
    os::unix::net::UnixStream,
    process::Child,
    sync::{Mutex, MutexGuard},
    thread,
    time::Duration,
};

struct Orphans {
    /// Not yet seen by the thread, which owns all others.
    incoming: Vec<Child>,
    /// The thread will look at `incoming` again.
    reaping: bool,
}

static ORPHANS: Mutex<Orphans> = Mutex::new(Orphans {
    incoming: Vec::new(),
    reaping: false,
});

fn lock() -> MutexGuard<'static, Orphans> {
    ORPHANS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reap by PID, never arbitrary children. An error means that the child no
/// longer exists.
fn alive(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

impl Orphans {
    fn ensure_thread(&mut self) {
        if self.incoming.is_empty() || self.reaping {
            return;
        }
        // Without a thread the entries stay here. The next launch or drop
        // tries again.
        self.reaping = thread::Builder::new()
            .name("ritsu-reaper".into())
            .spawn(reap)
            .is_ok();
    }
}

/// Take over the duty to reap a child. Checks only this child, so dropping
/// many costs the same for each. The check covers an exit whose signal the
/// thread has already consumed. A later exit sends a new one, and the thread
/// then finds the child under this lock.
pub(super) fn adopt(mut child: Child) {
    let mut orphans = lock();
    if alive(&mut child) {
        orphans.incoming.push(child);
    }
    orphans.ensure_thread();
}

/// Restart a missing thread.
pub(super) fn retry() {
    lock().ensure_thread();
}

struct ExitSignals {
    socket: UnixStream,
    action: SigId,
}

impl ExitSignals {
    fn new() -> io::Result<Self> {
        let (socket, sender) = UnixStream::pair()?;
        // A full socket must not block the handler. See Signal::new.
        sender.set_nonblocking(true)?;
        let action = low_level::pipe::register(SIGCHLD, sender)?;
        Ok(Self { socket, action })
    }
}

impl Drop for ExitSignals {
    fn drop(&mut self) {
        low_level::unregister(self.action);
    }
}

/// Uses a blocking read instead of the readiness driver, which orphans must
/// not keep alive.
fn reap() {
    let signals = ExitSignals::new();
    let mut children = Vec::new();
    loop {
        {
            let mut orphans = lock();
            children.append(&mut orphans.incoming);
            if children.is_empty() {
                orphans.reaping = false;
                return;
            }
        }
        // Outside the lock, so a drop never waits for this.
        children.retain_mut(alive);
        if children.is_empty() {
            continue;
        }
        match &signals {
            Ok(signals) => {
                let _ = (&signals.socket).read(&mut [0; 64]);
            }
            // Out of descriptors. Polling is slow but still reaps.
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}
