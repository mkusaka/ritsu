# Platform support

This page lists what each target has and which CI job checks it. A feature
without a CI job is not claimed as supported.

| Target | Level | Checked by |
| --- | --- | --- |
| Linux x86-64 | Primary | [Checks](../.github/workflows/ci.yml): Clippy and tests for the workspace, selected Miri tests, Loom models, proofs and a strict io_uring suite |
| macOS arm64 | Tested | [macOS readiness](../.github/workflows/macos.yml): Clippy for the library and tests for the workspace |
| Windows x86-64, MSVC | Fallback | [Windows](../.github/workflows/windows.yml): Clippy for `ritsu`, tests for `ritsu`, `verus-async` and `verus-memory` |
| Other targets | Untested | Nothing. `x86_64-unknown-freebsd` passed `cargo check` once by hand on 2026-12-27 |

The Windows job was added on 2026-12-27 and had not run when this page was
written. Look at its latest result before relying on that row.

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
| Positional file driver | Tested | Tested | Tested, moves the cursor | Compiles |
| io_uring, `uring` feature | Tested, needs kernel support | No effect | No effect | No effect |
| Signals | Feature `signal`, tested in CI | Feature `signal`, tested in CI | Not implemented | Not implemented |
| Child processes | Feature `process`, tested in CI | Feature `process`, tested in CI | Not implemented | Not implemented |
| Async standard streams | Tested in CI | Tested in CI | Not implemented | Not implemented |

Timers use one Ritsu thread and the monotonic clock of the standard library
on every target.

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

- **File cursor.** `File::read_at`, `File::write_at` and their pooled forms
  move the cursor of the file, because Windows duplicates share it. Do not
  run them at the same time as cursor operations, and seek before the next
  one. On Unix the cursor stays in place.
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
