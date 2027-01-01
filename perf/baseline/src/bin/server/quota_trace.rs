//! Diagnostic only: trace the socket read's poll and its notification, not an echo after the read.
use rustix::{
    thread::gettid,
    time::{clock_gettime, ClockId},
};
use std::{
    fs::File,
    future::{poll_fn, Future},
    io::{BufWriter, Write},
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Wake, Waker},
};

type Log = Arc<Mutex<BufWriter<File>>>;
static LOGS: Mutex<Vec<Log>> = Mutex::new(Vec::new());

fn directory() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("QUOTA_TRACE_DIR").map(PathBuf::from))
        .as_ref()
}

thread_local! {
    static LOG: (i32, Log) = {
        let tid = gettid().as_raw_pid();
        let path = directory().unwrap().join(format!("server-{tid}.bin"));
        // Keep the whole single-arrival trace (12,500 exchanges plus setup) off disk until quit.
        let log = Arc::new(Mutex::new(BufWriter::with_capacity(2 << 20, File::create(path).unwrap())));
        LOGS.lock().unwrap().push(log.clone());
        (tid, log)
    };
}

fn mark(kind: u8, port: u16, sequence: u64) {
    let time = clock_gettime(ClockId::Monotonic);
    let ns = time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64;
    LOG.with(|(tid, log)| {
        let mut bytes = [0; 24];
        bytes[..8].copy_from_slice(&ns.to_le_bytes());
        bytes[8..16].copy_from_slice(&sequence.to_le_bytes());
        bytes[16..20].copy_from_slice(&tid.to_le_bytes());
        bytes[20..22].copy_from_slice(&port.to_le_bytes());
        bytes[22] = kind;
        log.lock().unwrap().write_all(&bytes).unwrap();
    });
}

pub(super) fn port(peer: impl FnOnce() -> std::io::Result<SocketAddr>) -> Option<u16> {
    directory().map(|_| peer().unwrap().port())
}

pub(super) fn compute(kind: u8) {
    if directory().is_some() {
        mark(kind, 0, 0);
    }
}

pub(super) fn flush() {
    for log in LOGS.lock().unwrap().iter() {
        log.lock().unwrap().flush().unwrap();
    }
}

struct Notice(u16, Waker);
impl Wake for Notice {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        mark(b'W', self.0, 0);
        self.1.wake_by_ref();
    }
}

pub(super) struct Socket {
    port: Option<u16>,
    notice: Option<(Waker, Waker)>,
}

impl Socket {
    pub(super) fn new(peer: impl FnOnce() -> std::io::Result<SocketAddr>) -> Self {
        Self {
            port: port(peer),
            notice: None,
        }
    }

    pub(super) async fn read<T>(&mut self, read: impl Future<Output = T>) -> T {
        let Some(port) = self.port else {
            return read.await;
        };
        let mut read = std::pin::pin!(read);
        poll_fn(|cx| {
            if self
                .notice
                .as_ref()
                .is_some_and(|(task, _)| !task.will_wake(cx.waker()))
            {
                self.notice = None;
            }
            let (_, wrapper) = self.notice.get_or_insert_with(|| {
                let task = cx.waker().clone();
                (task.clone(), Arc::new(Notice(port, task)).into())
            });
            mark(b'P', port, 0);
            read.as_mut().poll(&mut Context::from_waker(wrapper))
        })
        .await
    }

    pub(super) fn complete(&self, frame: &[u8]) {
        if let Some(port) = self.port {
            mark(
                b'R',
                port,
                u64::from_le_bytes(frame[8..16].try_into().unwrap()),
            );
        }
    }
}
