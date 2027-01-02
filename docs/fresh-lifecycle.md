# What wakes the second worker on a fresh connection?

## Hypothesis and limits before the screen

The earlier [ARM64 totals](stage2-attribution.md#fresh-connections-on-arm64)
are **calls**, not two extra wakes. In the archived V3 H1 A trace the
external acceptor issues 963 private futex wakes on the moving core and
979 on present. Only on the moving core do workers issue another 935 wake
calls, often directly after `EPOLL_CTL_ADD`. There is also a wait for the
newly active worker to sleep again. Tokio 1.55.0 uses its reactor's eventfd
as well as futexes. Count both, and distinguish syscall attempts from wakes
returning one. The old trace omits epoll waits; it cannot identify every
reason or measure when a worker returned to sleep.

The candidate creates `TcpStream` on the worker. `Async::new` registers it,
`Driver::add_with_limit` calls `attend` if the queue can gain a waiter, and
`Bell::ring` can wake another worker before anyone has tried to read. Unlike
an external `spawn`, this is a request for driver coverage, not a runnable
connection. In contrast the moving listener's own `accept` already tries I/O
before registering. Tokio 1.55.0 `net/tcp/stream.rs` and `io/poll_evented.rs`
register on adoption; its shared poller need not use the same bell. Linux
`epoll_ctl(2)` ADD samples current readiness. The [prior placement
trial](fresh-spawn-trial.md) did not remove this source of work.

**Single intervention:** only for adopted moving TCP streams, set nonblocking
mode immediately, keep the shared-descriptor flag, and take the existing
unregistered path through `Io::attempt`. Leave `Async::new`, UDP, listeners,
Unix sockets and the present implementation eager. A real miss still needs
registration and attendance before suspension. The [schedule test](../crates/ritsu-core-proto/tests/fresh_spawn_schedule.rs)
checks arrivals on either side of ADD and subscription against omitting
attendance; Linux readiness and eventual delivery are assumptions. Do not
suppress a call for a published child or hand off an unprotected event.
A connection that completes without waiting needs neither ADD nor that
attendance call. Expected cost: registration errors are reported at the
first operation that needs it; a miss can cost an extra syscall. Recheck
[readiness tickets and generations](core-readiness-proof.md) and duplicate
teardown. No new sleep, cancellation or wake transition.

- On three free GitHub ARM64 machines use official 1.101.0, two server
  workers on separate physical cores from the client, 500 fresh connections/s,
  16 lanes, 64 bytes each way, two-second windows, rotated/reversed starts,
  two labels and five rounds. Require checked replies, counts and closes,
  launch p99 ≤100 µs and client CPU ≤90%. Compare only common valid labels
  (at least three rounds per label); report both label medians, then pair
  host means of those medians. No invalid sample is a zero. No pooling
  with Ubicloud, earlier runs, or diagnostic builds.
- External H1 is primary. Predict ≥10% less CPU and ≥0.5 fewer worker wakes
  per connection. A smaller improvement is useful only if it beats the
  duplicate range of both versions on at least two hosts and the median
  CPU ratio is below one. Require the paired host median CPU and p99 ratios
  ≤1.10 vs eager for H1, HTTPS, WebSocket and H2. Report present and Tokio
  separately. Require zero lost help and held p99 ≤3 ms in 200 blocks;
  the no-help plant must show ≥25 ms median held. Keep missed cases open.
- Separately compare H1 `serve` driven by `block_on` and by a spawned task.
  The public API is still present-core only. Replay its source with moving
  listener, spawner and JoinSet bindings, not a second public backend.
  Tokio uses its own listener and Hyper. Do not transfer a gain on `from_std`
  to the public accept loop or recommend moving its shutdown supervisor onto
  a worker from CPU alone.
- Count H1 sites using [burstgap's pinned counter](https://github.com/mkusaka/ritsu/blob/46a7227d/perf/atomic_sites.py)
  in a separate rebuilt sysroot, never for timing. Keep unknown lines and
  unmatched wake reasons visible. Count idle returns in a separate kernel
  trace, not as native CPU. Burstgap `46a7227d` optimizes already registered
  operations and scheduling; sleepfloor `063c0681` changes waits, alarm
  coverage and offers. Neither removes this first registration.
- For x86-64 repeat the [identity controls](fresh-spawn-trial.md#criteria-before-timing)
  once, retaining the 15% perturbation and join exclusions. A name in a new
  trace cannot identify a vanished TID in an old one.
