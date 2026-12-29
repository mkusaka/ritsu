//! The names of `ritsu` that its own tests use, for the new core.
#![allow(dead_code, unused_imports)]
#[cfg(not(unix))]
pub use ritsu::io;
#[cfg(all(target_os = "linux", feature = "uring"))]
pub use ritsu::uring;
pub use ritsu::{blocking, files, fs, future, stdio, time};
#[cfg(unix)]
pub mod io {
    pub use ritsu::io::*;
    pub use ritsu_core_proto::io::{
        Async, PollState, SocketBuilder, TcpListener, TcpStream, UdpSocket, UnixDatagram,
        UnixListener, UnixStream,
    };
}
use ritsu_core_proto::{
    group::TaskGroup,
    runtime::{self, Builder},
    task::{Handle, JoinError},
};
#[cfg(unix)]
pub use ritsu_core_proto::{process, signal};
use std::{convert::Infallible, future::Future, io::Result, sync::OnceLock};

/// The tests make a new executor for each step and go on with the same signal or child. A source of
/// the new core stays with the runtime in which it first waited, so all steps share one.
pub struct LocalExecutor(&'static runtime::Runtime);
impl LocalExecutor {
    pub fn new() -> Self {
        static SHARED: OnceLock<runtime::Runtime> = OnceLock::new();
        Self(SHARED.get_or_init(|| Builder::new(2).build().unwrap()))
    }
    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        self.0.block_on(future)
    }
}

pub struct Runtime(runtime::Runtime);
impl Runtime {
    pub fn new(workers: usize, _: usize) -> Result<Self> {
        Builder::new(workers).build().map(Self)
    }
    pub fn with_work_stealing(workers: usize, _: usize) -> Result<Self> {
        Self::new(workers, 0)
    }
    pub fn spawn<F>(&self, future: F) -> std::result::Result<Handle<F::Output>, Infallible>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        Ok(self.0.spawn(future))
    }
    pub fn group<T: Send + 'static>(&self) -> Group<T> {
        Group(self.0.group())
    }
    pub fn bounded(workers: usize, capacity: usize) -> Result<Self> {
        Builder::new(workers).limit(capacity).build().map(Self)
    }
    pub fn spawner(&self) -> runtime::Spawner {
        self.0.spawner()
    }
    pub fn shutdown_background(self) {
        self.0.shutdown_background();
    }
    pub fn shutdown_timeout(
        self,
        limit: std::time::Duration,
    ) -> std::result::Result<(), runtime::Stuck> {
        self.0.shutdown(limit)
    }
    pub fn shutdown_graceful(
        self,
        grace: std::time::Duration,
        limit: std::time::Duration,
    ) -> std::result::Result<(), runtime::Stuck> {
        self.0.shutdown_graceful(grace, limit)
    }
    pub fn shutdown(self) {
        self.0.shutdown(std::time::Duration::from_secs(60)).unwrap();
    }
}

pub struct Group<T>(TaskGroup<T>);
impl<T: Send + 'static> Group<T> {
    pub fn spawn<F>(&mut self, future: F) -> std::result::Result<(), Infallible>
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.0.spawn(future);
        Ok(())
    }
    pub async fn join_all(self) -> Vec<std::result::Result<T, JoinError>> {
        self.0.join_all().await
    }
}
