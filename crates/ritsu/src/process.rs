//! Child processes.
//!
//! ```
//! use ritsu::{time::timeout, process::Command, LocalExecutor};
//! use std::time::Duration;
//!
//! let mut command = Command::new("echo");
//! // Without this, the child would run on after the timeout.
//! command.arg("hello").kill_on_drop(true);
//! let output = timeout(Duration::from_secs(10), command.output());
//! let output = LocalExecutor::new().run_until(output).expect("in time")?;
//! assert!(output.status.success());
//! assert_eq!(output.stdout, b"hello\n");
//! # std::io::Result::Ok(())
//! ```
//!
//! [Command] wraps [std::process::Command]. Linux waits on a pidfd. Other
//! Unix systems, and Linux without pidfd support, listen for SIGCHLD and
//! check their own child after each delivery.
//!
//! # Reaping
//!
//! Only [Child] waits for its process, always by its own PID, so children
//! started by other code are never touched. The PID stays reserved until
//! that wait succeeds. Afterwards no method signals it again. Dropping a
//! running [Child] hands it to a background thread that reaps it when it
//! exits. The thread exists only while such orphans do.
//!
//! This requires the default SIGCHLD behavior. If the process ignores
//! SIGCHLD or other code waits for arbitrary children, the kernel may
//! recycle the PID early. Waiting then fails and the child is treated as
//! lost, but a signal sent at the same moment could reach a stranger.
use crate::{
    future::try_join,
    io::{Async, AsyncRead, AsyncWrite, Transfer},
    signal::{Signal, SignalKind},
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::fd::OwnedFd,
    path::Path,
    process::{ExitStatus, Output, Stdio},
};

// The new core compiles this file by its path, and then a plain `mod` looks elsewhere.
#[path = "process/orphan.rs"]
mod orphan;

/// Bytes requested by one step of `read_to_end`.
const CHUNK: usize = 32 * 1024;

#[cfg(not(target_os = "linux"))]
static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A process builder. Every launch uses the current settings.
#[derive(Debug)]
pub struct Command {
    inner: std::process::Command,
    // Whether the caller chose stdin, stdout and stderr.
    chosen: [bool; 3],
    kill_on_drop: bool,
    leads_group: bool,
}

