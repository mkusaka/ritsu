//! One owner and one peer at a time. The two SC fences order announcements:
//! the later observer cannot read a clear older than the earlier announcement.
use super::{fence, Acquire, AtomicBool, Relaxed, Release, SeqCst};

pub(super) struct Claims {
    pub(super) local: AtomicBool,
    pub(super) peer: AtomicBool,
}

impl Claims {
    pub(super) fn announce(&self) -> bool {
        self.local.store(true, Relaxed);
        fence(SeqCst);
        if self.peer.load(Acquire) {
            self.local.store(false, Release);
            return false;
        }
        true
    }

    pub(super) fn reserve(&self) -> bool {
        if self
            .peer
            .compare_exchange(false, true, Acquire, Relaxed)
            .is_err()
        {
            return false;
        }
        fence(SeqCst);
        true
    }

    pub(super) fn ready(&self) -> bool {
        !self.local.load(Acquire)
    }

    pub(super) fn finish(&self, local: bool) {
        let flag = if local { &self.local } else { &self.peer };
        flag.store(false, Release);
    }
}
