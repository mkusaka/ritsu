//! All transitions hold the same gate, including the request to wake the lookout.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) const FAST_MS: u64 = 1;
#[cfg_attr(verus_only, verus_verify)]
pub(crate) const SLOW_MS: u64 = 10;
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Cadence {
    pub(crate) left: u8,
    pub(crate) confirming: bool,
}

#[cfg_attr(verus_only, verus_verify)]
impl Cadence {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.left == 0, out.confirming == startup))]
    pub(crate) fn new(startup: bool) -> Self {
        Self {
            left: 0,
            confirming: startup,
        }
    }

    #[cfg_attr(verus_only, verus_spec(ms => ensures
        ms == if self.left > 0 || self.confirming { FAST_MS } else { SLOW_MS },
        0 < ms <= SLOW_MS,
    ))]
    pub(crate) fn millis(&self) -> u64 {
        if self.left > 0 || self.confirming {
            FAST_MS
        } else {
            SLOW_MS
        }
    }

    #[cfg_attr(verus_only, verus_spec(ensures
        final(self).left == if found { hold as int } else if old(self).left > 0 {
            old(self).left - 1
        } else { 0 },
        final(self).confirming == (!found && retry && old(self).left == 0 && !old(self).confirming),
    ))]
    pub(crate) fn sampled(&mut self, found: bool, retry: bool, hold: u8) {
        // A slow look can buy one fast confirmation; a fast look cannot.
        self.confirming = !found && retry && self.left == 0 && !self.confirming;
        self.left = if found {
            hold
        } else {
            self.left.saturating_sub(1)
        };
    }

    #[cfg_attr(verus_only, verus_spec(ensures
        final(self).left == if old(self).left > elapsed { old(self).left - elapsed } else { 0 },
        final(self).confirming == (final(self).left == 0 && elapsed as int >= SLOW_MS - FAST_MS),
    ))]
    pub(crate) fn after_rest(&mut self, elapsed: u8) {
        self.left = self.left.saturating_sub(elapsed);
        // The idle gap pays for a short baseline even if the hold expired.
        self.confirming = self.left == 0 && u64::from(elapsed) >= SLOW_MS - FAST_MS;
    }
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Work {
    None,
    Retry,
    Help,
}

#[cfg_attr(verus_only, verus_verify)]
#[cfg_attr(verus_only, verus_spec(result => ensures
    (result is Help) == (available && before == now),
    (result is Retry) == (available && before != now),
))]
pub(crate) fn waiting_work(before: u32, now: u32, available: bool) -> Work {
    if !available {
        Work::None
    } else if before == now {
        Work::Help
    } else {
        Work::Retry
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct State {
    pub(crate) sleepers: usize,
    pub(crate) quiet: bool,
    pub(crate) resting: bool,
    pub(crate) stopped: bool,
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Stop,
    Rest,
    Wait,
    Collect,
}

#[cfg_attr(verus_only, verus_verify)]
impl State {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.sleepers == 0, !out.quiet, !out.resting, !out.stopped,
    ))]
    pub(crate) fn new() -> Self {
        Self {
            sleepers: 0,
            quiet: false,
            resting: false,
            stopped: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).sleepers < usize::MAX,
        ensures final(self).sleepers == old(self).sleepers + 1,
            final(self).quiet == old(self).quiet, final(self).resting == old(self).resting,
            final(self).stopped == old(self).stopped,
    ))]
    pub(crate) fn enter(&mut self) {
        self.sleepers += 1;
    }

    /// The caller must signal before unlocking, even if another worker is leaving too.
    #[must_use]
    #[cfg_attr(verus_only, verus_spec(signal =>
        requires old(self).sleepers > 0,
        ensures final(self).sleepers + 1 == old(self).sleepers,
            !final(self).quiet, !final(self).resting, signal == old(self).resting,
            final(self).stopped == old(self).stopped,
    ))]
    pub(crate) fn leave(&mut self) -> bool {
        self.sleepers -= 1;
        self.quiet = false;
        let signal = self.resting;
        self.resting = false;
        signal
    }

    #[cfg_attr(verus_only, verus_spec(ensures
        final(self).stopped, !final(self).resting, final(self).sleepers == old(self).sleepers,
        final(self).quiet == old(self).quiet,
    ))]
    pub(crate) fn stop(&mut self) {
        self.stopped = true;
        self.resting = false;
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires before.len() == now.len(), now.len() > 0, !old(self).resting,
        ensures final(self).sleepers == old(self).sleepers,
            final(self).stopped == old(self).stopped,
            (out is Stop) == old(self).stopped,
            final(self).quiet == (if old(self).stopped { old(self).quiet } else { old(self).sleepers == now.len() }),
            final(self).resting == (out is Rest),
            (out is Rest) == (!old(self).stopped && old(self).quiet && old(self).sleepers == now.len()),
            (out is Collect) == (!old(self).stopped && old(self).sleepers == 0 && before@ == now@),
    ))]
    pub(crate) fn look(&mut self, before: &[u32], now: &[u32]) -> Action {
        if self.stopped {
            return Action::Stop;
        }
        let all = self.sleepers == now.len();
        self.resting = all && self.quiet;
        self.quiet = all;
        if self.resting {
            return Action::Rest;
        }
        if self.sleepers != 0 {
            return Action::Wait;
        }
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(invariant
            i <= now.len(), before.len() == now.len(), now.len() > 0,
            !old(self).stopped, old(self).sleepers == 0,
            !self.resting, !self.quiet, !self.stopped, self.sleepers == 0,
            forall|j: int| 0 <= j < i ==> before@[j] == now@[j],
            decreases now.len() - i,
        ))]
        while i < now.len() {
            if before[i] != now[i] {
                return Action::Wait;
            }
            i += 1;
        }
        #[cfg(verus_only)]
        proof! { assert(before@ =~= now@); }
        Action::Collect
    }
}
