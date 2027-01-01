# Platform support

The fixed-driver rows below describe the control. On the [switch rehearsal](task-core-stage2.md), Linux and macOS use the shared native queue; other targets retain their socket fallback. Cross-compiles do not substitute for the native replacement gates.

This page lists what each target has and which CI job checks it. A feature
without a CI job is not claimed as supported.

| Target | Level | Checked by |
| --- | --- | --- |
| Linux x86-64 | Primary | [Checks](../.github/workflows/ci.yml): Clippy and tests for the workspace, selected Miri tests, Loom models, proofs and a strict io_uring suite |
| macOS arm64 | Tested | [macOS readiness](../.github/workflows/macos.yml): Clippy for the library and tests for the workspace, daily and for changes of its own code |
| Windows x86-64, MSVC | Fallback | [Checks](../.github/workflows/ci.yml): Clippy for `ritsu`, tests for `ritsu`, `verus-async` and `verus-memory`, and those for the [new core](#the-new-core-on-windows) that need no Unix |
| Other targets | Untested | Nothing. `x86_64-unknown-freebsd` passed `cargo check` once by hand on 2026-12-27 |

[Windows fallback](https://github.com/mkusaka/ritsu/actions/runs/52033956814)
and [macOS readiness](https://github.com/mkusaka/ritsu/actions/runs/52033956764)
both passed at `62cd2c7a`. The [dependency check](../scripts/dependencies.sh)
also resolves the core crate for these targets from Linux, with default and
all features. This checks conditional dependencies without running target code.
Each proof library is checked separately for normal and build dependencies.

## Features

"Tested" means that the job above runs tests that use the feature.

| Feature | Linux | macOS | Windows | Other Unix |
| --- | --- | --- | --- | --- |
| Executors, channels, synchronization | Tested | Tested | Tested | Compiles |
| Readiness for TCP and UDP | epoll, tested | kqueue, tested | async-io, tested | async-io, compiles |
| Unix stream sockets | Tested | Tested | Not available | Compiles |
| `shutdown_idle_reactor` | Tested | Tested | Not available | Not available |
| `inline-readiness` feature | Tested | Tested | No effect | No effect |
| Timers | Tested | Tested | Tested | Compiles |
| `FileSystem` and blocking pools | Tested | Tested | Tested | Compiles |
| Positional file driver | Tested | Tested | Tested | Compiles |
| io_uring, `uring` feature | Tested, needs kernel support | No effect | No effect | No effect |
| Signals | Feature `signal`, tested in CI | Feature `signal`, tested in CI | Not implemented | Not implemented |
| Child processes | Feature `process`, tested in CI | Feature `process`, tested in CI | Not implemented | Not implemented |
| Async standard streams | Tested in CI | Tested in CI | Tested in CI | Compiles |

Timers use the monotonic clock of the standard library on every target. On Linux and
macOS a runtime worker fires its own timers by default, see the
[decision](decisions/0017-timers-in-driver.md). Everything else uses one Ritsu thread.

## Limits of the fallback

- **Dependencies.** Targets other than Linux and macOS pull in `async-io`
  and its helper thread. `shutdown_idle_reactor` does not exist there, so
  that thread cannot be joined.
- **Performance.** Not measured. The figures in [I/O](io.md) are for Linux
  and macOS.

## Limits on Windows

- **File cursor.** Windows moves the cursor on positional I/O, and duplicates
  share it. `fs::File` therefore keeps its own cursor there, so positional
  operations do not disturb sequential ones. Two cases remain. Operations
  submitted directly to a `files` driver still move the cursor of the
  `std::fs::File` passed in. After positional I/O on a file opened in append
  mode, which is unsupported, the tracked cursor can be wrong.
- **Local sockets.** `UnixStream` and `UnixListener` do not exist, so the
  tests that need them are skipped. They cover cancelled reads, half-close
  with vectored reads and some outcomes of `close_gracefully`.
- **Proofs.** Verus, Loom and Miri do not run on Windows. The shared state
  transitions are the same source, but the fallback driver has no proof.

- **Timers.** The system ends a timed wait only every 15.6 ms or so. A timer never fires early, but in CI one was up to 16 ms late.

## The new core on Windows

The [prototype](task-core-prototype.md) of the new task core has the same level there as `ritsu`: tasks, timers, limits, scopes and
supervisors. Blocking work, files, standard streams and the TCP and UDP sockets are those of `ritsu`, and wake a task as any other thread does.
Its event queue there has only a bell and a time limit, see [plain.rs](../crates/ritsu-core-proto/src/sys/plain.rs).

| Not promised on Windows | Instead |
| --- | --- |
| Help for a task behind a long turn within about 1 ms | Within about one tick. An idle worker mostly took it at once, and at worst after 15 ms |
| A timer that is as punctual as in `ritsu` | At worst both are one tick late. In the middle this one is [later](#why-timers-are-later) |
| Sockets in the event queue of the runtime | Each event goes through the thread of async-io |
| Unix sockets, signals, child processes | Not in `ritsu` either |

Loom, Shuttle and the proofs do not run on Windows. They cover the rules, but not plain.rs.

### Why timers are later

**The look at the other workers cuts one wait into several.** Its limit is 1 ms, and Windows ends such a wait only at the next tick. A timer
of 5 ms is over by then, and one of 20 ms waits for one more tick. It is not the event queue: the same queue without the look is as punctual as
`ritsu` and as a bare condition variable.

| Median delay, range of the rounds | Sleep of 5 ms | Sleep of 20 ms |
| --- | ---: | ---: |
| New core | 10.6 to 10.8 ms | 11.0 to 11.1 ms |
| New core without the look, `watch(None)` | 4.1 to 4.6 ms | 1.8 to 2.1 ms |
| `ritsu` | 4.2 to 4.8 ms, once 10.1 | 2.1 to 5.2 ms |
| A condition variable | 4.2 to 5.0 ms | 2.1 to 5.1 ms |
| Largest delay of all | 14.8 ms | 15.8 ms |

Four rounds of 100 sleeps for each row, eight for `ritsu`, in two processes of
[one job](https://github.com/mkusaka/ritsu/actions/runs/52329372011). A count on macOS, where the rules are the same, shows the cuts: for each
sleep the two workers wait 5.1 to 5.4 times, and 3 of these waits end by a limit. Without the look they wait 2.1 to 2.2 times, and none does.

Nothing is changed for this now. How idle workers look after busy ones is being redesigned, and the row without the look is what a new design
can reach.

## Check another target

This needs no linker or SDK and finds compile errors only.

```sh
rustup target add x86_64-pc-windows-msvc
cargo +stable check --locked --target x86_64-pc-windows-msvc \
  -p ritsu -p verus-async -p verus-memory --all-targets
```

## Statements about the operating systems

The API documentation says what the kernel does in some cases. The test
[platform.rs](../crates/ritsu/tests/platform.rs) checks these on every system in CI, the
last three on Linux and macOS:

- Dropping a listener resets connections that it did not accept
- Dropping a stream with unread input resets the connection, and `close_gracefully` avoids it
- Nagle's algorithm is on by default
- A buffer that is too small cuts a packet, and only Windows reports it. A packet can be empty
- A connected UDP socket ignores strangers and reports an earlier refusal
- A Unix path outlives its listener, and the next bind fails
- Connecting to a Unix listener with a full queue fails at once
- `close_write` succeeds after the peer has gone

Not tested:

| Statement | Why |
| --- | --- |
| `TcpStream::connect` can try for more than a minute | It would take that long and needs an address that never answers |
| After `accept` fails for lack of descriptors, the next call fails at once | The limit belongs to the whole test process. A test needs a process of its own |
| `shutdown` and `peer_addr` can fail on macOS once the connection has ended | It depends on timing. `close_write` hides it, which is tested |
| `sync_all` may not cover the directory entry of a new file | Needs a power failure |
