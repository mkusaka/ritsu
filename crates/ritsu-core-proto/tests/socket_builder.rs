//! Socket cases shared with the public runtime, using this core's descriptor table.
#![cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
mod shim;
#[cfg(target_os = "macos")]
use shim::io::UdpSocket;
use shim::{
    io::{SocketBuilder, TcpListener, TcpStream},
    time::timeout,
    LocalExecutor,
};
use std::{
    future::Future,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::{AsFd, AsRawFd},
    time::Duration,
};

fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(20), future))
        .expect("test timed out")
}
fn loopback() -> SocketAddr {
    ([127, 0, 0, 1], 0).into()
}
async fn accept_one(listener: &TcpListener, client: TcpStream) -> (TcpStream, TcpStream) {
    (client, listener.accept().await.unwrap())
}
include!("../../ritsu/tests/cases/socket_builder.rs");

mod descriptor {
    use super::{
        shim::io::{Async, PollState},
        timeout, LocalExecutor,
    };
    use std::{
        io::{self, Read, Write},
        os::{fd::AsRawFd, unix::net::UnixStream},
        sync::{
            atomic::{AtomicUsize, Ordering::SeqCst},
            Arc,
        },
        task::{Context, Poll, Wake, Waker},
        time::Duration,
    };
    mod coop {
        pub use ritsu::{coop::DEFAULT_BUDGET, internal::budget::scoped};
    }
    const LIMIT: Duration = Duration::from_secs(20);
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, SeqCst);
        }
    }
    impl Count {
        fn get(&self) -> usize {
            self.0.load(SeqCst)
        }
    }
    fn byte(mut fd: &UnixStream) -> io::Result<u8> {
        let mut byte = [0];
        fd.read_exact(&mut byte).map(|_| byte[0])
    }
    include!("../../ritsu/src/io/descriptor_tests.rs");
}

#[test]
fn cancelling_a_connect_closes_the_started_socket() {
    use ritsu::{coop::DEFAULT_BUDGET, internal::budget};
    use std::task::{Context, Waker};
    within(async {
        let builder = SocketBuilder::new();
        let listener = builder.listen(loopback()).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut connect = Box::pin(builder.connect(addr));
        // Hold the first writable check even if loopback connects immediately.
        budget::scoped(|| {
            for _ in 0..DEFAULT_BUDGET {
                budget::spend();
            }
            assert!(connect
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        });
        let mut server = listener.accept().await.unwrap();
        drop(connect);
        assert_eq!(server.read(&mut [0]).await.unwrap(), 0);
    });
}

mod polling {
    use super::{shim as ritsu, within};
    include!("../../ritsu/tests/cases/poll_state.rs");
}