impl Command {
    /// Run this program without arguments, with the inherited environment
    /// and working directory.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            inner: std::process::Command::new(program),
            chosen: [false; 3],
            kill_on_drop: false,
            leads_group: false,
        }
    }

    /// Append one argument.
    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.inner.arg(arg);
        self
    }

    /// Append several arguments.
    pub fn args(&mut self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> &mut Self {
        self.inner.args(args);
        self
    }

    /// Set one environment variable.
    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env(key, value);
        self
    }

    /// Remove one environment variable.
    pub fn env_remove(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        self.inner.env_remove(key);
        self
    }

    /// Start from an empty environment.
    pub fn env_clear(&mut self) -> &mut Self {
        self.inner.env_clear();
        self
    }

    /// Set the working directory of the child.
    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.inner.current_dir(dir);
        self
    }

    /// Choose stdin. The default is null for [Command::output] and
    /// inherited otherwise.
    pub fn stdin(&mut self, stdio: impl Into<Stdio>) -> &mut Self {
        self.inner.stdin(stdio);
        self.chosen[0] = true;
        self
    }

    /// Choose stdout. The default is piped for [Command::output] and
    /// inherited otherwise.
    pub fn stdout(&mut self, stdio: impl Into<Stdio>) -> &mut Self {
        self.inner.stdout(stdio);
        self.chosen[1] = true;
        self
    }

    /// Choose stderr. The default is piped for [Command::output] and
    /// inherited otherwise.
    pub fn stderr(&mut self, stdio: impl Into<Stdio>) -> &mut Self {
        self.inner.stderr(stdio);
        self.chosen[2] = true;
        self
    }

    /// Send SIGKILL when a [Child] is dropped before it was reaped. This
    /// includes cancelling [Command::status] and [Command::output]. Off by
    /// default. Descendants of the child are only killed together with
    /// [Command::new_process_group].
    pub fn kill_on_drop(&mut self, kill: bool) -> &mut Self {
        self.kill_on_drop = kill;
        self
    }

    /// Start each child as the leader of a new process group.
    ///
    /// Descendants belong to it unless they leave on purpose, as daemons and
    /// interactive shells do for their jobs. The group makes them reachable:
    ///
    /// - [Command::kill_on_drop] and [Overflow::Kill] kill the whole group,
    ///   even if the child itself has exited but was not reaped yet. A
    ///   timeout around [Command::output] therefore leaves nothing behind.
    /// - [Child::signal_group] signals it. [Child::send_signal],
    ///   [Child::start_kill] and [Child::kill] still address the child only.
    ///
    /// Once the child is reaped, the group is out of reach. Its number may
    /// belong to a new group by then. A command that exits normally and
    /// leaves a background process behind is not cleaned up.
    ///
    /// The group also separates the child from the terminal. Ctrl-C reaches
    /// only this program, which can then stop the child in its own time, and
    /// reading from the terminal stops the child.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn new_process_group(&mut self) -> &mut Self {
        std::os::unix::process::CommandExt::process_group(&mut self.inner, 0);
        self.leads_group = true;
        self
    }

    /// Access settings without a wrapper here, such as those of
    /// [CommandExt](std::os::unix::process::CommandExt). Choose standard
    /// streams through this type instead, or a launch overrides them. Some
    /// of these settings, such as `pre_exec`, make the standard library
    /// fork. A handled signal that hits the child before exec is then
    /// ignored there. See [crate::signal].
    pub fn as_std_mut(&mut self) -> &mut std::process::Command {
        &mut self.inner
    }

    /// Start the process. This blocks the calling thread until the program
    /// is loaded, usually briefly. If a pipe cannot be registered with the
    /// readiness driver, the new process is killed and the error returned.
    pub fn spawn(&mut self) -> io::Result<Child> {
        self.launch([Stdio::inherit, Stdio::inherit, Stdio::inherit])
    }

    /// Start the process and wait for it to exit. Our ends of chosen pipes
    /// are closed immediately. Cancellation drops the [Child]. It then keeps
    /// running and is reaped in the background unless
    /// [Command::kill_on_drop] is set.
    pub async fn status(&mut self) -> io::Result<ExitStatus> {
        let mut child = self.spawn()?;
        child.stdout = None;
        child.stderr = None;
        child.wait().await
    }

    /// Start the process and collect its output. Stdout and stderr are
    /// drained concurrently, so neither can block the child. Completes when
    /// both reach EOF and the child exits. A descendant that keeps a pipe
    /// open delays this. Cancellation discards the collected output and
    /// treats the child like [Command::status].
    ///
    /// The child decides how much memory this takes. Use
    /// [Command::output_limited] for a program that is not trusted.
    pub async fn output(&mut self) -> io::Result<Output> {
        let child = self.launch([Stdio::null, Stdio::piped, Stdio::piped])?;
        child.wait_with_output().await
    }

    /// Like [Command::output], but keep at most `limit` bytes of each stream.
    ///
    /// `overflow` decides what happens to a child that writes more. The
    /// result says which streams were cut. Memory use is bounded by twice
    /// the limit and a fixed buffer per stream. This does not limit the
    /// time. Wrap the call in [timeout](crate::time::timeout) for that, with
    /// [Command::kill_on_drop] set.
    ///
    /// ```
    /// use ritsu::{process::{Command, Overflow}, LocalExecutor};
    ///
    /// let mut command = Command::new("sh");
    /// command.args(["-c", "printf 123456; exit 3"]);
    /// let output = command.output_limited(4, Overflow::Discard);
    /// let output = LocalExecutor::new().run_until(output).unwrap();
    /// assert_eq!(output.stdout, b"1234");
    /// assert!(output.stdout_cut && !output.stderr_cut);
    /// assert_eq!(output.status.code(), Some(3));
    /// ```
    pub async fn output_limited(
        &mut self,
        limit: usize,
        overflow: Overflow,
    ) -> io::Result<LimitedOutput> {
        let child = self.launch([Stdio::null, Stdio::piped, Stdio::piped])?;
        child.wait_with_limited_output(limit, overflow).await
    }

    fn launch(&mut self, defaults: [fn() -> Stdio; 3]) -> io::Result<Child> {
        // Retry a background reaper that could not start earlier.
        orphan::retry();
        let [stdin, stdout, stderr] = defaults;
        if !self.chosen[0] {
            self.inner.stdin(stdin());
        }
        if !self.chosen[1] {
            self.inner.stdout(stdout());
        }
        if !self.chosen[2] {
            self.inner.stderr(stderr());
        }
        let mut process = {
            // Without pipe2, a pipe is briefly inheritable. A concurrent
            // launch would leak it to an unrelated child and delay EOF.
            #[cfg(not(target_os = "linux"))]
            let _launch = LAUNCH.lock().unwrap_or_else(|e| e.into_inner());
            self.inner.spawn()?
        };
        let (stdin, stdout, stderr) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        );
        // An error below drops this handle, which must not leave a process
        // that the caller never learns about.
        let mut handle = Handle {
            process: Some(process),
            state: State::Running,
            kill_on_drop: true,
            leads_group: self.leads_group,
        };
        let stdin = stdin
            .map(pipe)
            .transpose()?
            .map(|pipe| ChildStdin(Some(pipe)));
        let stdout = stdout.map(pipe).transpose()?.map(ChildStdout);
        let stderr = stderr.map(pipe).transpose()?.map(ChildStderr);
        handle.kill_on_drop = self.kill_on_drop;
        Ok(Child {
            stdin,
            stdout,
            stderr,
            watcher: None,
            handle,
        })
    }
}

