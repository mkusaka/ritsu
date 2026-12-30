//! Waiting for Unix signals, for example to stop on Ctrl-C.
//!
//! ```no_run
//! # async fn serve() {}
//! use ritsu::{future::{either, Either}, signal, LocalExecutor};
//!
//! LocalExecutor::new().run_until(async {
//!     // Listens from here on, before the server starts.
//!     let stop = signal::shutdown();
//!     if let Either::Right(kind) = either(serve(), stop).await {
//!         println!("stopping after {:?}", kind?);
//!     }
//!     std::io::Result::Ok(())
//! })?;
//! # std::io::Result::Ok(())
//! ```
//!
//! Every [Signal] owns a private socket pair. The process-wide handler only
//! writes one byte to it, so no Ritsu code runs in signal context. There is
//! no shared dispatcher. Dropping the last listener releases every
//! descriptor and lets the readiness driver stop.
//!
//! # Disposition
//!
//! The first listener for a signal replaces its default action for the rest
//! of the process. Dropping listeners does not restore the default, so an
//! interrupt without a listener is then ignored. A handler that was
//! installed earlier by other code still runs. Restoring the default is not
//! offered, because the signal registry is shared. Ritsu cannot know whether
//! other code still listens or whether the signal was ignored before.
//!
//! # Forked children
//!
//! A child between fork and exec still has the handler and a copy of the
//! socket. A signal sent to it then completes [Signal::recv] in the parent
//! and is ignored by the child. Terminal signals reach a whole process
//! group, so Ctrl-C can hit this window. Most launches avoid it, because
//! `posix_spawn` leaves no such window. The standard library forks instead
//! for `pre_exec`, a user, group or root directory change, and a bare
//! program name combined with a changed `PATH`.
use crate::{future::race, io::Async};
use signal_hook::{consts, low_level, SigId};
use std::{
    future::Future,
    io::{self, Read},
    os::unix::net::UnixStream,
};

/// A signal number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalKind(i32);

impl SignalKind {
    /// SIGINT, sent by Ctrl-C on a terminal.
    pub const INTERRUPT: Self = Self(consts::SIGINT);
    /// SIGTERM, the conventional request to exit.
    pub const TERMINATE: Self = Self(consts::SIGTERM);
    /// SIGKILL. A child can receive it, but [Signal::new] refuses it.
    pub const KILL: Self = Self(consts::SIGKILL);
    /// SIGHUP, sent when a terminal closes and often used to reload.
    pub const HANGUP: Self = Self(consts::SIGHUP);
    /// SIGQUIT, sent by Ctrl-\ on a terminal.
    pub const QUIT: Self = Self(consts::SIGQUIT);
    /// SIGCHLD, sent when a child process changes state.
    pub const CHILD: Self = Self(consts::SIGCHLD);
    /// SIGWINCH, sent when the terminal size changes.
    pub const WINDOW_CHANGE: Self = Self(consts::SIGWINCH);
    /// SIGUSR1.
    pub const USER_DEFINED1: Self = Self(consts::SIGUSR1);
    /// SIGUSR2.
    pub const USER_DEFINED2: Self = Self(consts::SIGUSR2);

    /// Name any signal by its platform number. [Signal::new] validates it.
    pub const fn from_raw(number: i32) -> Self {
        Self(number)
    }

    /// The platform number.
    pub const fn as_raw(self) -> i32 {
        self.0
    }
}

/// One listener for one kind of signal.
///
/// Listening starts in [Signal::new], not in the first [Signal::recv].
/// Signals coalesce. After a delivery, at least one later recv completes,
/// but several deliveries may complete only one. Never count them. Each
/// listener observes a delivery independently of all others.
pub struct Signal {
    wakeups: Async<UnixStream>,
    kind: SignalKind,
    action: SigId,
}

