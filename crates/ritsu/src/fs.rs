//! Files and directories.
//!
//! A call on a file can block its thread, so every operation here runs on a thread of a
//! pool. Start with [`FileSystem::shared`].
//!
//! Dropping a future does not stop an operation that a thread has taken. It can still
//! change the file system afterwards. For reads and writes at a position that return
//! your buffer, see [`crate::files`].
use crate::{
    blocking::{self, JobError, Pool},
    files::{Handle, Operation},
    future::{either, Either},
    io::{AsyncRead, AsyncWrite},
    primitives::Semaphore,
    time::Timer,
};
use std::{
    fs::{self, Metadata, OpenOptions},
    future::Future,
    io::{self, IoSlice, IoSliceMut, Read, Seek, SeekFrom, Write},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

mod cursor;
use cursor::Cursor;

include!("fs_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
cursor_lease!();
include!("fs_extent.rs");
include!("position_steps.rs");
position_steps!(rust_items);

/// File system operations on blocking threads, either [shared](Self::shared) by
/// the process or [private](Self::new).
///
/// Every operation waits for room in the queue. `BrokenPipe` means the service
/// is closed or the job panicked.
///
/// Dropping an operation's future while it waits for room prevents the
/// operation. Once queued, it runs regardless, except [`resolve`](Self::resolve). A write,
/// rename or removal can then still take effect.
///
/// Dropping a private service lets its threads finish the queued operations in the
/// background. Use [`drain`](Self::drain) or [`shutdown`](Self::shutdown) to wait.
///
/// ```
/// use ritsu::{fs::FileSystem, LocalExecutor};
///
/// let fs = FileSystem::new(1, 16)?;
/// let path = std::env::temp_dir().join(format!("ritsu-doc-{}", std::process::id()));
/// LocalExecutor::new().run_until(async {
///     fs.write(&path, b"hello".to_vec()).await?;
///     assert_eq!(fs.read(&path).await?, b"hello");
///     fs.remove_file(&path).await
/// })?;
/// fs.shutdown();
/// # Ok::<_, std::io::Error>(())
/// ```
pub struct FileSystem(Threads);

/// The resolver of glibc asks up to three servers twice and waits 5 seconds for each answer.
const LOOKUP: Duration = Duration::from_secs(30);

enum Threads {
    Own(Pool),
    Shared,
}
impl FileSystem {
    /// File and resolver operations use separate process-wide queues and threads.
    ///
    /// The reference is static, so a spawned task can open and own a
    /// [`File`]. The service cannot be drained or shut down, and the end of the
    /// process cuts off unfinished operations. An error from starting the first
    /// thread is returned by the operation.
    ///
    /// ```
    /// use ritsu::{fs::FileSystem, Runtime};
    ///
    /// let runtime = Runtime::new(1, 4)?;
    /// let task = runtime.spawn(async {
    ///     FileSystem::shared().metadata(std::env::temp_dir()).await
    /// });
    /// assert!(runtime.block_on(task.unwrap()).unwrap()?.is_dir());
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn shared() -> &'static Self {
        static SHARED: FileSystem = FileSystem(Threads::Shared);
        &SHARED
    }
    /// Start `workers` threads with room for `capacity` waiting operations.
    ///
    /// # Errors
    /// Returns `InvalidInput` if either argument is zero, or the error from
    /// starting a thread.
    pub fn new(workers: usize, capacity: usize) -> io::Result<Self> {
        Pool::new(workers, capacity).map(|pool| Self(Threads::Own(pool)))
    }
    /// Stop accepting path and cursor operations and wait for accepted jobs.
    /// Existing handles can still perform independent positional operations.
    ///
    /// Returns `Unsupported` for the [shared](Self::shared) service.
    pub async fn drain(&self) -> io::Result<()> {
        match &self.0 {
            Threads::Own(pool) => pool.drain().await,
            Threads::Shared => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    /// Finish accepted operations and join the threads. Blocks the calling thread.
    pub fn shutdown(self) {
        if let Threads::Own(pool) = self.0 {
            pool.shutdown()
        }
    }
    async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        self.job(work).await?
    }
    // The queue charges the cooperative budget before admission.
    async fn job<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> R + Send + 'static,
    ) -> io::Result<R> {
        self.job_in(blocking::Class::File, work).await
    }
    async fn job_in<R: Send + 'static>(
        &self,
        class: blocking::Class,
        work: impl FnOnce() -> R + Send + 'static,
    ) -> io::Result<R> {
        let lost = io::Error::from(io::ErrorKind::BrokenPipe);
        match &self.0 {
            Threads::Own(pool) => match pool.submit_wait(work).await {
                Ok(reply) => reply.await.map_err(|_| lost),
                Err(_) => Err(lost),
            },
            Threads::Shared => blocking::spawn_in(class, work)
                .await
                .map_err(|error| match error {
                    JobError::NoThread(error) => error,
                    _ => lost,
                }),
        }
    }
    /// Open an existing file for reading.
    pub async fn open(&self, path: impl AsRef<Path>) -> io::Result<File<'_>> {
        let mut opts = OpenOptions::new();
        opts.read(true);
        self.open_with(path, opts).await
    }
    /// Create or truncate a file, opened for both reading and writing.
    pub async fn create(&self, path: impl AsRef<Path>) -> io::Result<File<'_>> {
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(true);
        self.open_with(path, opts).await
    }
    /// Open a file with standard options.
    pub async fn open_with(
        &self,
        path: impl AsRef<Path>,
        opts: OpenOptions,
    ) -> io::Result<File<'_>> {
        let path = path.as_ref().to_owned();
        let file = self.run(move || opts.open(path)).await?;
        Ok(File {
            owner: self,
            file: Arc::new(Cursor::new(file)),
            serial: Semaphore::new(1),
        })
    }
    /// Read a whole file. Its size decides how much memory this takes, so use
    /// [`open`](Self::open) and read up to a limit if someone else controls it.
    pub async fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::read(p)).await
    }
    /// Create or truncate a file and write all the data. Not atomic. A failure can
    /// leave a partial file.
    pub async fn write(&self, path: impl AsRef<Path>, data: Vec<u8>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::write(p, data)).await
    }
    /// Query metadata, following symbolic links.
    pub async fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::metadata(p)).await
    }
    /// Create a directory and any missing parents.
    pub async fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::create_dir_all(p)).await
    }
    /// Collect the paths of all entries, in no particular order. Their number has no
    /// limit, so whoever can create entries decides how much memory this takes.
    pub async fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
        let p = path.as_ref().to_owned();
        self.run(move || {
            fs::read_dir(p)?
                .map(|entry| entry.map(|e| e.path()))
                .collect()
        })
        .await
    }
    /// Remove an empty directory.
    pub async fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::remove_dir(p)).await
    }
    /// Remove a file.
    pub async fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::remove_file(p)).await
    }
    /// Copy contents and permissions, replacing the destination. Returns the
    /// number of bytes copied.
    pub async fn copy(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
        let (a, b) = (from.as_ref().to_owned(), to.as_ref().to_owned());
        self.run(move || fs::copy(a, b)).await
    }
    /// Rename a file or directory. Whether an existing destination is replaced
    /// follows [`std::fs::rename`].
    pub async fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (a, b) = (from.as_ref().to_owned(), to.as_ref().to_owned());
        self.run(move || fs::rename(a, b)).await
    }
    /// Look up the addresses of a host name with the resolver of the system.
    ///
    /// The shared service uses threads of its own for this. A private one uses its only
    /// queue, so slow lookups delay file operations. The list can be empty. An IP address
    /// needs no lookup and does not wait.
    ///
    /// This fails with `TimedOut` after 30 seconds, which include the wait for a thread. Use
    /// a [timeout](crate::time::timeout) for less, and `to_socket_addrs` in
    /// [`blocking::spawn`] for more. A lookup that has not begun by then, or when the
    /// future is dropped, never does. One that has begun keeps its thread until the system
    /// gives up, since nothing can interrupt it. The shared service has 8, so 8 names
    /// with a server that does not answer hold up all others for that long. If clients
    /// choose the names, limit how many each can look up at a time.
    pub async fn resolve(&self, host: impl Into<String>, port: u16) -> io::Result<Vec<SocketAddr>> {
        let host = host.into();
        if let Ok(address) = host.parse::<IpAddr>() {
            return Ok(vec![(address, port).into()]);
        }
        self.look_up(LOOKUP, move || {
            Ok((host.as_str(), port).to_socket_addrs()?.collect())
        })
        .await
    }

    async fn look_up<R: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        let deadline = Instant::now().checked_add(limit);
        let caller = Arc::new(());
        let waiting = Arc::downgrade(&caller);
        let job = self.job_in(blocking::Class::Resolver, move || {
            // The caller may not poll the timer before this job starts or finishes.
            let expired = || deadline.is_some_and(|due| Instant::now() >= due);
            if waiting.strong_count() == 0 || expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let result = work();
            if expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            result
        });
        let result = either(job, Timer::system_at(deadline)).await;
        drop(caller);
        match result {
            Either::Left(result) => result?,
            Either::Right(_) => Err(io::ErrorKind::TimedOut.into()),
        }
    }
}