/// Our end of a pipe has its own open file description. Nonblocking mode
/// does not affect the end inherited by the child.
fn pipe(end: impl Into<OwnedFd>) -> io::Result<Async<File>> {
    Async::new(File::from(end.into()))
}

/// The other child needs a blocking descriptor. The duplicate shares its
/// status flags with ours, which is closed right after.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn blocking(end: Async<File>) -> io::Result<Stdio> {
    use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
    let file = end.get_ref().try_clone()?;
    fcntl_setfl(&file, fcntl_getfl(&file)? - OFlags::NONBLOCK)?;
    Ok(file.into())
}

/// The write end of a child's stdin.
///
/// Dropping it ends the input of the child, and so does
/// [`close_write`](AsyncWrite::close_write). Both close the descriptor, since a pipe has
/// no other way to say it. Later writes fail with BrokenPipe.
pub struct ChildStdin(Option<Async<File>>);
/// The read end of a child's stdout.
pub struct ChildStdout(Async<File>);
/// The read end of a child's stderr.
pub struct ChildStderr(Async<File>);

impl ChildStdin {
    /// Turn this end into stdout or stderr of another [Command], so that
    /// both children exchange data without this program. That command keeps
    /// it open until it is dropped or given another stream. Drop it after
    /// the launch, or this child never sees EOF. An error closes this end.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn into_stdio(self) -> io::Result<Stdio> {
        blocking(self.0.ok_or(io::ErrorKind::BrokenPipe)?)
    }

    /// Write a prefix. Cancellation before completion writes nothing. Fails with
    /// BrokenPipe if the read end is closed, or this end by
    /// [`close_write`](AsyncWrite::close_write).
    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(pipe) = &self.0 else {
            crate::coop::checkpoint().await;
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        pipe.write_with(|mut file| file.write(bytes)).await
    }

    /// Write everything. Cancellation may leave a written prefix. Use
    /// [Transfer] to retain its length.
    pub async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        Transfer::new(bytes).write_all(self).await
    }
}
impl AsyncWrite for ChildStdin {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        Self::write(self, src).await
    }
    async fn close_write(&mut self) -> io::Result<()> {
        self.0 = None;
        Ok(())
    }
}

