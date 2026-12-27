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

/// Dynamic, reusable barrier. Each Party participates in the current
/// phase and all following phases until it is dropped. Registration and
/// phase completion are serialized.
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
    /// Phase zero is initial. Phase u64::MAX is terminal.
    pub fn phase(&self) -> u64 {
        self.0.round.lock().unwrap().phase
    }
    /// Number of registered parties.
    pub fn registered(&self) -> usize {
        self.0.round.lock().unwrap().parties
    }
    /// Enroll in the current phase. Returns None on count or phase exhaustion.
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

/// A unique registration. Drop deregisters even during a pending arrival.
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
    /// Return the newly entered phase. Cancelling a pending call retains
    /// this party's arrival. Calling again resumes the same round. After
    /// observing the final transition, subsequent calls return None.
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
