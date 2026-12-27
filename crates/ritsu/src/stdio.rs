//! The standard input, output and error of this process.
//!
//! ```no_run
//! use ritsu::{io::BufReader, stdio, LocalExecutor};
//!
//! LocalExecutor::new().run_until(async {
//!     let mut input = BufReader::with_capacity(8 * 1024, stdio::stdin())?;
//!     let mut line = Vec::new();
//!     while input.read_until(b'\n', &mut line, 64 * 1024).await? > 0 {
//!         stdio::stdout().write_all(&line).await?;
//!         line.clear();
//!     }
//!     std::io::Result::Ok(())
//! })?;
//! # std::io::Result::Ok(())
//! ```
//!
//! Standard descriptors are often shared with a shell or other processes.
//! Making them nonblocking would affect everyone, and regular files cannot
//! use the readiness driver. Each stream therefore owns one lazily started
//! blocking thread for the whole process. All handles of a stream share it.
//!
//! The threads are never joined. A read that waits for input cannot be
//! interrupted, but neither a runtime shutdown nor the end of main waits
//! for it.
use crate::{
    blocking::{Pool, Rejected},
    io::{AsyncRead, AsyncWrite},
    primitives::Event,
};
use std::{
    io::{self, Read, Write},
    sync::{Mutex, MutexGuard, OnceLock},
};

/// Bytes requested from the OS by one background read.
const INPUT: usize = 8 * 1024;
/// Bytes accepted by one write.
const OUTPUT: usize = 64 * 1024;

/// Return a handle to the stdin of this process.
pub fn stdin() -> Stdin {
    Stdin(())
}
/// Return a handle to the stdout of this process.
pub fn stdout() -> Stdout {
    Stdout(())
}
/// Return a handle to the stderr of this process.
pub fn stderr() -> Stderr {
    Stderr(())
}

/// Asynchronous stdin. See [Stdin::read] for cancellation.
#[derive(Debug)]
pub struct Stdin(());
/// Asynchronous stdout. See [Stdout::write] for cancellation.
#[derive(Debug)]
pub struct Stdout(());
/// Asynchronous stderr. See [Stderr::write] for cancellation.
#[derive(Debug)]
pub struct Stderr(());

impl Stdin {
    /// Read available bytes. Zero on a nonempty buffer is EOF. A terminal
    /// can deliver more input after EOF.
    ///
    /// Nothing is read from the OS before the first call. Cancellation does
    /// not stop the background read. Its bytes are kept for the next call
    /// on any handle, so Ritsu readers lose nothing. Until input arrives,
    /// that read also holds the lock of [std::io::stdin], and a child
    /// process sharing stdin may miss the bytes it takes.
    pub async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        static SHARED: OnceLock<Input> = OnceLock::new();
        let input = started(&SHARED, || Input::new(receive))?;
        input.read(bytes).await
    }
}
impl AsyncRead for Stdin {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        Self::read(self, dst).await
    }
}

macro_rules! output {
    ($kind:ty, $target:path) => {
        impl $kind {
            /// Write a prefix directly to the descriptor, after anything
            /// that [std::io] still buffers for it. Returns the exact
            /// number of bytes accepted by the OS, so a completed write
            /// survives an immediate exit. An error means that none of
            /// these bytes were or will be written. At most 64 KiB are
            /// copied and written per call. If another process made the
            /// descriptor nonblocking, this waits for space. On systems
            /// other than Linux and macOS the bytes pass through the
            /// buffer of [std::io], and an error leaves their fate unknown.
            ///
            /// Cancellation does not revoke bytes already handed to the
            /// thread. It still writes them, before those of any following
            /// call, unless the process exits first. Do not hold the lock
            /// of the matching [std::io] handle while waiting for this.
            pub async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                static SHARED: OnceLock<Pool> = OnceLock::new();
                let pool = started(&SHARED, || Pool::new(1, 1))?;
                write(pool, bytes, |bytes| deliver($target().lock(), bytes)).await
            }

            /// Write everything in order. Cancellation or an error leaves
            /// an unknown prefix written. Use [crate::io::Transfer] to
            /// retain its length.
            pub async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
                crate::io::Transfer::new(bytes).write_all(self).await
            }
        }
        impl AsyncWrite for $kind {
            async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
                Self::write(self, src).await
            }
        }
    };
}
output!(Stdout, io::stdout);
output!(Stderr, io::stderr);

/// Block until the descriptor may be usable again.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait(descriptor: &impl std::os::fd::AsFd, direction: rustix::event::PollFlags) {
    use rustix::event::{poll, PollFd, PollFlags};
    let mut entries = [PollFd::new(descriptor, direction)];
    let result = poll(&mut entries, None);
    // Some devices cannot be polled. Never retry them in a tight loop.
    if result.is_err() || entries[0].revents().contains(PollFlags::NVAL) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Another process sharing the descriptor can make it nonblocking.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn receive(bytes: &mut [u8]) -> io::Result<usize> {
    loop {
        match io::stdin().read(bytes) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait(&io::stdin(), rustix::event::PollFlags::IN)
            }
            result => return result,
        }
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn receive(bytes: &mut [u8]) -> io::Result<usize> {
    io::stdin().read(bytes)
}