macro_rules! output_pipe {
    ($kind:ty) => {
        impl $kind {
            /// Turn this end into stdin of another [Command], so that both
            /// children exchange data without this program. Bytes already
            /// read are not returned. That command keeps it open until it
            /// is dropped or given another stream. Drop it after the
            /// launch, or this child never sees a closed pipe. An error
            /// closes this end.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            pub fn into_stdio(self) -> io::Result<Stdio> {
                blocking(self.0)
            }

            /// Read available bytes. Zero on a nonempty buffer is EOF.
            /// Cancellation before completion consumes nothing.
            pub async fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0.read_with(|mut file| file.read(bytes)).await
            }

            /// Append everything until EOF and return the number of bytes
            /// added by this call. After cancellation or an error, the
            /// bytes read so far remain in the vector, so a later call
            /// continues without loss.
            ///
            /// The child decides how much memory this takes. Use
            /// [Command::output_limited] for a program that is not trusted.
            pub async fn read_to_end(&mut self, bytes: &mut Vec<u8>) -> io::Result<usize> {
                let start = bytes.len();
                while self.0.read_with(|file| append(file, bytes)).await? > 0 {}
                Ok(bytes.len() - start)
            }
        }
        impl AsyncRead for $kind {
            async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
                Self::read(self, dst).await
            }
        }
    };
}
output_pipe!(ChildStdout);
output_pipe!(ChildStderr);

/// What to do with a child that writes more than the caller wants to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// Read and drop the rest, so that the child can finish normally. A child
    /// that writes forever then keeps the call waiting forever.
    Discard,
    /// Kill the child at once, close both pipes and wait for its exit. The
    /// status is that of the kill, unless the child was already gone. With
    /// [Command::new_process_group] this includes its descendants.
    Kill,
}

/// The result of [Command::output_limited].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitedOutput {
    /// How the child ended.
    pub status: ExitStatus,
    /// The first bytes of stdout, up to the limit.
    pub stdout: Vec<u8>,
    /// The first bytes of stderr, up to the limit.
    pub stderr: Vec<u8>,
    /// The child wrote more to stdout than was kept.
    pub stdout_cut: bool,
    /// The child wrote more to stderr than was kept.
    pub stderr_cut: bool,
}

#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    cut: bool,
}

/// Why reading stopped before EOF.
enum Stopped {
    Overflow,
    Failed(io::Error),
}

/// Read until EOF. The caller keeps the pipe, because closing it early would
/// end the child with SIGPIPE before a kill reaches it.
async fn drain(
    pipe: &Option<Async<File>>,
    capture: &mut Capture,
    limit: usize,
    overflow: Overflow,
) -> Result<(), Stopped> {
    let Some(pipe) = pipe else { return Ok(()) };
    loop {
        let read = pipe.read_with(|file| append(file, &mut capture.bytes));
        if read.await.map_err(Stopped::Failed)? == 0 {
            return Ok(());
        }
        if capture.bytes.len() > limit {
            capture.bytes.truncate(limit);
            capture.cut = true;
            if overflow == Overflow::Kill {
                return Err(Stopped::Overflow);
            }
        }
    }
}

/// Never leave padding in the vector, even if the caller stops waiting.
fn append(mut file: &File, bytes: &mut Vec<u8>) -> io::Result<usize> {
    let start = bytes.len();
    bytes.resize(start + CHUNK, 0);
    let result = file.read(&mut bytes[start..]);
    bytes.truncate(start + result.as_ref().map_or(0, |count| *count));
    result
}

enum State {
    /// Not reaped. The PID still belongs to this child.
    Running,
    Exited(ExitStatus),
    /// Reaped by someone else. The PID may belong to a stranger.
    Lost,
}

/// Owns the duty to reap the process.
struct Handle {
    // Absent only after drop started.
    process: Option<std::process::Child>,
    state: State,
    kill_on_drop: bool,
    leads_group: bool,
}

