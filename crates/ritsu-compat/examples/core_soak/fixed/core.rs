//! The same names on the present core of `ritsu`, to compare.
use ritsu::{
    io,
    runtime::{JoinError, RemoteTask, Runtime, Spawner},
};
use std::{future::Future, io::Result, net::SocketAddr, time::Duration};

pub use io::{TcpListener, TcpStream};
pub use ritsu::time::sleep;

const CAPACITY: usize = 5_000;

pub struct Core(Runtime);
#[derive(Clone)]
pub struct Spawn(Spawner);
pub type Task<T> = RemoteTask<T>;

/// Tasks. This core does not count the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held(usize);

impl Core {
    pub fn new(workers: usize, _: &str) -> Self {
        Self(Runtime::with_work_stealing(workers, CAPACITY).unwrap())
    }
    pub fn spawner(&self) -> Spawn {
        Spawn(self.0.spawner())
    }
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.0.block_on(future)
    }
    pub fn shutdown(self, limit: Duration) -> std::result::Result<(), String> {
        let stuck = self.0.shutdown_timeout(limit);
        stuck.map_err(|stuck| stuck.to_string())
    }
}

impl Spawn {
    pub fn spawn<F>(&self, future: F) -> Task<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.spawn(future).expect("the runtime has room")
    }
    pub fn held(&self) -> Held {
        Held(self.0.outstanding_tasks())
    }
    pub fn report(&self) -> String {
        format!("{:?}. This core says no more.", self.held())
    }
}

pub fn is_cancelled(error: &JoinError) -> bool {
    error.is_cancelled()
}

pub async fn accept(listener: &TcpListener) -> Result<TcpStream> {
    listener.accept().await.map(|(stream, _)| stream)
}

pub async fn connect(address: SocketAddr) -> Result<TcpStream> {
    TcpStream::connect(address).await
}

/// A started task never moves here, so this only has to be a task.
pub fn spawn_local<F: Future<Output = ()> + Send + 'static>(future: F) {
    let spawner = Spawner::current().unwrap();
    let task = spawner.spawn(future);
    task.expect("the runtime has room").detach();
}

/// This core has no scopes.
pub async fn scopes(_: &Spawn, _: u64) {}
