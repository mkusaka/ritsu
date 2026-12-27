# Signals, processes and standard streams

These modules connect operating system services to any executor. They
use the shared [readiness driver](io.md) or their own threads and never
require a Ritsu `Runtime`.

| Module | Cargo feature | Platforms |
| --- | --- | --- |
| `ritsu::signal` | `signal` | Unix |
| `ritsu::process` | `process`, which enables `signal` | Unix |
| `ritsu::stdio` | none | All |

Linux and macOS are checked. Other Unix systems share the code but are
untested.

## Signals

`Signal::new(kind)` starts to listen at once. `recv().await` completes after
a delivery. `ctrl_c()` waits for SIGINT and `shutdown()` for SIGINT or
SIGTERM. Both listen from the call, before the first poll, so create them
before you announce that the service is ready. A service with a drain should
use `Termination`, which can also receive a second request while it drains.

- **Coalescing.** A delivery completes at least one later `recv`. Several
  deliveries may complete only one. Do not count signals.
- **Listeners.** Each one observes every delivery independently and holds
  two descriptors. Dropping one does not affect the others.
- **Cancellation.** Dropping a `recv` future loses nothing. The next call
  completes instead.
- **Disposition.** The first listener replaces the default action until the
  process exits. After the last listener is dropped, the signal is ignored.
  Keep a listener while Ctrl-C should have an effect. Ritsu does not restore
  the default. The registry is shared, so it cannot know whether other code
  still listens or whether the signal was ignored at startup.
- **Forked children.** Between fork and exec a child still runs the handler.
  A signal sent to it is then reported to the parent and ignored by the child.
  Launches through `posix_spawn` have no such window. The standard library
  forks instead for `pre_exec`, a user, group or root directory change, and a
  bare program name with a changed `PATH`. Closing the window needs a signal
  mask around fork, which requires unsafe code. If such a child must
  stop, send the signal again after `spawn` returns.
- **Shutdown.** There is no global signal thread. `shutdown_idle_reactor`
  succeeds once all listeners and other descriptors are dropped.

