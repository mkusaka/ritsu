# Platform support

This page lists what each target has and which CI job checks it. A feature
without a CI job is not claimed as supported.

| Target | Level | Checked by |
| --- | --- | --- |
| Linux x86-64 | Primary | [Checks](../.github/workflows/ci.yml): Clippy and tests for the workspace, selected Miri tests, Loom models, proofs and a strict io_uring suite |
| macOS arm64 | Tested | [macOS readiness](../.github/workflows/macos.yml): Clippy for the library and tests for the workspace |
| Windows x86-64, MSVC | Fallback | [Windows](../.github/workflows/windows.yml): Clippy for `ritsu`, tests for `ritsu`, `verus-async` and `verus-memory` |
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
| Async standard streams | Tested in CI | Tested in CI | Not implemented | Not implemented |

Timers use the monotonic clock of the standard library on every target. On Linux and
macOS a runtime worker fires its own timers by default, see the
[decision](decisions/0017-timers-in-driver.md). Everything else uses one Ritsu thread.

## Limits of the fallback

- **Dependencies.** Targets other than Linux and macOS pull in `async-io`
  and its helper thread. `shutdown_idle_reactor` does not exist there, so
  that thread cannot be joined.
- **Fairness.** A direct socket read or write does not use the
  cooperative budget of `ritsu::coop`. A task that loops over a socket that is
  always ready can delay its peers. `Transfer` and `CopyState` do use the
  budget. Elsewhere call `coop::checkpoint` in such loops.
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
| `Stream::connect` can try for more than a minute | It would take that long and needs an address that never answers |
| After `accept` fails for lack of descriptors, the next call fails at once | The limit belongs to the whole test process. A test needs a process of its own |
| `shutdown` and `peer_addr` can fail on macOS once the connection has ended | It depends on timing. `close_write` hides it, which is tested |
| `sync_all` may not cover the directory entry of a new file | Needs a power failure |