impl Signal {
    /// Start listening. SIGKILL, SIGSTOP, SIGILL, SIGFPE and SIGSEGV are
    /// refused with InvalidInput. Other failures come from the OS, for
    /// example an unknown number or exhausted descriptors.
    pub fn new(kind: SignalKind) -> io::Result<Self> {
        // The registry panics on these.
        if consts::FORBIDDEN.contains(&kind.0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (receiver, sender) = UnixStream::pair()?;
        // The registry relies on MSG_DONTWAIT, but macOS still blocks when
        // the socket is full. A handler must never block.
        sender.set_nonblocking(true)?;
        let wakeups = Async::new(receiver)?;
        let action = low_level::pipe::register(kind.0, sender)?;
        Ok(Self {
            wakeups,
            kind,
            action,
        })
    }

    /// The signal this listener was created for.
    pub fn kind(&self) -> SignalKind {
        self.kind
    }

    /// Wait for a delivery since the listener was created or since the
    /// previous completed call. Cancellation loses nothing. A delivery
    /// that raced it completes the next call. An error means that the
    /// readiness driver failed.
    pub async fn recv(&mut self) -> io::Result<()> {
        self.wakeups.read_with(drain).await
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // Waits for running handlers, so none of them can use the sender
        // after the receiver is closed.
        low_level::unregister(self.action);
    }
}

/// Take all queued bytes as one notification.
fn drain(mut socket: &UnixStream) -> io::Result<()> {
    let mut bytes = [0; 64];
    let mut seen = false;
    loop {
        match socket.read(&mut bytes) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) if count < bytes.len() => return Ok(()),
            Ok(_) => seen = true,
            // Bytes were already consumed. Report them now.
            Err(_) if seen => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

/// Wait for one SIGINT. Listening starts with this call, before the future
/// is polled. Setup errors are reported by the future. Dropping the future
/// stops listening but leaves SIGINT ignored, as described in the
/// [module documentation](self). To handle a second Ctrl-C, keep one
/// [Signal] instead of calling this in a loop.
pub fn ctrl_c() -> impl Future<Output = io::Result<()>> + Send {
    let listener = Signal::new(SignalKind::INTERRUPT);
    async move { listener?.recv().await }
}

/// Both requests to exit, SIGINT and SIGTERM, for a program that drains.
///
/// Unlike [shutdown], it can be asked again. The first request starts an
/// orderly shutdown, and a second one during the drain can end it at once.
///
/// ```no_run
/// # async fn drain() {}
/// # async fn serve() -> std::io::Result<()> {
/// use ritsu::{future::{either, Either}, signal::Termination};
///
/// let mut requests = Termination::new()?;
/// let first = requests.recv().await?;
/// println!("stopping after {first:?}");
/// if let Either::Right(_) = either(drain(), requests.recv()).await {
///     std::process::exit(130);
/// }
/// # Ok(())
/// # }
/// ```
pub struct Termination {
    interrupt: Signal,
    terminate: Signal,
    /// Already consumed from the socket, but not returned yet.
    pending: Option<SignalKind>,
}

impl Termination {
    /// Start listening to both signals. See [Signal::new] for errors.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            interrupt: Signal::new(SignalKind::INTERRUPT)?,
            terminate: Signal::new(SignalKind::TERMINATE)?,
            pending: None,
        })
    }

    /// Wait for the next request and return its signal. If both arrived,
    /// SIGINT comes first and SIGTERM completes the next call. Requests of
    /// the same kind coalesce as in [Signal]. Pressing Ctrl-C twice quickly
    /// can therefore count once. Cancellation loses nothing.
    pub async fn recv(&mut self) -> io::Result<SignalKind> {
        if let Some(kind) = self.pending {
            crate::coop::checkpoint().await;
            self.pending = None;
            return Ok(kind);
        }
        let first = race(arrival(&mut self.interrupt), arrival(&mut self.terminate)).await?;
        // The driver may report either socket first. Reserve the second request
        // now so a new interrupt cannot overtake it on the next call.
        let other = if first == SignalKind::INTERRUPT {
            &self.terminate
        } else {
            &self.interrupt
        };
        loop {
            match drain(other.wakeups.get_ref()) {
                Ok(()) => {
                    self.pending = Some(SignalKind::TERMINATE);
                    return Ok(SignalKind::INTERRUPT);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(first),
                Err(error) => {
                    self.pending = Some(first);
                    return Err(error);
                }
            }
        }
    }
}

/// Wait for SIGINT or SIGTERM and return the one that arrived. If both
/// did, SIGINT is reported. Listening starts with this call, before the
/// future is polled. Setup errors are reported by the future. Dropping the
/// future stops listening but leaves both signals ignored. So does its
/// completion, and a second Ctrl-C has no effect. Use [Termination] to handle
/// one during a drain.
pub fn shutdown() -> impl Future<Output = io::Result<SignalKind>> + Send {
    let requests = Termination::new();
    async move { requests?.recv().await }
}

async fn arrival(listener: &mut Signal) -> io::Result<SignalKind> {
    listener.recv().await?;
    Ok(listener.kind())
}