The handler comes from [signal-hook](https://docs.rs/signal-hook) without its
default features. It adds the crates signal-hook and signal-hook-registry
and lets Ritsu avoid unsafe code. SIGKILL, SIGSTOP, SIGILL, SIGFPE and
SIGSEGV are refused.

## Child processes

`Command` wraps `std::process::Command`. `spawn` returns a `Child`, `status`
waits for the exit and `output` also collects stdout and stderr. Piped
streams implement `AsyncRead` and `AsyncWrite`.

```rust
let output = Command::new("git").args(["status", "-s"]).output().await?;
```

To connect two children, pass one end to the other command:

```rust
let input = producer.stdout.take().unwrap().into_stdio()?;
let output = Command::new("wc").stdin(input).output().await?;
```

A command keeps such an end open until it is dropped. Do not store it, or the
other child may never see EOF or a closed pipe.

| Topic | Contract |
| --- | --- |
| Deadlock | `output` and `wait_with_output` drain both pipes concurrently. With `wait`, drain piped output yourself at the same time |
| Memory | `output` collects everything. `output_limited(limit, overflow)` keeps a prefix of each stream, reports what was cut, and either discards the rest or kills the child |
| Stdin | `wait` closes `child.stdin` unless you took it. `output` uses an empty stdin by default |
| Cancelling `wait` | Loses nothing except the open stdin. Call it again, or kill the child |
| Cancelling `status` or `output` | Drops the child. It keeps running unless `kill_on_drop(true)` was set |
| Signals | `send_signal(SignalKind::TERMINATE)` asks for an orderly exit. Realtime signals are refused |
| Killing | `start_kill` only sends SIGKILL, `kill` also reaps. Descendants survive unless the child leads a group |
| Groups | `new_process_group()` makes the child lead its own group. `kill_on_drop`, and so a timeout around `output`, then kills all descendants that stayed in it. `signal_group` reaches them until the child is reaped. It also keeps Ctrl-C on a terminal away from the child |
| Blocking | `spawn` blocks the calling thread until the program is loaded. Outside Linux, launches are serialized |

**Exit notification.** Linux opens a pidfd on the first `wait` that has to
suspend. macOS, and Linux without pidfd support, use one SIGCHLD listener
per waiting child. Every exit then rechecks all waiting children, and the
listener needs two descriptors. This is simple but costs quadratic work for
many concurrent children. Linux also switches to SIGCHLD if a pidfd cannot be
registered, or if it reports an exit that a tracer still has to collect.

**Zombies.** A dropped child that still runs moves to a list owned by the
`ritsu-reaper` thread. It sleeps until SIGCHLD, reaps by PID and ends when
the list is empty. If the thread cannot start, the next launch or drop tries
again. A drop checks only its own child. Each wakeup of the thread checks all
its children, outside any lock. A child you keep without waiting for it stays a zombie after its
exit, as with the standard library.

**PID reuse.** An unreaped PID cannot be recycled. After reaping, `id`
returns None and no method sends a signal. This breaks if the program
ignores SIGCHLD or calls `waitpid(-1)` elsewhere. Ritsu checks for a lost
child before each signal, which narrows that race but cannot close it.

**Group numbers.** A group has the PID of its leader as its number. The kernel
reuses neither while the leader is unreaped, even as a zombie. Ritsu therefore
signals a group only before it reaps the leader, and refuses afterwards. A child
that exits normally and leaves a background process behind is not cleaned up
by `wait` or `output`. Processes that move to another group or session, as
daemons do, are out of reach.

**Pipe inheritance.** macOS cannot create a pipe that is closed on exec in one
step. A launch at the same moment could pass it to an unrelated child, which
then delays EOF until it exits. Ritsu serializes its own launches there.
Launches through `std::process` or other libraries can still interfere.

On every system, a child being launched also holds copies of all descriptors
until its exec completes. If you close a pipe at that moment, the peer sees EOF
or a broken pipe slightly later. Do not rely on an immediate effect while
other threads launch processes.

Not provided: pseudo-terminals.

## Standard streams

`stdin()`, `stdout()` and `stderr()` return handles that implement
`AsyncRead` or `AsyncWrite`. Descriptors inherited from a shell are shared
with other processes, so Ritsu never makes them nonblocking. Each stream has
one blocking thread, started by its first use and kept until the process
exits.

- **Pending stdin.** A started read cannot be cancelled. Dropping the future
  only stops waiting. The thread keeps the bytes for the next Ritsu read.
  Until input arrives it also holds the `std::io::stdin` lock, and it may
  take input meant for a child that shares the terminal.
- **Shutdown.** Neither `Runtime::shutdown` nor the end of main waits for
  that thread.
- **Writes.** A call returns the number of bytes the OS accepted. An
  immediate exit then loses nothing. Each call costs a thread handoff, so
  batch small writes. After an error none of the bytes of that call are
  written, now or later.
- **Nonblocking descriptors.** Another process may set this mode on a shared
  descriptor. Ritsu then waits for readiness on its thread instead of
  returning WouldBlock.
- **Cancelled writes.** The thread still writes bytes it already received,
  ahead of later writes. If the process exits first, they are lost. Await the
  write to be certain.
- **Mixing.** Both sides use the locks of `std::io`, so `println!` does not
  interleave within one write of at most 64 KiB. Text that `print!` still
  buffers is flushed first, so the order is kept. Do not hold such a lock
  across an await.

Systems other than Linux and macOS write through the buffer of `std::io`.
After an error there, the bytes may still appear later.

## Example and checks

[supervise](../crates/ritsu/examples/supervise.rs) forwards the output of a
child and kills it on Ctrl-C.

```sh
cargo +stable run --locked -p ritsu --features process --example supervise
cargo +stable nextest run --locked -p ritsu --features process --test signal --test process --test stdio
cargo +stable nextest run --locked -p ritsu --features process --lib process:: stdio::
```

The tests use real signals and subprocesses. The handler, the kernel and the
standard library remain trusted. There is no model or proof for these
modules.
