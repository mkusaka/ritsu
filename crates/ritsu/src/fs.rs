//! Bounded filesystem and resolver work. Once admitted, a blocking job
//! keeps its resources and can have side effects after its observer drops.
use crate::{
    blocking::{Pool, Rejected},
    files::{Handle, Operation},
    io::{AsyncRead, AsyncWrite},
    primitives::Semaphore,
};
use std::{
    fs::{self, File as StdFile, Metadata, OpenOptions},
    future::Future,
    io::{self, IoSlice, IoSliceMut, Read, Seek, SeekFrom, Write},
    net::{SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Arc,
};

include!("fs_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
cursor_steps!(rust_items);
cursor_lease!();
cursor_result!(rust_items);
include!("position_steps.rs");
position_steps!(rust_items);

/// Reserve independent workers for potentially blocking path operations.
pub struct FileSystem(Pool);
impl FileSystem {
    pub fn new(workers: usize, capacity: usize) -> io::Result<Self> {
        Pool::new(workers, capacity).map(Self)
    }
    /// Stop accepting path and cursor operations and wait for accepted jobs.
    /// Existing handles can still perform independent positional operations.
    pub async fn drain(&self) -> io::Result<()> {
        self.0.drain().await
    }
    pub fn shutdown(self) {
        self.0.shutdown()
    }
    async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        crate::coop::checkpoint().await;
        self.0
            .submit(work)
            .map_err(|cause| match cause {
                Rejected::Full => io::ErrorKind::WouldBlock,
                Rejected::Closed => io::ErrorKind::BrokenPipe,
            })?
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?
    }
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
    pub async fn open_with(
        &self,
        path: impl AsRef<Path>,
        opts: OpenOptions,
    ) -> io::Result<File<'_>> {
        let path = path.as_ref().to_owned();
        let file = self.run(move || opts.open(path)).await?;
        Ok(File {
            owner: self,
            file: Arc::new(file),
            serial: Semaphore::new(1),
        })
    }
    pub async fn read(&self, path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::read(p)).await
    }
    pub async fn write(&self, path: impl AsRef<Path>, data: Vec<u8>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::write(p, data)).await
    }
    pub async fn metadata(&self, path: impl AsRef<Path>) -> io::Result<Metadata> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::metadata(p)).await
    }
    pub async fn create_dir_all(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::create_dir_all(p)).await
    }
    pub async fn read_dir(&self, path: impl AsRef<Path>) -> io::Result<Vec<PathBuf>> {
        let p = path.as_ref().to_owned();
        self.run(move || {
            fs::read_dir(p)?
                .map(|entry| entry.map(|e| e.path()))
                .collect()
        })
        .await
    }
    pub async fn remove_dir(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::remove_dir(p)).await
    }
    pub async fn remove_file(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let p = path.as_ref().to_owned();
        self.run(move || fs::remove_file(p)).await
    }
    pub async fn copy(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
        let (a, b) = (from.as_ref().to_owned(), to.as_ref().to_owned());
        self.run(move || fs::copy(a, b)).await
    }
    pub async fn rename(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
        let (a, b) = (from.as_ref().to_owned(), to.as_ref().to_owned());
        self.run(move || fs::rename(a, b)).await
    }
    /// Run the platform name service on this pool.
    pub async fn resolve(&self, host: impl Into<String>, port: u16) -> io::Result<Vec<SocketAddr>> {
        let host = host.into();
        self.run(move || Ok((host.as_str(), port).to_socket_addrs()?.collect()))
            .await
    }
}

pub trait AsyncSeek: Send {
    fn seek(&mut self, position: SeekFrom) -> impl Future<Output = io::Result<u64>> + Send + '_;
}

/// Cursor work is serialized through worker completion, even after cancellation.
pub struct File<'a> {
    owner: &'a FileSystem,
    file: Arc<StdFile>,
    serial: Semaphore,
}

#[derive(Debug)]
pub struct PositionError<B = Vec<u8>> {
    pub error: io::Error,
    pub buffer: B,
}

