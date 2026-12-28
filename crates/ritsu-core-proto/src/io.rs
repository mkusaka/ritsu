//! What the modules of `ritsu` for signals and child processes need of its driver, on top of the
//! new one. Those files are compiled here by their paths.
use crate::source::Io;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::{io, os::fd::AsFd};

pub(crate) use crate::base::{AsyncRead, AsyncWrite, Transfer};

/// `ritsu::io::Async`, as far as it is used. The end of a pipe can go to another child, so the kernel
/// is told when one is dropped. `Io::new` does that.
#[derive(Debug)]
pub(crate) struct Async<T: AsFd>(Io<T>);

impl<T: AsFd> Async<T> {
    /// Set the descriptor to nonblocking mode and watch it. Outside of a runtime it is watched
    /// from its first use on. A kernel that refuses to watch it is an error here only inside of
    /// a runtime.
    pub(crate) fn new(source: T) -> io::Result<Self> {
        rustix::io::ioctl_fionbio(&source, true)?;
        let io = Io::new(source);
        io.watch_if_possible()?;
        Ok(Self(io))
    }

    pub(crate) fn get_ref(&self) -> &T {
        self.0.get_ref()
    }

    pub(crate) async fn read_with<R>(
        &self,
        operation: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        self.0.read_with(operation).await
    }

    pub(crate) async fn write_with<R>(
        &self,
        operation: impl FnMut(&T) -> io::Result<R>,
    ) -> io::Result<R> {
        self.0.write_with(operation).await
    }

    /// Wait until a read attempt would not block.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) async fn readable(&self) -> io::Result<()> {
        let check = |source: &T| {
            let mut entry = [PollFd::new(source, PollFlags::IN)];
            match poll(&mut entry, Some(&Timespec::default()))? {
                0 => Err(io::ErrorKind::WouldBlock.into()),
                _ => Ok(()),
            }
        };
        self.0.read_with(check).await
    }
}
