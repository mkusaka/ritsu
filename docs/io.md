# I/O and cancellation

## What survives a timeout?

| Operation | If you drop the pending future |
| --- | --- |
| One [socket](../crates/ritsu/src/io.rs) read, write, accept or receive | No transfer. A completed call has already taken effect. A successful write means local acceptance, not peer delivery. |
| `read_exact` or `write_all` | A prefix may have moved. Repeating the entire write can duplicate bytes. Keep a [Transfer](../crates/ritsu/src/io/transfer.rs) outside the timeout and resume it on the same stream. |
| `CopyState::run` | Keep the state: its buffer can hold bytes already read but not yet written. Finishing does not flush or close the sink. |
| [Blocking work](../crates/ritsu/src/blocking.rs) | Do not infer that a running job stopped. In particular a dropped [file write](files.md) can still take effect. A cursor alone cannot make that retry safe. |

The transfer rules depend on the underlying stream. A custom implementation
must say whether a pending call can have side effects. See the [copy proof](../crates/ritsu/proofs/copy.rs)
and [stream contracts](record/io.md#stream-trait-contracts).

## Connecting to one of several addresses

`TcpStream::connect_any` starts the first listed address, then [alternates
IPv4 and IPv6](dial.md) while both remain. Even for explicit lists, order is
preserved within each family, not across families. Starts are 250 ms apart
unless a failure allows an earlier start. At most eight attempts run at
once across both families, counting duplicates separately. Each has its own deadline. `connect_host` resolves names first, for at
most 30 seconds; use an outer timeout to include that wait. On success the other sockets close. On
cancellation all attempts close, but a peer may have seen a connection.
If all fail, the error is for the last address in the list, not necessarily
the last to finish. See the [race](../crates/ritsu/src/io/connect.rs),
[attempt accounting](../crates/ritsu/src/io/connect_steps.rs) and
[record](record/io.md#connecting-to-one-of-several-addresses).

## Split streams

[Borrowed halves](../crates/ritsu/src/io/split.rs) leave the socket open on
drop. Dropping an owned write half attempts a write shutdown. Dropping only
the owned read half leaves writes open. A shutdown is not an acknowledgement
from the peer.

## Registration proof boundary

Readiness means retry, not success. The [retry loop](../crates/ritsu/src/io/readiness.rs)
tries the nonblocking operation, subscribes on `WouldBlock`, then tries
again before sleeping. The recheck covers an edge before subscription.
The opt-in [retained-readiness trial](readiness-loop.md#retaining-a-miss-across-enrollment)
lets native async waits validate that miss instead of repeating the syscall.
A terminal driver error can end the wait. Do not switch a descriptor back to
blocking mode through an alias.

For [hand-written polls](../crates/ritsu/src/io/polling.rs), retain one
`PollState` per concurrent task and descriptor. Read and write registrations
are separate. Repolling updates the waker. Dropping the state cancels the
wait, not an operation that already succeeded.

The [readiness proof](../crates/ritsu/proofs/readiness.rs) checks token and
listener decisions, not the kernel. The [Loom model](../crates/ritsu/loom/tests/readiness.rs)
checks an edge racing subscription. See also [socket tests](../crates/ritsu/tests/readiness.rs)
and the [proof record](record/io.md#registration-proof-boundary).

## Linux placement decision

The [Runtime builder](../crates/ritsu/src/runtime/builder.rs) defaults to
`IoDriver::Worker`, not the dedicated reactor used as the baseline in the
[placement experiments](record/io.md#linux-placement-decision). Workers
wait for sockets and timers when idle. A plain [LocalExecutor](../crates/ritsu/src/executor.rs)
uses the reactor thread. A worker that cannot create its queue also falls
back. See [driver ownership and fallback](driver.md). Progress depends on
the driver running and tasks returning from poll.

### Borrowed Linux readiness registrations

[epoll](../crates/ritsu/src/io/linux.rs) uses registration tokens. In the
[shared readiness code](../crates/ritsu/src/io/readiness.rs), async waits
borrow a `BorrowedEvent` by default. The `inline-readiness` feature selects
[another implementation](../crates/ritsu/src/io/edge.rs). Hand-written polls
keep an owned listener in either case. [Registration record](record/io.md#borrowed-linux-readiness-registrations).

### Linux readiness registration and loopback cost

[Registration and loopback measurements](record/io.md#linux-readiness-registration-and-loopback-cost).

### Immediate edge retries and the inline Event head

[Retry and storage experiments](record/io.md#immediate-edge-retries-and-the-inline-event-head).

### Parked endpoint experiment

[Idle worker comparison](record/io.md#parked-endpoint-experiment).

### Loaded epoll placement

[Placement under load](record/io.md#loaded-epoll-placement).

### Linux TCP accept flags

`accept4-nonblock` is an experiment, not the default. Like the prototype
(`crates/ritsu-core-proto/src/net.rs` at `7d95c3c5`), ask Linux for both
`SOCK_CLOEXEC` and `SOCK_NONBLOCK` on creation. Unlike the prototype, keep
the peer address. Only that owned descriptor bypasses flag setup; arbitrary
imports still need it. Registration, failure cleanup by drop and the
[subscribe then retry rule](readiness-loop.md) stay the same. Kernel flags
and address conversion are trusted, not proved.

On arm64 Linux with stable 1.101.0, build `perf/baseline`'s release `probe`
with and without `--features ritsu/accept4-nonblock`. The counts suite
(`perf/baseline.py`, `system_calls`, three differences of 1,000 and 500)
found 12.564 → 10.262 calls per accepted connection and 5.268 → 5.258 per
reused echo request. Only the two `fcntl` calls (2 → 0) are the predicted
saving. Trace overhead can push a turn past the [worker](driver.md) service
threshold and add a nonblocking wait. Do not infer CPU or latency from the
totals. Before adoption compare connection churn on multiple Linux hosts,
including p99, help latency, CPU per connection and throughput; steady echo
alone amortizes setup away.

## macOS readiness

The [macOS driver](../crates/ritsu/src/io/kqueue.rs) uses kqueue, not a
periodic descriptor scan. It tracks descriptor ownership as well as tokens:
adding a filter twice for the same descriptor can change an existing
registration. [Backend evidence](record/io.md#macos-readiness).

### Former poll driver

[Former implementation and measurements](record/io.md#former-poll-driver).

## Periodic deadlines

A late [interval](../crates/ritsu/src/io/interval.rs) defaults to Burst:
advance one period from the old deadline. Skip advances to the next future
point on the same schedule. Delay starts a new period from now. These are
[deadline calculations](../crates/ritsu/src/io/interval_steps.rs), not a
bound on when the task will run. [Interval proof](../crates/ritsu/proofs/interval.rs).

[Full I/O record](record/io.md), including buffer ownership, blocking jobs,
socket options, cancellation tests and performance comparisons.
