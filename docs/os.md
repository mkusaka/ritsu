# Signals, processes and standard streams

These modules connect operating system services to any executor. They
use the shared [readiness driver](io.md) or their own threads and never
require a Ritsu `Runtime`.

| Module | Cargo feature | Platforms |
| --- | --- | --- |
| `ritsu::signal` | `signal` | Unix |

Linux and macOS are checked. Other Unix systems share the code but are
untested.

## Signals

`Signal::new(kind)` starts to listen at once. `recv().await` completes after
a delivery. `ctrl_c()` waits for SIGINT and `shutdown()` for SIGINT or
SIGTERM. Both listen from the call, before the first poll, so create them
before you announce that the service is ready.

- **Coalescing.** A delivery completes at least one later `recv`. Several
  deliveries may complete only one. Do not count signals.
- **Listeners.** Each one observes every delivery independently and holds
  two descriptors. Dropping one does not affect the others.
- **Cancellation.** Dropping a `recv` future loses nothing. The next call
  completes instead.
- **Disposition.** The first listener replaces the default action until the
  process exits. After the last listener is dropped, the signal is ignored.
  Keep a listener while Ctrl-C should have an effect.
- **Shutdown.** There is no global signal thread. `shutdown_idle_reactor`
  succeeds once all listeners and other descriptors are dropped.

The handler comes from [signal-hook](https://docs.rs/signal-hook) without its
default features. It adds the crates signal-hook and signal-hook-registry
and lets Ritsu avoid unsafe code. SIGKILL, SIGSTOP, SIGILL, SIGFPE and
SIGSEGV are refused.