impl File<'_> {
    async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce(&StdFile) -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        let lease = CursorLease {
            file: self.file.clone(),
            permit: self.serial.acquire().await,
        };
        self.owner
            .run(move || lease.execute(|file| work(file)))
            .await
    }
    pub async fn flush(&self) -> io::Result<()> {
        self.run(|mut f| f.flush()).await
    }
    pub async fn sync_all(&self) -> io::Result<()> {
        self.run(StdFile::sync_all).await
    }
    pub async fn sync_data(&self) -> io::Result<()> {
        self.run(StdFile::sync_data).await
    }
    pub async fn metadata(&self) -> io::Result<Metadata> {
        self.run(StdFile::metadata).await
    }
    pub async fn set_len(&self, n: u64) -> io::Result<()> {
        self.run(move |f| f.set_len(n)).await
    }
    /// Wait for earlier cursor work then drop this handle. A separate
    /// positional submission retains its own duplicate until completion.
    pub async fn close(self) -> io::Result<()> {
        let permit = self.serial.acquire().await;
        self.owner
            .run(move || release_cursor(self.file, permit, Ok(())))
            .await
    }
    /// Wait for capacity and read once at the current cursor. The outer
    /// result reports dispatch failure. A completed syscall returns its
    /// vector even on error. Cancellation relinquishes ownership.
    pub async fn read_owned(&self, bytes: Vec<u8>) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        self.cursor_owned(bytes, false).await
    }

    /// Wait for capacity and write once. See read_owned for error semantics.
    pub async fn write_owned(&self, bytes: Vec<u8>) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        self.cursor_owned(bytes, true).await
    }

    async fn cursor_owned(
        &self,
        mut bytes: Vec<u8>,
        write: bool,
    ) -> io::Result<(Vec<u8>, io::Result<usize>)> {
        let requested = bytes.len();
        let lease = CursorLease {
            file: self.file.clone(),
            permit: self.serial.acquire().await,
        };
        let reply = self
            .owner
            .0
            .submit_wait(move || {
                lease.execute(|file| {
                    let mut f = file.as_ref();
                    let result = if write {
                        f.write(&bytes)
                    } else {
                        f.read(&mut bytes)
                    };
                    finish_cursor(bytes, requested, result)
                })
            })
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        let (bytes, n) = reply.await.map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok((
            bytes,
            n.and_then(|v| v.ok_or_else(|| io::ErrorKind::InvalidData.into())),
        ))
    }
    pub async fn write_all(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.run(move |mut f| f.write_all(&bytes)).await
    }
    pub async fn write_vectored(&self, parts: Vec<Vec<u8>>) -> io::Result<usize> {
        self.run(move |mut f| {
            let views: Vec<_> = parts.iter().map(|p| IoSlice::new(p)).collect();
            f.write_vectored(&views)
        })
        .await
    }
    pub async fn read_vectored(
        &self,
        mut parts: Vec<Vec<u8>>,
    ) -> io::Result<(usize, Vec<Vec<u8>>)> {
        self.run(move |mut f| {
            let mut views: Vec<_> = parts.iter_mut().map(|p| IoSliceMut::new(p)).collect();
            let n = f.read_vectored(&mut views)?;
            Ok((n, parts))
        })
        .await
    }
    /// Duplicate the descriptor synchronously. The selected driver owns the
    /// duplicate on admission. Positional operations do not use the cursor.
    pub fn read_at(
        &self,
        driver: &Handle,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, PositionError> {
        self.submit(driver, buffer, offset, false)
    }
    pub fn write_at(
        &self,
        driver: &Handle,
        buffer: Vec<u8>,
        offset: u64,
    ) -> Result<Operation, PositionError> {
        self.submit(driver, buffer, offset, true)
    }
    /// Submit the entire initialized loan without changing the cursor.
    pub fn read_pooled(
        &self,
        driver: &Handle,
        buffer: crate::io::OwnedBuffer,
        offset: u64,
    ) -> Result<Operation<crate::io::OwnedBuffer>, PositionError<crate::io::OwnedBuffer>> {
        self.submit(driver, buffer, offset, false)
    }
    /// Write the full loan positionally. A rejected transfer retains its permit.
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
        let (file, buffer) = attach(self.file.try_clone(), buffer)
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

impl AsyncRead for File<'_> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let limit = limit(dst.len());
        let data = self
            .run(move |mut f| {
                let mut data = vec![0; limit];
                let n = check_count(limit, f.read(&mut data)?).ok_or(io::ErrorKind::InvalidData)?;
                data.truncate(n);
                Ok(data)
            })
            .await?;
        dst[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
}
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
        time::Duration,
    };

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
        let queued = fs.0.submit(|| {}).unwrap();
        assert_eq!(
            ex.run_until(fs.read("Cargo.toml")).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        go.send(()).unwrap();
        ex.run_until(queued).unwrap();
        ex.run_until(later).unwrap();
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
            .run_until(crate::io::timeout(Duration::from_secs(5), last))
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