/// Moving the position of a stream.
pub trait AsyncSeek: Send {
    /// Move the position and return it, measured from the start. Dropping the
    /// future does not guarantee that the position is unchanged.
    fn seek(&mut self, position: SeekFrom) -> impl Future<Output = io::Result<u64>> + Send + '_;
}

/// An open file that borrows its [`FileSystem`].
///
/// Because of the borrow, a spawned task has to use [`FileSystem::shared`], or
/// own an `Arc<FileSystem>` and open the file inside the task.
///
/// ```
/// use ritsu::{fs::{AsyncSeek, FileSystem}, io::{AsyncRead, Transfer}, LocalExecutor};
/// use std::io::SeekFrom;
///
/// let path = std::env::temp_dir().join(format!("ritsu-file-{}", std::process::id()));
/// LocalExecutor::new().run_until(async {
///     let fs = FileSystem::shared();
///     let mut file = fs.create(&path).await?;
///     file.write_all(b"hello world").await?;
///     // Ask the system to write the data to the disk.
///     file.sync_all().await?;
///
///     file.seek(SeekFrom::Start(6)).await?;
///     let mut word = [0; 5];
///     Transfer::new(&mut word[..]).read_exact(&mut file).await?;
///     assert_eq!(&word, b"world");
///     file.close().await?;
///     fs.remove_file(&path).await
/// })?;
/// # std::io::Result::Ok(())
/// ```
///
/// Operations using the cursor run one at a time in FIFO order. An operation
/// that was queued keeps its turn until it ends, even if its future is
/// dropped. A cancelled [`File::read_owned`] or [`File::read_vectored`] can
/// therefore move the cursor and lose the data, and a cancelled write can still
/// be applied. A cancelled [`AsyncRead::read`] seeks back before the next
/// turn. If the seek fails, the bytes can be lost. A call dropped while it
/// still waits for its turn or for room in the queue has no effect.
pub struct File<'a> {
    owner: &'a FileSystem,
    file: Arc<Cursor>,
    serial: Semaphore,
}

