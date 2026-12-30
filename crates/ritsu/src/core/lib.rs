//! Prototype of the task core in `docs/task-core.md`. Not for use.
//!
//! A started task can move between workers. Nothing here is part of `ritsu`.
//!
//! On Windows it has tasks, timers and limits. Sockets are those of `ritsu`, which report to a driver
//! of their own there, and there are no signals and child processes.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

mod base;
pub mod closing;
#[cfg(all(unix, not(ritsu_core_model)))]
#[path = "../io/datagram.rs"]
mod datagram;
mod driver;
mod duty;
#[cfg(all(unix, not(ritsu_core_model)))]
mod future {
    //! The names that the files of `ritsu` use, see `io`.
    pub(crate) use crate::base::{race, try_join};
}
#[cfg(not(ritsu_core_model))]
mod executor;
pub mod group;
#[cfg(all(unix, not(ritsu_core_model)))]
pub mod io;
pub mod local;
#[cfg(not(ritsu_core_model))]
pub struct LocalExecutor(base::LocalQueue<executor::Poller>);
#[cfg(not(ritsu_core_model))]
impl Default for LocalExecutor {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg(not(ritsu_core_model))]
impl LocalExecutor {
    pub fn new() -> Self {
        Self(executor::Poller::owner())
    }
    pub fn spawn_local<T: 'static>(
        &self,
        f: impl std::future::Future<Output = T> + 'static,
    ) -> base::Task<T> {
        self.0.spawn_local(f)
    }
    pub fn tick(&self) -> bool {
        let _restore = executor::suspend();
        self.0.tick()
    }
    pub fn run_until<F: std::future::Future>(&self, f: F) -> F::Output {
        self.0.run_until(f)
    }
    pub fn run_until_with_spin_budget<F: std::future::Future>(
        &self,
        f: F,
        budget: u16,
    ) -> F::Output {
        self.0.run_until_with_spin_budget(f, budget)
    }
}
mod marks;
#[cfg(feature = "counters")]
pub mod metrics;
#[cfg(all(unix, not(ritsu_core_model)))]
pub mod net;
mod park;
pub mod place;
mod probe;
#[cfg(all(unix, not(ritsu_core_model)))]
#[path = "../process.rs"]
pub mod process;
pub mod readiness;
pub mod room;
pub mod runtime;
pub mod scope;
#[cfg(all(unix, not(ritsu_core_model)))]
#[path = "../signal.rs"]
pub mod signal;
mod slab;
pub mod source;
#[cfg(all(unix, not(ritsu_core_model)))]
pub mod split;
pub mod state;
pub mod supervise;
mod sys;
pub mod task;
pub mod term;
pub mod time;
mod timers;
#[cfg(all(unix, not(ritsu_core_model)))]
pub mod udp;
#[cfg(all(unix, not(ritsu_core_model)))]
pub mod unix;
mod waiters;
