use mini_redis::server;
use ritsu::{io::TcpListener, runtime::Spawner, time, Runtime};
use std::{future::Future, net::SocketAddr, time::Duration};

pub fn run(test: impl Future<Output = ()>) {
    Runtime::new(1, 256).unwrap().block_on(async {
        time::timeout(Duration::from_secs(10), test)
            .await
            .expect("mini-redis test timed out");
    });
}

pub fn start_server() -> SocketAddr {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    Spawner::current()
        .unwrap()
        .spawn(server::run(listener, std::future::pending::<()>()))
        .unwrap()
        .detach();
    addr
}