impl Handle {
    fn running(&mut self) -> Option<&mut std::process::Child> {
        match self.state {
            State::Running => self.process.as_mut(),
            State::Exited(_) | State::Lost => None,
        }
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self.state {
            State::Exited(status) => return Ok(Some(status)),
            State::Lost => return Err(io::Error::other("the child was reaped elsewhere")),
            State::Running => (),
        }
        let Some(process) = self.running() else {
            return Ok(None);
        };
        match process.try_wait() {
            Ok(Some(status)) => {
                self.state = State::Exited(status);
                Ok(Some(status))
            }
            Ok(None) => Ok(None),
            // A nonblocking wait for our own child fails only if it is gone.
            Err(error) => {
                self.state = State::Lost;
                Err(error)
            }
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        // Notice a lost child before its PID is used.
        self.try_wait()?;
        match self.running() {
            Some(process) => process.kill(),
            None => Ok(()),
        }
    }

    /// Same guard as [Handle::kill].
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn signal(&mut self, signal: rustix::process::Signal) -> io::Result<()> {
        use rustix::process::{kill_process, Pid};
        self.try_wait()?;
        match self.running() {
            Some(process) => Ok(kill_process(Pid::from_child(process), signal)?),
            None => Ok(()),
        }
    }
}

/// Signal the group led by a child that was not reaped yet. It may have
/// exited. A zombie keeps its PID, and the kernel gives a group number to no
/// other process or group while either exists.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn signal_led_group(
    leader: &std::process::Child,
    signal: rustix::process::Signal,
) -> io::Result<()> {
    use rustix::{
        io::Errno,
        process::{kill_process_group, test_kill_process, waitid, Pid, WaitId, WaitIdOptions},
    };
    let pid = Pid::from_child(leader);
    // Look without reaping. This fails if other code has reaped the leader.
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    waitid(WaitId::Pid(pid), options)?;
    match kill_process_group(pid, signal) {
        // Nobody is left to signal.
        Err(Errno::SRCH) => Ok(()),
        // macOS also says this if only an exiting leader is left. That one
        // may be signalled, unlike a leader that changed its user.
        Err(Errno::PERM) if test_kill_process(pid) != Err(Errno::PERM) => Ok(()),
        result => Ok(result?),
    }
}

impl Handle {
    /// Unlike the other methods this must not wait first. Reaping the leader
    /// would release the number of the group.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn signal_group(&mut self, signal: rustix::process::Signal) -> io::Result<()> {
        if !self.leads_group {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match self.running() {
            Some(process) => signal_led_group(process, signal),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// Kill the group if there is one. Call this before [Handle::kill], which
    /// may reap the leader.
    fn kill_group(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let _ = self.signal_group(rustix::process::Signal::KILL);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if self.kill_on_drop {
            self.kill_group();
            let _ = self.kill();
        }
        if matches!(self.try_wait(), Ok(None)) {
            if let Some(process) = self.process.take() {
                orphan::adopt(process);
            }
        }
    }
}

/// Reports that a child may have exited.
enum Watcher {
    #[cfg(target_os = "linux")]
    Descriptor(Async<OwnedFd>),
    ChildSignal(Signal),
}

impl Watcher {
    /// The child must not be reaped yet, so that its PID is still valid.
    fn new(process: &std::process::Child) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use rustix::process::{pidfd_open, Pid, PidfdFlags};
            // Old kernels and some sandboxes do not support this, and
            // registration can fail on its own.
            let descriptor = pidfd_open(Pid::from_child(process), PidfdFlags::empty());
            if let Some(ready) = descriptor.ok().and_then(|fd| Async::new(fd).ok()) {
                return Ok(Self::Descriptor(ready));
            }
        }
        let _ = process;
        Self::child_signal()
    }

    fn child_signal() -> io::Result<Self> {
        Signal::new(SignalKind::CHILD).map(Self::ChildSignal)
    }

    async fn changed(&mut self) -> io::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Descriptor(descriptor) => descriptor.readable().await,
            Self::ChildSignal(signal) => signal.recv().await,
        }
    }
}

