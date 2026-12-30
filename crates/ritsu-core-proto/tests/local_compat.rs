//! Exercise the owner queue with unchanged clients, including tests with inner
//! attributes and nested modules. Only LocalExecutor changes in this shim.
#![cfg(not(miri))]
extern crate ritsu as present;
extern crate self as ritsu;
pub use present::*;
pub use ritsu_core_proto::LocalExecutor;

// TestClock::run_until takes the concrete present executor. Drive the same
// clock with its external-executor hook and the prototype's tick instead.
#[cfg(feature = "test-clock")]
pub mod time {
    use present::internal::test_clock::{drive, Others};
    pub use present::time::*;

    #[derive(Default)]
    pub struct TestClock(present::time::TestClock);
    impl TestClock {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn run_until<F: std::future::Future>(
            &self,
            owner: &super::LocalExecutor,
            future: F,
        ) -> F::Output {
            let others = || {
                if owner.tick() {
                    Others::Ran
                } else {
                    Others::Idle
                }
            };
            self.0
                .enter(|| owner.run_until(drive(&self.0, future, others)))
        }
    }
}

#[path = "../../ritsu/tests/abandoned.rs"]
mod abandoned_cases;
#[path = "../../ritsu/tests/actor.rs"]
mod actor_cases;
#[path = "../../ritsu/tests/cancellation.rs"]
mod cancellation_cases;
#[path = "../../ritsu/tests/channel.rs"]
mod channel_cases;
#[path = "../../ritsu/tests/committed.rs"]
mod committed_cases;
#[path = "../../ritsu/tests/cooperative.rs"]
mod cooperative_cases;
#[path = "../../ritsu/tests/dispatch.rs"]
mod dispatch_cases;
#[path = "../../ritsu/tests/executor.rs"]
mod executor_cases;
#[path = "../../ritsu/tests/fanout.rs"]
mod fanout_cases;
#[path = "../../ritsu/tests/future.rs"]
mod future_cases;
#[path = "../../ritsu/tests/future_set.rs"]
mod future_set_cases;
#[path = "../../ritsu/tests/groups.rs"]
mod groups_cases;
#[path = "../../ritsu/tests/interval.rs"]
mod interval_cases;
#[path = "../../ritsu/tests/join.rs"]
mod join_cases;
#[path = "../../ritsu/tests/mailbox.rs"]
mod mailbox_cases;
#[path = "../../ritsu/tests/phaser.rs"]
mod phaser_cases;
#[path = "../../ritsu/tests/pipe.rs"]
mod pipe_cases;
#[path = "../../ritsu/tests/poll_cleanup.rs"]
mod poll_cleanup_cases;
#[path = "../../ritsu/tests/priority.rs"]
mod priority_cases;
#[path = "../../ritsu/tests/rendezvous.rs"]
mod rendezvous_cases;
#[path = "../../ritsu/tests/root_probe.rs"]
mod root_probe_cases;
#[path = "../../ritsu/tests/stream.rs"]
mod stream_cases;
#[path = "../../ritsu/tests/sync.rs"]
mod sync_cases;
#[path = "../../ritsu/tests/task_local.rs"]
mod task_local_cases;
#[path = "../../ritsu/tests/teardown.rs"]
mod teardown_cases;
#[path = "../../ritsu/tests/time.rs"]
mod time_cases;
#[path = "../../ritsu/tests/timer_edges.rs"]
mod timer_edges_cases;
