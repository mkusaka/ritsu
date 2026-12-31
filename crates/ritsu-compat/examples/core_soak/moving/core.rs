//! The names that the load needs, on the new core.
use ritsu_core_proto::{
    net,
    runtime::{Builder, Runtime, Spawner, Spread},
    scope::{Limits, Scope},
    task::{Handle, JoinError},
};
use std::{future::Future, io, net::SocketAddr, time::Duration};

pub use net::{TcpListener, TcpStream};
pub use ritsu_core_proto::source::sleep;

/// Far above what a round needs. Reaching it is a fault.
const LIMIT: usize = 20_000;

pub struct Core(Runtime);
#[derive(Clone)]
pub struct Spawn(Spawner);
pub type Task<T> = Handle<T>;

/// What a runtime holds between two rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held(ritsu_core_proto::runtime::Inventory);

impl Core {
    pub fn new(workers: usize, spread: &str) -> Self {
        let spread = match spread {
            "own" => Spread::Own,
            "shortest" => Spread::Shortest,
            "home" => Spread::Home,
            _ => panic!("spread is own, shortest or home"),
        };
        let builder = Builder::new(workers).spread(spread).limit(LIMIT);
        #[cfg(ritsu_candidate_soak)]
        let builder = builder.replacement_candidate(
            std::env::var("PROTO_CANDIDATE_LAYOUT").as_deref() == Ok("owned"),
        );
        Self(builder.build().unwrap())
    }
    pub fn spawner(&self) -> Spawn {
        Spawn(self.0.spawner())
    }
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.0.block_on(future)
    }
    pub fn shutdown(self, limit: Duration) -> Result<(), String> {
        self.0.shutdown(limit).map_err(|stuck| stuck.to_string())
    }
}

impl Spawn {
    pub fn spawn<F>(&self, future: F) -> Task<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.spawn(future)
    }
    pub fn held(&self) -> Held {
        Held(self.0.inventory())
    }
    pub fn report(&self) -> String {
        self.0.report()
    }
}

pub fn is_cancelled(error: &JoinError) -> bool {
    error.is_cancelled()
}

pub async fn accept(listener: &TcpListener) -> io::Result<TcpStream> {
    listener.accept().await
}

pub async fn connect(address: SocketAddr) -> io::Result<TcpStream> {
    // The new core has no connect of its own yet. On loopback this does not wait.
    TcpStream::from_std(std::net::TcpStream::connect(address)?)
}

pub fn spawn_local<F: Future<Output = ()> + 'static>(future: F) {
    ritsu_core_proto::local::spawn_local(future).detach();
}

/// A client with limits for tasks, bytes, jobs and time that asks for more than it gets.
pub async fn scopes(spawn: &Spawn, number: u64) {
    let expires = number.is_multiple_of(3);
    let scope = Scope::new(
        spawn.0.clone(),
        Limits {
            tasks: Some(4),
            bytes: Some(1000),
            jobs: Some(1),
            time: expires.then_some(Duration::from_millis(5)),
        },
    );
    let mut tasks = Vec::new();
    for id in 0..12u64 {
        let inner = scope.clone();
        let work = async move {
            let _bytes = inner.charge(300 + id as usize).await;
            let _ = inner.block(move || id * 2).await;
            // A child of the same scope. It finds a place, waits or is refused.
            let child = Spawner::current()
                .unwrap()
                .spawn(sleep(Duration::from_micros(100)));
            let _ = child.await;
            if id == 7 && expires {
                std::future::pending::<()>().await;
            }
        };
        if id.is_multiple_of(4) {
            // Refused if the scope is full.
            tasks.extend(scope.try_spawn(work).ok());
        } else {
            tasks.extend(scope.spawn_wait(work).await.ok());
        }
    }
    for task in tasks {
        let _ = task.await;
    }
    if !expires {
        let used = scope.used();
        assert_eq!(
            (used.tasks, used.bytes, used.jobs),
            (Some(0), Some(0), Some(0))
        );
    }
}
