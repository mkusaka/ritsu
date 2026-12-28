use crate::primitives::DeferredEvent;
use crate::sys::sync::Mutex;
use std::sync::Arc;

#[path = "phaser_steps.rs"]
mod phaser_steps;
use phaser_steps::{enroll, phase_step};

#[derive(Default)]
struct Round {
    phase: u64,
    parties: usize,
    arrived: usize,
}
#[derive(Default)]
struct State {
    round: Mutex<Round>,
    changed: DeferredEvent,
}

/// A meeting point for a changing number of tasks. For a fixed number, use
/// [`Barrier`](super::Barrier).
///
/// Each task holds a [`Party`]. A phase completes when every party has arrived, and
/// the next one begins at once.
///
/// Dropping a party can complete the phase for the others. When the last party
/// leaves, the phase completes once more. After that the number stays the same
/// until a new party joins and arrives or leaves.
#[derive(Clone, Default)]
pub struct Phaser(Arc<State>);

impl Phaser {
    /// Create a phaser at phase zero without parties.
    pub fn new() -> Self {
        Self::default()
    }
    /// The number of the current phase, from zero. `u64::MAX` is the last one.
    pub fn phase(&self) -> u64 {
        self.0.round.lock().unwrap().phase
    }
    /// Number of registered parties.
    pub fn registered(&self) -> usize {
        self.0.round.lock().unwrap().parties
    }
    /// Join the current phase, which then waits for this party too. Returns None after
    /// the last phase or with `usize::MAX` parties.
    pub fn register(&self) -> Option<Party> {
        let mut round = self.0.round.lock().unwrap();
        let phase = round.phase;
        if !enroll(phase, &mut round.parties) {
            return None;
        }
        Some(Party {
            state: self.0.clone(),
            seat: None,
        })
    }
}

/// The place of one task in a [`Phaser`]. Dropping it leaves the phaser, also while a
/// call of [`arrive_and_wait`](Self::arrive_and_wait) is pending.
#[must_use]
pub struct Party {
    state: Arc<State>,
    seat: Option<u64>,
}
impl Party {
    fn step(&mut self, leave: bool) {
        let mut round = self.state.round.lock().unwrap();
        let Round {
            phase,
            parties,
            arrived,
        } = &mut *round;
        let advanced = phase_step(phase, parties, arrived, &mut self.seat, leave);
        drop(round);
        if advanced {
            self.state.changed.notify_guarded();
        }
    }
    /// Arrive, wait for the other parties and return the number of the phase that begins.
    ///
    /// Dropping the future does not take back the arrival. The next call continues the
    /// same wait. Returns None after the last phase.
    pub async fn arrive_and_wait(&mut self) -> Option<u64> {
        crate::coop::checkpoint().await;
        self.step(false);
        let start = self.seat?;
        loop {
            let now = self.state.round.lock().unwrap().phase;
            if now != start {
                self.seat = None;
                return Some(now);
            }
            let listener = self.state.changed.listen();
            let now = self.state.round.lock().unwrap().phase;
            if now == start {
                listener.await;
            }
        }
    }

    /// Equivalent to dropping the party.
    pub fn deregister(self) {
        drop(self);
    }
}
impl Drop for Party {
    fn drop(&mut self) {
        self.step(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_joins_after_the_last_phase_or_beyond_the_count() {
        for (phase, parties) in [(u64::MAX, 1), (0, usize::MAX)] {
            let phaser = Phaser::new();
            *phaser.0.round.lock().unwrap() = Round {
                phase,
                parties,
                arrived: 0,
            };
            assert!(phaser.register().is_none());
            assert_eq!(phaser.registered(), parties);
        }
    }
}