/// Bypass the buffer of the target. It could keep bytes of a failed call
/// and print them later, after the caller has retried.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn deliver(mut target: impl Write + std::os::fd::AsFd, bytes: &[u8]) -> io::Result<usize> {
    use rustix::{event::PollFlags, io::Errno};
    // Text printed earlier goes first. A failed flush keeps only what was
    // not written, so repeating it duplicates nothing.
    while let Err(error) = target.flush() {
        match error.kind() {
            io::ErrorKind::WouldBlock => wait(&target, PollFlags::OUT),
            io::ErrorKind::Interrupted => (),
            _ => return Err(error),
        }
    }
    let mut count = 0;
    while count < bytes.len() {
        match rustix::io::write(&target, &bytes[count..]) {
            Ok(0) => break,
            Ok(written) => count += written,
            Err(Errno::INTR) => (),
            Err(Errno::AGAIN) => wait(&target, PollFlags::OUT),
            // Report the prefix. A lasting error returns with the next call.
            Err(_) if count > 0 => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(count)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn deliver(mut target: impl Write, bytes: &[u8]) -> io::Result<usize> {
    target.write_all(bytes)?;
    target.flush()?;
    Ok(bytes.len())
}

/// Failure to start a thread is not remembered. A loser of a race drops its
/// unused pool, which ends the extra thread.
fn started<T>(
    shared: &'static OnceLock<T>,
    start: impl FnOnce() -> io::Result<T>,
) -> io::Result<&'static T> {
    if let Some(value) = shared.get() {
        return Ok(value);
    }
    let value = start()?;
    Ok(shared.get_or_init(|| value))
}

fn rejected<F>(reason: Rejected<F>) -> io::Error {
    io::Error::other(format!("standard stream thread rejected work: {reason}"))
}

async fn write(
    pool: &'static Pool,
    bytes: &[u8],
    target: fn(&[u8]) -> io::Result<usize>,
) -> io::Result<usize> {
    crate::coop::checkpoint().await;
    if bytes.is_empty() {
        return Ok(0);
    }
    let bytes = bytes[..bytes.len().min(OUTPUT)].to_vec();
    let written = pool.submit_wait(move || target(&bytes)).await;
    match written.map_err(rejected)?.await {
        Ok(result) => result,
        Err(_) => Err(io::Error::other("standard stream write panicked")),
    }
}

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    consumed: usize,
    /// EOF or an error, reported to one reader after the bytes.
    end: Option<io::Result<()>>,
    /// The thread owes a result. At most one read is in flight.
    reading: bool,
}

include!("stdio_steps.rs");
macro_rules! input_items { ($($item:item)*) => { $($item)* }; }
input_steps!(input_items);

/// A blocking read into the given buffer.
type Source = dyn Fn(&mut [u8]) -> io::Result<usize> + Send + Sync;

/// Outlives every reader, so a cancelled read leaves its bytes here.
struct Input {
    pool: Pool,
    source: Box<Source>,
    buffer: Mutex<Buffer>,
    arrived: Event,
}