/// A started process.
///
/// Dropping it does not stop the process, unless [Command::kill_on_drop]
/// is set. In both cases the process is reaped in the background, so it
/// does not stay a zombie while this program runs.
pub struct Child {
    /// Present if stdin was piped. Take it to write, drop it to signal EOF.
    pub stdin: Option<ChildStdin>,
    /// Present if stdout was piped.
    pub stdout: Option<ChildStdout>,
    /// Present if stderr was piped.
    pub stderr: Option<ChildStderr>,
    watcher: Option<Watcher>,
    handle: Handle,
}

impl Child {
    /// The process ID, or None once the child was reaped.
    pub fn id(&self) -> Option<u32> {
        match self.handle.state {
            State::Running => self.handle.process.as_ref().map(|process| process.id()),
            State::Exited(_) | State::Lost => None,
        }
    }

    /// Reap the child if it has exited. Never waits and never closes
    /// stdin. Repeated calls return the same status.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = self.handle.try_wait();
        if self.id().is_none() {
            self.watcher = None;
        }
        result
    }

    /// Wait for the exit and reap the child. The first poll closes
    /// [Child::stdin] if it was not taken, so that a child reading until
    /// EOF can finish. Drain piped output concurrently, or the child can
    /// block on a full pipe forever. Cancellation loses nothing else. Call
    /// this again or use any other method. Later calls return the same
    /// status.
    ///
    /// One thread wakes everybody who waits for a child in this process. So
    /// a waker of your own that blocks holds up the others.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.stdin = None;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            if let Some(watcher) = &mut self.watcher {
                watcher.changed().await?;
                #[cfg(target_os = "linux")]
                if matches!(self.watcher, Some(Watcher::Descriptor(_)))
                    && self.try_wait()?.is_none()
                {
                    // A tracer has to reap the child first. The descriptor
                    // stays readable meanwhile, but the kernel sends
                    // SIGCHLD once the child is ours. Check again after
                    // this registration too.
                    self.watcher = Some(Watcher::child_signal()?);
                }
            } else if let Some(process) = self.handle.running() {
                // Check again. The exit may precede this registration.
                self.watcher = Some(Watcher::new(process)?);
            }
        }
    }

    /// Close stdin, drain the remaining piped output concurrently and wait
    /// for the exit. Streams that were taken or not piped yield no bytes.
    /// Cancellation drops the child and the collected output.
    pub async fn wait_with_output(self) -> io::Result<Output> {
        let output = self.wait_with_limited_output(usize::MAX, Overflow::Discard);
        let LimitedOutput {
            status,
            stdout,
            stderr,
            ..
        } = output.await?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    /// Like [Child::wait_with_output], but keep at most `limit` bytes of each
    /// stream. See [Command::output_limited].
    pub async fn wait_with_limited_output(
        mut self,
        limit: usize,
        overflow: Overflow,
    ) -> io::Result<LimitedOutput> {
        self.stdin = None;
        let stdout = self.stdout.take().map(|pipe| pipe.0);
        let stderr = self.stderr.take().map(|pipe| pipe.0);
        let (mut out, mut err) = (Capture::default(), Capture::default());
        let done = try_join(
            drain(&stdout, &mut out, limit, overflow),
            drain(&stderr, &mut err, limit, overflow),
        )
        .await;
        match done {
            Ok(_) => {}
            Err(Stopped::Overflow) => {
                self.handle.kill_group();
                self.start_kill()?;
            }
            Err(Stopped::Failed(error)) => return Err(error),
        }
        drop((stdout, stderr));
        Ok(LimitedOutput {
            status: self.wait().await?,
            stdout: out.bytes,
            stderr: err.bytes,
            stdout_cut: out.cut,
            stderr_cut: err.cut,
        })
    }

    /// Send any named signal, for example [SignalKind::TERMINATE] to ask
    /// for an orderly exit. Succeeds without sending anything if the child
    /// has already exited. Numbers without a name, including zero and
    /// realtime signals, are refused with InvalidInput. The signal goes to
    /// this process only, not to its descendants. See [Child::signal_group].
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn send_signal(&mut self, kind: SignalKind) -> io::Result<()> {
        let signal = rustix::process::Signal::from_named_raw(kind.as_raw())
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.handle.signal(signal)
    }

    /// Send any named signal to every process in the group of a child started
    /// with [Command::new_process_group].
    ///
    /// Works until the child is reaped by a wait, also if it has already
    /// exited and only descendants are left. Afterwards this fails with
    /// NotFound, because the number may belong to a stranger. To clean up
    /// after a child that exits by itself, signal the group before waiting.
    /// Fails with InvalidInput for a child without its own group and for
    /// signals refused by [Child::send_signal]. A process that joins the group
    /// at the same moment can miss the signal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn signal_group(&mut self, kind: SignalKind) -> io::Result<()> {
        let signal = rustix::process::Signal::from_named_raw(kind.as_raw())
            .ok_or(io::ErrorKind::InvalidInput)?;
        self.handle.signal_group(signal)
    }

    /// Send SIGKILL without waiting. Succeeds without sending anything if
    /// the child has already exited. Call [Child::wait] to reap it.
    pub fn start_kill(&mut self) -> io::Result<()> {
        self.handle.kill()
    }

    /// Send SIGKILL and reap the child. The signal is sent by the first
    /// poll. Cancellation afterwards does not revoke it.
    pub async fn kill(&mut self) -> io::Result<()> {
        self.start_kill()?;
        self.wait().await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{time::timeout, LocalExecutor};
    use std::time::Duration;

    #[test]
    fn child_signal_watcher_reports_the_exit() {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take();
        // Force the fallback on systems that would use a pidfd.
        child.watcher = Some(Watcher::ChildSignal(
            Signal::new(SignalKind::CHILD).unwrap(),
        ));
        assert!(child.try_wait().unwrap().is_none());
        let ex = LocalExecutor::new();
        assert!(ex
            .run_until(timeout(Duration::from_millis(5), child.wait()))
            .is_err());
        drop(stdin);
        let status = ex.run_until(timeout(Duration::from_secs(60), child.wait()));
        assert!(status.unwrap().unwrap().success());
        assert!(child.watcher.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_descriptor_is_used_and_replaced_if_it_reports_too_early() {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take();
        let ex = LocalExecutor::new();
        let short = Duration::from_millis(5);
        assert!(ex.run_until(timeout(short, child.wait())).is_err());
        assert!(matches!(child.watcher, Some(Watcher::Descriptor(_))));
        // Always readable, like the descriptor of a traced zombie.
        let ready = rustix::event::eventfd(1, rustix::event::EventfdFlags::CLOEXEC).unwrap();
        child.watcher = Some(Watcher::Descriptor(Async::new(ready).unwrap()));
        assert!(ex.run_until(timeout(short, child.wait())).is_err());
        assert!(matches!(child.watcher, Some(Watcher::ChildSignal(_))));
        drop(stdin);
        let status = ex.run_until(timeout(Duration::from_secs(60), child.wait()));
        assert!(status.unwrap().unwrap().success());
    }

    #[test]
    fn a_child_reaped_elsewhere_is_never_signalled() {
        let mut child = Command::new("true").spawn().unwrap();
        // Another part of the program steals the exit status.
        let pid = rustix::process::Pid::from_raw(child.id().unwrap() as i32);
        rustix::process::waitpid(pid, rustix::process::WaitOptions::empty()).unwrap();
        assert!(child.send_signal(SignalKind::TERMINATE).is_err());
        assert!(child.start_kill().is_err());
        assert_eq!(child.id(), None);
        assert!(child.try_wait().is_err());
        assert!(child.signal_group(SignalKind::KILL).is_err());
        let ex = LocalExecutor::new();
        assert!(ex
            .run_until(timeout(Duration::from_secs(60), child.wait()))
            .unwrap()
            .is_err());
    }
}