/// A positional operation that was not started. Returns the buffer.
/// Debug does not print the buffer.
pub struct PositionError<B = Vec<u8>> {
    /// The reason. `WouldBlock` means the driver is at capacity.
    pub error: io::Error,
    /// The unchanged buffer.
    pub buffer: B,
}

impl<B> std::fmt::Debug for PositionError<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PositionError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}
impl<B> std::fmt::Display for PositionError<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "positional operation was not started: {}", self.error)
    }
}
impl<B: std::fmt::Debug> std::error::Error for PositionError<B> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Return the buffers with a count that fits into them.
fn checked_cursor<B>(
    owner: B,
    requested: usize,
    result: io::Result<usize>,
) -> (B, io::Result<usize>) {
    let (owner, count) = finish_cursor(owner, requested, result);
    let count = count.and_then(|n| n.ok_or_else(|| io::ErrorKind::InvalidData.into()));
    (owner, count)
}

impl File<'_> {
    async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce(&Cursor) -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        let lease = CursorLease {
            file: self.file.clone(),
            permit: self.serial.acquire().await,
        };
        self.owner
            .run(move || lease.execute(|file| work(file)))
            .await
    }
    /// **This does not reach the disk.** Use [`sync_all`](Self::sync_all) to make data
    /// survive a power failure.
    ///
    /// A finished write has already reached the operating system, and this file has no
    /// buffer of its own. So this only waits for the operations before it.
    pub async fn flush(&self) -> io::Result<()> {
        self.run(|mut f| f.flush()).await
    }
    /// Write data and metadata from the caches of the operating system to the disk, and
    /// wait until it reports success. For a new file, the entry in its directory is not
    /// covered on every file system.
    pub async fn sync_all(&self) -> io::Result<()> {
        self.run(|f| f.file().sync_all()).await
    }
    /// Ask the operating system to write data to storage, possibly without all
    /// metadata.
    pub async fn sync_data(&self) -> io::Result<()> {
        self.run(|f| f.file().sync_data()).await
    }
    /// Query the metadata of the open file.
    pub async fn metadata(&self) -> io::Result<Metadata> {
        self.run(|f| f.file().metadata()).await
    }
    /// Truncate or extend the file to `n` bytes.
    pub async fn set_len(&self, n: u64) -> io::Result<()> {
        self.run(move |f| f.file().set_len(n)).await
    }
    /// Wait for earlier cursor operations, then drop this handle.
    ///
    /// Closing runs on the pool and waits for room there. If the service is
    /// already closed or this future is dropped, the handle is still dropped,
    /// possibly on the calling thread. Errors from the close itself are not
    /// reported. A positional operation in progress keeps its own duplicate until
    /// it completes.
    pub async fn close(self) -> io::Result<()> {
        let permit = self.serial.acquire().await;
        self.owner
            .run(move || release_cursor(self.file, permit, Ok(())))
            .await
    }
    /// Read once at the cursor, up to the length of the vector.
    ///
    /// The outer error means the operation was not dispatched or its result was
    /// lost. Otherwise the vector comes back with the outcome, also on an I/O
    /// error. Dropping the future gives up the vector, and the read may still run.
    pub async fn read_owned(&self, bytes: Vec<u8>) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        self.cursor_owned(bytes, false).await
    }

    /// Write once at the cursor. The count can be short. Reports errors like
    /// [`File::read_owned`].
    pub async fn write_owned(&self, bytes: Vec<u8>) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        self.cursor_owned(bytes, true).await
    }

    async fn cursor_owned(
        &self,
        mut bytes: Vec<u8>,
        write: bool,
    ) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        let requested = bytes.len();
        self.run(move |mut f| {
            let result = if write {
                f.write(&bytes)
            } else {
                f.read(&mut bytes)
            };
            Ok(checked_cursor(bytes, requested, result))
        })
        .await
    }
    /// Copy the slice into an owned buffer and write it at the cursor.
    ///
    /// On error an unknown prefix may have been written. Dropping this future
    /// cannot roll back a write that has reached the queue. Use
    /// [`crate::io::Transfer`] to track progress across completed writes, not
    /// to blindly resume a cancelled write to a file.
    pub async fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        self.write_all_owned(bytes.to_vec()).await
    }

    /// Write an owned buffer at the cursor without copying it. Errors and
    /// cancellation work as in [`Self::write_all`].
    pub async fn write_all_owned(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.run(move |mut f| f.write_all(&bytes)).await
    }
    /// Write once from several buffers. The count can be short.
    pub async fn write_vectored(&self, parts: Vec<Vec<u8>>) -> io::Result<usize> {
        self.write_vectored_owned(parts).await?.1
    }
    /// Read once into several buffers and return them with the count. An error
    /// does not return the buffers.
    pub async fn read_vectored(&self, parts: Vec<Vec<u8>>) -> io::Result<(usize, Vec<Vec<u8>>)> {
        let (parts, count) = self.read_vectored_owned(parts).await?;
        Ok((count?, parts))
    }
    /// Write once and recover all original vectors even on a short write or
    /// syscall error. Dispatch and cancellation follow [Self::write_owned].
    pub async fn write_vectored_owned(
        &self,
        parts: Vec<Vec<u8>>,
    ) -> io::Result<(Vec<Vec<u8>>, io::Result<usize>)> {
        self.vectored_owned(parts, true).await
    }
    /// Read once and recover all original vectors even on EOF or a syscall
    /// error. Dispatch and cancellation follow [Self::read_owned]. A successful
    /// count covers the concatenated prefix, skipping empty vectors.
    pub async fn read_vectored_owned(
        &self,
        parts: Vec<Vec<u8>>,
    ) -> io::Result<(Vec<Vec<u8>>, io::Result<usize>)> {
        self.vectored_owned(parts, false).await
    }

    async fn vectored_owned(
        &self,
        mut parts: Vec<Vec<u8>>,
        write: bool,
    ) -> io::Result<(Vec<Vec<u8>>, io::Result<usize>)> {
        self.run(move |mut f| {
            let cap = if cfg!(windows) {
                u32::MAX as usize
            } else {
                usize::MAX
            };
            let Some(requested) = vector_extent(&parts, cap) else {
                return Ok((parts, Err(io::ErrorKind::InvalidInput.into())));
            };
            let result = if write {
                let views: Vec<_> = parts.iter().map(|p| IoSlice::new(p)).collect();
                f.write_vectored(&views)
            } else {
                let mut views: Vec<_> = parts.iter_mut().map(|p| IoSliceMut::new(p)).collect();
                f.read_vectored(&mut views)
            };
            Ok(checked_cursor(parts, requested, result))
        })
        .await
    }
    /// Start a read at an absolute offset on a separate [driver](crate::files),
    /// without using the cursor.
    ///
    /// The descriptor is duplicated in this call. An admission failure returns the
    /// buffer.
    pub fn read_at(
        &self,
        driver: &Handle,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, PositionError> {
        self.submit(driver, buffer, offset, false)
    }
    /// Start a write at an absolute offset, like [`File::read_at`]. The count can
    /// be short. Do not use it on a file opened in append mode.
    pub fn write_at(
        &self,
        driver: &Handle,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, PositionError> {
        self.submit(driver, buffer, offset, true)
    }
    /// Like [`File::read_at`] with a buffer from a [`BufferPool`](crate::io::BufferPool).
    pub fn read_pooled(
        &self,
        driver: &Handle,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, PositionError<crate::io::OwnedBuffer>> {
        self.submit(driver, buffer, offset, false)
    }
    /// Like [`File::write_at`] with a buffer from a [`BufferPool`](crate::io::BufferPool).
    pub fn write_pooled(
        &self,
        driver: &Handle,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, PositionError<crate::io::OwnedBuffer>> {
        self.submit(driver, buffer, offset, true)
    }
    fn submit<B: crate::files::Pack>(
        &self,
        driver: &Handle,
        buffer: B,
        offset: u64,
        write: bool,
    ) -> Result<Operation<B>, PositionError<B>> {
        let (file, buffer) = attach(self.file.duplicate(), buffer)
            .map_err(|(error, buffer)| PositionError { error, buffer })?;
        let result = driver.submit(file, buffer, offset, write);
        result.map_err(|e| PositionError {
            error: e.error,
            buffer: release_descriptor(e.file, e.buffer),
        })
    }
}
impl AsyncSeek for File<'_> {
    async fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.run(move |mut f| f.seek(position)).await
    }
}

/// Bytes read at the cursor that their caller has not received. Dropping them
/// moves the cursor back before the next cursor operation gets its turn.
struct Unclaimed<P> {
    file: Arc<Cursor>,
    data: Vec<u8>,
    // Dropped last, after the cursor and the descriptor are settled.
    _turn: P,
}
impl<P> Unclaimed<P> {
    fn claim(mut self, dst: &mut [u8]) -> usize {
        let data = std::mem::take(&mut self.data);
        dst[..data.len()].copy_from_slice(&data);
        data.len()
    }
}
impl<P> Drop for Unclaimed<P> {
    fn drop(&mut self) {
        if !self.data.is_empty() {
            // At most 64 KiB. This fails only on files without a position.
            let _ = self
                .file
                .as_ref()
                .seek(SeekFrom::Current(-(self.data.len() as i64)));
        }
    }
}

/// Dropping a pending read restores the cursor, so a later read returns the
/// same bytes. Pipes, terminals and other files that cannot seek are an
/// exception. They can lose the bytes of a dropped read.
impl AsyncRead for File<'_> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        let limit = limit(dst.len());
        let mut unclaimed = Unclaimed {
            file: self.file.clone(),
            data: Vec::new(),
            _turn: self.serial.acquire().await,
        };
        let unclaimed = self
            .owner
            .run(move || {
                let mut data = vec![0; limit];
                let n = check_count(limit, unclaimed.file.as_ref().read(&mut data)?)
                    .ok_or(io::ErrorKind::InvalidData)?;
                data.truncate(n);
                unclaimed.data = data;
                Ok(unclaimed)
            })
            .await?;
        Ok(unclaimed.claim(dst))
    }
}
/// A dropped write can still be applied, in full or in part, after the call
/// has reached the queue. Do not retry it without checking the file. Flush does
/// nothing here because a finished write has reached the operating system. Use
/// [`File::sync_all`] for durability. A file has no reader to signal, so
/// `close_write` is unsupported.
impl AsyncWrite for File<'_> {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let data = src[..limit(src.len())].to_vec();
        self.run(move |mut f| f.write(&data)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        task::{Context, Waker},
    };

    impl FileSystem {
        fn own(&self) -> &Pool {
            match &self.0 {
                Threads::Own(pool) => pool,
                Threads::Shared => unreachable!("private service"),
            }
        }
    }

    #[test]
    fn a_stuck_lookup_does_not_hold_the_others_and_nobody_repeats_what_they_gave_up() {
        use crate::{time::timeout, LocalExecutor};
        const LONG: Duration = Duration::from_secs(60);
        assert_eq!(LOOKUP, Duration::from_secs(30));
        let (fs, ex) = (FileSystem::new(1, 4).unwrap(), LocalExecutor::new());
        let mut cx = Context::from_waker(Waker::noop());
        let (release, gate) = mpsc::channel::<()>();
        let stuck = fs.look_up(LONG, move || Ok(gate.recv_timeout(LONG).is_ok()));
        let mut stuck = std::pin::pin!(stuck);
        assert!(stuck.as_mut().poll(&mut cx).is_pending());

        let (ran, runs) = mpsc::channel();
        let look_up = |limit| {
            let ran = ran.clone();
            fs.look_up(limit, move || {
                ran.send(()).unwrap();
                Ok(())
            })
        };
        // This caller stays alive but is not polled again until the queue drains.
        let limit = Duration::from_millis(10);
        let mut stalled = std::pin::pin!(look_up(limit));
        assert!(stalled.as_mut().poll(&mut cx).is_pending());
        let late = look_up(limit);
        let late = ex.run_until(timeout(Duration::from_secs(5), late));
        let error = late.expect("it waits for the stuck one").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        for address in ["127.0.0.1", "::1"] {
            let literal = ex.run_until(timeout(Duration::from_secs(5), fs.resolve(address, 81)));
            let found = literal.expect("an address waits for a name").unwrap();
            assert_eq!(found, [(address.parse::<IpAddr>().unwrap(), 81).into()]);
        }
        let mut dropped = Box::pin(look_up(LONG));
        assert!(dropped.as_mut().poll(&mut cx).is_pending());
        drop(dropped);

        release.send(()).unwrap();
        assert!(ex.run_until(stuck).unwrap());
        // The only thread takes them in order, so it is past the queued jobs after this.
        ex.run_until(look_up(LONG)).unwrap();
        assert_eq!(runs.try_iter().count(), 1);
        assert_eq!(
            ex.run_until(stalled).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn a_late_lookup_result_cannot_win_when_the_caller_resumes() {
        let fs = FileSystem::new(1, 4).unwrap();
        let lookup = fs.look_up(Duration::from_millis(10), || {
            std::thread::sleep(Duration::from_millis(20));
            Ok(())
        });
        let mut lookup = std::pin::pin!(lookup);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(lookup.as_mut().poll(&mut cx).is_pending());
        let ex = crate::LocalExecutor::new();
        // Wait for the same worker to finish the lookup without polling its caller.
        ex.run_until(fs.look_up(Duration::from_secs(5), || Ok(())))
            .unwrap();
        assert_eq!(
            ex.run_until(lookup).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    /// Waiting for a thread looks idle, and a test clock then jumps to the next deadline.
    #[cfg(feature = "test-clock")]
    #[test]
    fn a_test_clock_does_not_end_a_lookup() {
        use crate::{time::TestClock, LocalExecutor};
        let slow = || {
            std::thread::sleep(Duration::from_millis(20));
            Ok(7)
        };
        let lookup = FileSystem::shared().look_up(LOOKUP, slow);
        let found = TestClock::new().run_until(&LocalExecutor::new(), lookup);
        assert_eq!(found.unwrap(), 7);
    }

    #[test]
    fn vector_extent_checks_each_segment_and_includes_empty_parts() {
        let parts = [vec![1, 2], Vec::new(), vec![3, 4, 5]];
        assert_eq!(vector_extent(&[], 0), Some(0));
        assert_eq!(vector_extent(&[Vec::new()], 0), Some(0));
        assert_eq!(vector_extent(&parts, 2), None);
        assert_eq!(vector_extent(&parts, 3), Some(5));
    }

    #[test]
    fn selected_vectored_read_cancels_without_moving_the_cursor() {
        let fs = FileSystem::new(1, 1).unwrap();
        let ex = crate::LocalExecutor::new();
        let file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let held = ex.run_until(file.serial.acquire());
        let mut cx = Context::from_waker(Waker::noop());
        let mut first = Box::pin(file.read_vectored_owned(vec![vec![0; 2]]));
        let parts = vec![Vec::new(), vec![0; 8]];
        let address = parts[1].as_ptr();
        let mut second = Box::pin(file.read_vectored_owned(parts));
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        drop(held);
        assert_eq!(file.serial.available_permits(), 0);
        drop(first);
        let (parts, count) = ex
            .run_until(crate::time::timeout(Duration::from_secs(5), second))
            .unwrap()
            .unwrap();
        let n = count.unwrap();
        assert!(n > 0);
        assert_eq!(parts[1].as_ptr(), address);
        assert_eq!(&parts[1][..n], &std::fs::read("Cargo.toml").unwrap()[..n]);
        assert_eq!(file.serial.available_permits(), 1);
        ex.run_until(file.close()).unwrap();
        fs.shutdown();
    }

    #[test]
    fn admitted_job_keeps_serial_guard_after_observer_cancellation() {
        let fs = FileSystem::new(1, 1).unwrap();
        let ex = crate::LocalExecutor::new();
        let file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let (go, wait) = mpsc::channel();
        let (started, start) = mpsc::channel();
        let mut first = Box::pin(file.run(move |_| {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        }));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        start.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(first);
        assert_eq!(file.serial.available_permits(), 0);
        let mut later = Box::pin(file.metadata());
        assert!(later.as_mut().poll(&mut cx).is_pending());
        let queued = fs.own().submit(|| {}).unwrap();
        let mut waiting = Box::pin(fs.read("Cargo.toml"));
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        go.send(()).unwrap();
        assert!(!ex.run_until(waiting).unwrap().is_empty());
        ex.run_until(queued).unwrap();
        ex.run_until(later).unwrap();
        ex.run_until(file.close()).unwrap();
        fs.shutdown();
    }

    #[test]
    fn an_empty_file_read_does_not_wait_for_a_worker() {
        let fs = FileSystem::new(1, 4).unwrap();
        let ex = crate::LocalExecutor::new();
        let mut file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let (go, wait) = mpsc::channel::<()>();
        let gate = fs.own().submit(move || wait.recv()).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(
            std::pin::pin!(AsyncRead::read(&mut file, &mut [])).poll(&mut cx),
            std::task::Poll::Ready(Ok(0))
        ));
        go.send(()).unwrap();
        ex.run_until(gate).unwrap().unwrap();
    }

    #[test]
    fn dropped_trait_read_restores_the_cursor() {
        let fs = FileSystem::new(1, 4).unwrap();
        let ex = crate::LocalExecutor::new();
        let expected = std::fs::read("Cargo.toml").unwrap();
        let mut file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut bytes = [0; 8];
        // Drop before the worker runs the read, then after it has finished.
        for finished in [false, true] {
            let (go, wait) = mpsc::channel::<()>();
            let gate = fs
                .own()
                .submit(move || wait.recv_timeout(Duration::from_secs(5)).unwrap())
                .unwrap();
            let mut read = Box::pin(AsyncRead::read(&mut file, &mut bytes));
            assert!(read.as_mut().poll(&mut cx).is_pending());
            if finished {
                go.send(()).unwrap();
                ex.run_until(gate).unwrap();
                // The only worker runs jobs in order.
                ex.run_until(fs.own().submit(|| {}).unwrap()).unwrap();
                drop(read);
            } else {
                drop(read);
                go.send(()).unwrap();
                ex.run_until(gate).unwrap();
            }
        }
        let n = ex
            .run_until(crate::time::timeout(
                Duration::from_secs(5),
                AsyncRead::read(&mut file, &mut bytes),
            ))
            .unwrap()
            .unwrap();
        assert_eq!(&bytes[..n], &expected[..8]);
        // A received read does move the cursor.
        ex.run_until(AsyncRead::read(&mut file, &mut bytes))
            .unwrap();
        assert_eq!(&bytes, &expected[8..16]);
        ex.run_until(file.close()).unwrap();
        fs.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn an_unclaimed_pipe_read_cannot_be_rewound() {
        use std::os::fd::OwnedFd;

        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"ab").unwrap();
        drop(writer);
        let file = Arc::new(Cursor::new(OwnedFd::from(reader).into()));
        let mut data = vec![0];
        file.as_ref().read_exact(&mut data).unwrap();
        drop(Unclaimed {
            file: file.clone(),
            data,
            _turn: (),
        });
        let mut remaining = Vec::new();
        file.as_ref().read_to_end(&mut remaining).unwrap();
        assert_eq!(remaining, b"b");
    }

    #[test]
    fn a_read_dropped_while_waiting_for_room_leaves_the_cursor() {
        let fs = FileSystem::new(1, 1).unwrap();
        let ex = crate::LocalExecutor::new();
        let expected = std::fs::read("Cargo.toml").unwrap();
        let mut file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut bytes = [0; 8];
        ex.run_until(AsyncRead::read(&mut file, &mut bytes))
            .unwrap();
        assert_eq!(&bytes, &expected[..8]);
        for admitted in [false, true] {
            // The first job occupies the worker, the second the whole queue.
            let block = || {
                let (go, wait) = mpsc::channel::<()>();
                let (started, ready) = mpsc::channel();
                let job = fs
                    .own()
                    .submit(move || {
                        started.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    })
                    .unwrap();
                (go, ready, job)
            };
            let (go_first, ready, first) = block();
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            let (go_second, ready, second) = block();
            let mut read = Box::pin(AsyncRead::read(&mut file, &mut bytes));
            assert!(read.as_mut().poll(&mut cx).is_pending());
            assert!(fs.own().submit(|| {}).is_err());
            if admitted {
                // The read enters the queue behind the second job.
                go_first.send(()).unwrap();
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(read.as_mut().poll(&mut cx).is_pending());
                drop(read);
                assert_eq!(file.serial.available_permits(), 0);
            } else {
                drop(read);
                // The turn is free at once, although the queue is still full.
                assert_eq!(file.serial.available_permits(), 1);
                go_first.send(()).unwrap();
            }
            go_second.send(()).unwrap();
            ex.run_until(first).unwrap();
            ex.run_until(second).unwrap();
            let position = ex.run_until(file.seek(SeekFrom::Current(0))).unwrap();
            assert_eq!(position, 8);
        }
        ex.run_until(AsyncRead::read(&mut file, &mut bytes))
            .unwrap();
        assert_eq!(&bytes, &expected[8..16]);
        ex.run_until(file.close()).unwrap();
        fs.shutdown();
    }

    #[test]
    fn cancelled_selected_cursor_forwards_to_next_owned_read() {
        let fs = FileSystem::new(1, 1).unwrap();
        let ex = crate::LocalExecutor::new();
        let file = ex.run_until(fs.open("Cargo.toml")).unwrap();
        let held = ex.run_until(file.serial.acquire());
        let mut cx = Context::from_waker(Waker::noop());
        let mut first = Box::pin(file.read_owned(vec![0; 7]));
        let mut middle = Box::pin(file.read_owned(vec![0; 2]));
        let bytes = vec![0; 16];
        let address = bytes.as_ptr();
        let mut last = Box::pin(file.read_owned(bytes));
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(middle.as_mut().poll(&mut cx).is_pending());
        assert!(last.as_mut().poll(&mut cx).is_pending());
        drop(middle);
        drop(held);
        assert_eq!(file.serial.available_permits(), 0);
        assert!(last.as_mut().poll(&mut cx).is_pending());
        drop(first);
        let (bytes, count) = ex
            .run_until(crate::time::timeout(Duration::from_secs(5), last))
            .unwrap()
            .unwrap();
        assert_eq!(count.unwrap(), 16);
        assert_eq!(bytes.as_ptr(), address);
        assert_eq!(&bytes[..], &std::fs::read("Cargo.toml").unwrap()[..16]);
        assert_eq!(file.serial.available_permits(), 1);
        ex.run_until(file.close()).unwrap();
        fs.shutdown();
    }
}