impl Input {
    fn new(
        source: impl Fn(&mut [u8]) -> io::Result<usize> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Ok(Self {
            pool: Pool::new(1, 1)?,
            source: Box::new(source),
            buffer: Mutex::default(),
            arrived: Event::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Buffer> {
        self.buffer.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn read(&'static self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        loop {
            crate::coop::checkpoint().await;
            let arrived = {
                let mut buffer = self.lock();
                let start = buffer.consumed;
                match input_action(
                    start,
                    buffer.bytes.len(),
                    dst.len(),
                    buffer.end.is_some(),
                    buffer.reading,
                ) {
                    InputAction::Bytes(count) => {
                        let stop = start + count;
                        dst[..count].copy_from_slice(&buffer.bytes[start..stop]);
                        buffer.consumed = stop;
                        return Ok(count);
                    }
                    InputAction::Terminal => return buffer.end.take().unwrap().map(|()| 0),
                    InputAction::Start => {
                        self.pool.submit(|| self.fill()).map_err(rejected)?;
                        buffer.reading = true;
                    }
                    InputAction::Wait => {}
                }
                // The thread publishes under this lock before it notifies.
                self.arrived.listen()
            };
            arrived.await;
        }
    }

    fn fill(&self) {
        let mut bytes = vec![0; INPUT];
        let result = crate::blocking::isolated(|| loop {
            match (self.source)(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result,
            }
        })
        .unwrap_or_else(|()| Err(io::Error::other("standard stream read panicked")));
        let (count, end) = input_result(result);
        bytes.truncate(count);
        {
            let mut buffer = self.lock();
            buffer.end = end;
            buffer.bytes = bytes;
            buffer.consumed = 0;
            buffer.reading = false;
        }
        self.arrived.notify_guarded();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{future::join, time::timeout, LocalExecutor};
    use std::{
        future::Future,
        pin::pin,
        sync::mpsc,
        task::{Context, Waker},
        time::Duration,
    };

    fn within<T>(future: impl Future<Output = T>) -> T {
        LocalExecutor::new()
            .run_until(timeout(Duration::from_secs(60), future))
            .expect("the stream thread made no progress")
    }

    type Feed = mpsc::Sender<io::Result<Vec<u8>>>;
    fn input() -> (Feed, &'static Input) {
        let (feed, source) = mpsc::channel::<io::Result<Vec<u8>>>();
        let source = Mutex::new(source);
        let input = Input::new(move |dst| {
            // A closed feed is a permanent EOF.
            let next = source.lock().unwrap().recv().unwrap_or(Ok(Vec::new()))?;
            dst[..next.len()].copy_from_slice(&next);
            Ok(next.len())
        });
        (feed, Box::leak(Box::new(input.unwrap())))
    }

    #[test]
    fn a_cancelled_read_leaves_its_bytes_to_the_next_one() {
        let (feed, input) = input();
        let mut bytes = [0; 8];
        assert!(pin!(input.read(&mut bytes))
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        feed.send(Ok(b"abc".to_vec())).unwrap();
        assert_eq!(within(input.read(&mut bytes[..2])).unwrap(), 2);
        assert_eq!(within(input.read(&mut bytes[2..])).unwrap(), 1);
        assert_eq!(&bytes[..3], b"abc");
        assert_eq!(within(input.read(&mut [])).unwrap(), 0);
    }

    #[test]
    fn panicking_source_releases_the_read_slot() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let first = AtomicBool::new(true);
        let input = Input::new(move |dst| {
            assert!(!first.swap(false, Ordering::Relaxed), "failed read");
            dst[0] = 42;
            Ok(1)
        })
        .unwrap();
        let input = Box::leak(Box::new(input));
        let mut bytes = [0];
        let error = within(input.read(&mut bytes)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(!input.lock().reading);
        assert_eq!(within(input.read(&mut bytes)).unwrap(), 1);
        assert_eq!(bytes, [42]);
    }

    #[test]
    fn errors_and_eof_are_reported_once_and_do_not_stop_the_stream() {
        let (feed, input) = input();
        let mut bytes = [0; 8];
        feed.send(Err(io::ErrorKind::Interrupted.into())).unwrap();
        feed.send(Err(io::ErrorKind::PermissionDenied.into()))
            .unwrap();
        feed.send(Ok(Vec::new())).unwrap();
        feed.send(Ok(b"more".to_vec())).unwrap();
        let error = within(input.read(&mut bytes)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(within(input.read(&mut bytes)).unwrap(), 0);
        assert_eq!(within(input.read(&mut bytes)).unwrap(), 4);
        drop(feed);
        assert_eq!(within(input.read(&mut bytes)).unwrap(), 0);
        assert_eq!(within(input.read(&mut bytes)).unwrap(), 0);
    }

    #[test]
    fn concurrent_readers_share_one_background_read() {
        let (feed, input) = input();
        let (mut a, mut b) = ([0; 1], [0; 1]);
        {
            let mut both = pin!(join(input.read(&mut a), input.read(&mut b)));
            assert!(both
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            feed.send(Ok(b"xy".to_vec())).unwrap();
            let (first, second) = within(both);
            assert_eq!((first.unwrap(), second.unwrap()), (1, 1));
        }
        let mut seen = [a[0], b[0]];
        seen.sort();
        assert_eq!(&seen, b"xy");
    }

    #[test]
    fn an_admitted_write_survives_cancellation_in_order() {
        static WRITTEN: Mutex<Vec<u8>> = Mutex::new(Vec::new());
        fn target(bytes: &[u8]) -> io::Result<usize> {
            WRITTEN.lock().unwrap().extend_from_slice(bytes);
            if bytes == b"fail" {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(bytes.len())
        }
        let pool: &'static Pool = Box::leak(Box::new(Pool::new(1, 1).unwrap()));
        {
            // The held target keeps the first write from completing.
            let _held = WRITTEN.lock().unwrap();
            assert!(pin!(write(pool, b"one", target))
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        assert_eq!(within(write(pool, b"two", target)).unwrap(), 3);
        assert_eq!(&*WRITTEN.lock().unwrap(), b"onetwo");
        let error = within(write(pool, b"fail", target)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(within(write(pool, b"", target)).unwrap(), 0);
        let large = vec![0; OUTPUT + 1];
        assert_eq!(within(write(pool, &large, target)).unwrap(), OUTPUT);
    }
}
