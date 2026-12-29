# HTTP/2 serial CPU: count empty receives first

Ritsu made **four more empty receives per plain reply and five more under
TLS** than Tokio. The difference persisted for all 4,096 replies in aggregate.
Test the cost of polling an already registered socket first. The [Linux
pilot](http2-measure.md) measured CPU ratios of 1.236 and 1.254; these macOS
counts do **not** attribute that time. No runtime change follows from them.

HPACK is not doing extra protocol work on either arm. The two servers handled
identical compressed field blocks within each transport. Neither uses Ritsu's
native [HPACK implementation](http2-design.md#hpack-implementation-boundary).

## One request after warmup

At `09c6cba2`, stable Rust 1.101.0, locked `perf/receive` dev build, Darwin
24.6 arm64, one server worker, independent two-worker client, loopback TCP.
Use [h2bench](../perf/receive/src/bin/h2bench.rs) `server` and `client` as in
[the replay instructions](http2-measure.md), row `small,1,1,1,0,1`. Warm stream
1, then count stream 3 between `ready` and `done`, excluding teardown. Require
one completed 200 with exactly 64 body bytes, clean client exit and live server.
Compare counts, not elapsed times. Each column is one observed server trace.

| Event | Tokio plain | Ritsu plain | Tokio TLS | Ritsu TLS |
| --- | ---: | ---: | ---: | ---: |
| Connection spawns (setup only) | 1 | 1 | 1 | 1 |
| New connection / stream tasks in sample | 0 / 1 | 0 / 1 | 0 / 1 | 0 / 1 |
| Connection / stream polls | 2 / 1 | 2 / 1 | 2 / 1 | 2 / 1 |
| Connection / stream waker calls | 2 / 1 | 2 / 1 | 2 / 1 | 2 / 1 |
| Configured hyper timer sleeps (by construction) | 0 | 0 | 0 | 0 |
| Reads above TLS: ready / pending | 1 / 3 | 1 / 3 | 1 / 3 | 1 / 3 |
| Socket read polls: ready / pending | 1 / 3 | 1 / 3 | 1 / 4 | 1 / 4 |
| Socket `recv`: success / would block | 1 / 0 | 1 / 4 | 1 / 0 | 1 / 5 |
| Successful receive bytes | 19 | 19 | 41 | 41 |
| Scalar / vectored write polls above TLS | 0 / 1 | 0 / 1 | 0 / 1 | 0 / 1 |
| Flush polls above TLS (all ready) | 3 | 3 | 3 | 3 |
| Socket `writev` calls / bytes | 1 / 89 | 1 / 89 | 1 / 111 | 1 / 111 |
| Extra Compat payload copies | 0 | 0 | 0 | 0 |
| Bytes offered uninitialized and initialized by Compat | 0 | 32,387 | 0 | 0 |

Temporary probes, not part of the timing build:

- Wrap both `server` spawn futures and the future passed to `Executor::execute`
  with poll counters and forwarding wakers, retaining the proxy while
  `will_wake` matches. Count wake calls, not queue insertions or thread wakes.
  Input wakes the connection; it reads, flushes, submits one stream, reads and
  flushes again. The stream wakes the connection and itself but finishes on
  its first poll. The connection polls read again, writes and flushes. See
  hyper 1.13.1 `src/proto/h2/server.rs:319` and `serve` (fixed windows, no
  timer or keepalive interval). This does not count clock reads for Date.
- Forward `AsyncRead` and `AsyncWrite` immediately inside `TokioIo` and, in
  a second pass, also below `TlsAcceptor`. Preserve `is_write_vectored`.
  Record buffer capacity, initialized and filled lengths, frame prefixes and
  poll outcomes. TLS adds a pending socket poll while returning plaintext.
- Interpose `recv`, `read`, `send` and `writev` in the test server only. Log
  descriptor, result and errno, preserving errno. Repeat without Rust probes:
  same socket counts. With only the call logger and the [full first row](../perf/h2.csv)
  (`small,1,1,4096,0,1`), each arm had 4,105 successful plain receives,
  4,096 successful TLS receives and 4,096 writes per transport. Darwin errno
  35 counts were **0 vs 16,384** plain and **0 vs 20,480** TLS (Tokio vs
  Ritsu). These are library calls, not a trace of all kernel activity. Logging
  can perturb scheduling. Linux `syscr` alone misses socket receives.

## What differs

**Readiness.** Tokio 1.55.0 `src/io/poll_evented.rs::poll_read_inner` checks
readiness before reading and clears it after a short TCP read on kqueue and
epoll. Ritsu's [poll_retry](../crates/ritsu/src/io/readiness.rs) tries the
operation first. After `WouldBlock` it subscribes and retries to close the
lost-edge race. That first pending poll costs two calls. Each later pending
poll with a live listener costs one more, even when only output woke the task.
Thus 2 + 2 plain and 2 + 3 TLS. Do not simply delete the retry; see
`data_before_or_after_subscription_is_never_lost` in the same file.

**Buffer initialization.** Both arms use `TokioIo<Box<dyn Socket>>`.
[Compat's Tokio adapter](../crates/ritsu-compat/src/tokio_io.rs) calls
`initialize_unfilled` and advances in place, not the [hyper adapter's](../crates/ritsu-compat/src/hyper.rs)
`lend` and `put_slice`. hyper-util 0.1.22 `src/rt/tokio.rs:127` builds a fresh
uninitialized `ReadBuf` per poll. Plain Compat initializes 8,111 + 3 × 8,092
bytes for 19 bytes of input, including pending polls. That is logical
initialization, not measured memory traffic or a steady-state average. Under
TLS the socket sees already initialized 4,096-byte buffers on both arms.

**Execution (control).** `server` spawns the driver once. Per stream, hyper-util
`src/rt/tokio/executor.rs` calls `tokio::spawn`; [HyperExecutor](../crates/ritsu-compat/src/hyper.rs)
allocates an ID, reserves and publishes a handle and retires it in `Entry::drop`
(three task-table lock acquisitions on this path, not three measured futexes).
Equal poll counts do not imply equal scheduling, allocation or wake costs.

### One stream task, from submission to release

Static counts at `ac55d689`, using the one-poll trace above as input. Count
successful uncontended operations, warm containers, one worker, no stealing,
no other waiters, publication before completion. Exclude protocol objects,
allocator internals, mutex internals, driver turns, idle loops and variable
waker clones inside hyper. These are not syscall or timing measurements.

- `h2bench::server` uses `HyperExecutor::new`. `execute` advances the ID
  (one successful relaxed update), inserts `None`, downgrades the shared Arc
  once and wraps the future with `Entry`. After spawn it fills the slot.
  Retirement upgrades the weak reference once and removes the slot. Three
  table locks, three map operations, no per-entry box. The temporary strong
  and weak references are released. `active()` separately locks to read length.
- [Spawner](../crates/ritsu/src/runtime.rs) `spawn_observed` advances the
  cursor once; `submit` locks one inbox, loads pending returns (swaps to zero
  if nonempty), checks closure and capacity, takes a weak reservation and
  increments live. Allocate one reply Arc shared by two endpoints and one
  boxed `Submitted`. Push once, take the root waiter and wake it after unlock
  (one ready lock if present). `drive`/`dispatch` locks the inbox once more,
  restores the waiter and pops one job. No peer scan or rescan for this job.
- [LocalExecutor](../crates/ritsu/src/executor.rs) `admit` pins the same box,
  reserves a local slot and allocates one signal Arc with a weak queue link.
  Job and ready queue share it. Enqueue and `step` pop each lock ready once;
  dispatch takes the job by Arc identity under a local borrow. Begin consumes
  the runnable permission; the signal becomes the poll waker. `Submitted`
  arms one cloned worker waker under the [reply](../crates/ritsu/src/runtime/reply.rs)
  lock and catches the payload poll. The observed connection wake targets a
  different signal; the stream self-wake marks Notified, not another enqueue.
- On success the wrapper drops the output and `Entry`. Outside the table lock
  handle drop withdraws the result and wakes the armed worker even here.
  This second stream wake coalesces. `settle` destroys the payload, upgrades
  the reservation, adds one pending credit and swaps the parked flag (no
  wake here), resolves the abandoned result and drops `Freed` (one fence,
  two vacancy loads). Thus three reply locks: begin, withdraw, resolve.
  Ready and `Job::drop` retire the signal; five signal locks including Begin
  and both stream wakes. The lease releases the slot, the box and receipt
  disappear and outstanding wakers can delay signal reclamation. Total three
  fixed allocations, not a second local join. Pending polls can rearm;
  panic, cancellation and never-polled shutdown also destroy the guard.
- Locked Tokio 1.55.0, hyper-util 0.1.22 `TokioExecutor::execute`:
  `task/spawn.rs` takes one ID increment; multi-thread `bind_new_task` →
  `task/list.rs::bind` allocates one task cell (additional future box above
  16 KiB in release), with owned, notified and join references. Bind checks
  closed under one owned-list shard lock. Binding and removal increment
  and decrement the list count once each. `worker.rs::schedule_local` uses
  the LIFO slot when enabled (displacement can push to the queue). Dropping
  the join detaches by one fast state CAS, not cancellation. `task/harness.rs`
  and `state.rs` take Running by CAS, poll with a borrowed waker, coalesce
  the running self-wake into a notified bit, drop the future and mark complete
  by one XOR. No interested joiner: discard output, release via a second
  shard lock and subtract remaining task references together; last reference
  frees the cell. No separate executor table, reply pair or withdrawal wake.
  These two list locks are not a count of all scheduler synchronization.

### Two acquisitions instead of three

Keep the same map, unique non-wrapping IDs, weak guard and spawner. Count
active tasks from before spawn to guard destruction with two sequentially
consistent updates; table length would miss a task executing before publication.
The publisher borrows the executor, so the last owner cannot vanish mid-spawn.

| First event | Under the first lock | Under the second lock |
| --- | --- | --- |
| Publication | Insert the handle | Retirement removes it |
| Retirement | Remove misses; insert `None` | Publication removes the marker and keeps the returned handle |
| Rejection | Future drop records early retirement | Publication guard clears the marker even on unwind; no handle |

Both orders release a returned handle **after** unlocking. Last-owner drop
still drops all stored handles; a late guard cannot resurrect the table.
No lock spans submission, which can synchronously drop a refused future.
Normal completion saves one of three registry locks and one map lookup, not
one third of total synchronization. Early completion still takes two locks
but needs the extra miss. The active count and guard ordering are tested,
not proved by the [entry proof](../crates/ritsu-compat/proofs/entry.rs).

### Header comparison

The [lockfile](../perf/receive/Cargo.lock) selects one h2 0.4.21
encoder and decoder in the same executable. In each direction stream 3 had one
HEADERS with END_HEADERS, no continuation or trailers. Request block hex:
`82 86 be 04 85 61 14 8e 8a 3f` (TLS changes `86` to `87` for the scheme).
Response: `88 be 0f 0d 82 71 af` on all four, then one 64-byte DATA frame.
The warm connection permits indexed fields, including Date. Date rollover can
change later blocks; identical samples rule out extra HPACK work here, not
cache effects or every possible header workload.

## Ranked experiments and comparison rules

Predictions below are falsifiable screening thresholds, not measured shares.
Use unchanged Ritsu as control and unchanged Tokio as reference.

1. **Repeated empty reads:** predict at least 5% lower Ritsu CPU/reply on
   both transports. First isolate only re-polls: in the native TCP and Unix stream `PollRead`
   path, after budget admission and checking driver failure, poll an existing
   read listener with the current waker. If still pending, return pending without a socket attempt. On an edge
   retire the listener and attempt the read. Keep the first subscribe/retry,
   failure handling and write path intact. Expect 4 → 2 and 5 → 2 empty calls
   if Linux reproduces this trace. Unchanged counts invalidate the experiment;
   a reproducible saving below 5% despite the count drop rejects this size.
   Do not change generic `poll_read_with`: it promises an attempt on each
   budgeted poll. A production change needs separate checks for replacement
   wakers, deferred polls, descriptor migration, failure, EOF and lost edges.
2. **Task submission and retirement:** test two table acquisitions rather
   than three, not detached spawn. Keep one task per stream, admission,
   executor cancellation and completion accounting. Predict 3–10% lower
   CPU/reply on both transports; below 3% with equal work rejects that size.
   Extra counter traffic could erase the saving. See [executor screen](#executor-screen).
3. **Zeroing:** predict less than 5% plain and no direct TLS saving. Vary only
   the plain read offer with a safe cap above the request size; check actual
   initialization and require unchanged frames, calls and polls. A ≥5% plain
   gain refutes the estimate. This cannot explain the common TLS penalty.

### Executor screen

Use the Linux replay below with `--ref exp/hyper-executor` (candidate)
and add `-f control=ac55d689` (`exp/empty-reads`). Both builds include
empty-read reuse. Keep all validity, pairing, latency, goodput and secondary
CPU guards below; replace only the primary CPU ceiling with **0.97** on
both transports. Confirm the recorded SHAs, identical workloads, one stream
submission and one stream poll per serial request, no rejections or leaks
and 3 → 2 registry acquisitions in separate count checks. A changed poll
pattern or unconfirmed work equivalence leaves attribution open. No timing
with counters enabled. The original read screen uses its own candidate ref
and the default control, not this branch.

[First screen](https://github.com/mkusaka/ritsu/actions/runs/52554819829), one ARM
host, seven valid pairs in all cells but 10. Medians of candidate/control:

| Cell | Goodput | CPU/reply | p99 |
| --- | ---: | ---: | ---: |
| HTTP/2 serial, plain / TLS | 1.028 / 1.014 | 0.943 / 0.919 | 1.023 / 0.966 |
| HTTP/2 cell 9, plain / TLS | 1.000 / 1.000 | 0.904 / 0.920 | 0.985 / 0.997 |
| HTTP/1.1 | 0.995 | 0.995 | **1.052** |
| Echo | 1.028 | 0.931 | 0.977 |

**Inconclusive.** The primary limit is met, but the p99 guard of HTTP/1.1 is
missed and cell 10 has no valid pair, because its client ran 10 ms late.

Rule for the repeat, fixed before it runs: four new hosts. Take the median of
the valid pairs on each host, then the median of the hosts. All limits hold as
before. A cell needs seven valid pairs on at least three hosts. The first host
is reported and not counted.

### Free Linux replay for the integrator

Predeclared screen: `reads` in `dissect.yml`, one job on one free ARM
runner. Build locked release binaries with stable 1.101.0, identical harness,
control runtime at `4ac30556` and candidate at the dispatch ref. Keep the
client binary fixed. Alternate control/candidate then candidate/control,
seven rounds per cell. The unchanged Tokio pilot is context, not a denominator.

```sh
gh workflow run dissect.yml --ref "$REF" -f runner=ubuntu-24.04-arm \
  -f hosts='[1]' -f group=reads -f runtimes=ritsu \
  -f only='.*' -f rounds=7 -f workers=1
```

The `reads-1` artifact contains both builds' server traces and `report.txt`
with the client gate timestamps, syscall counts and EAGAIN counts. Inspect
`recvfrom`/`recvmsg`, `read`, `writev`, epoll and futex separately. Traces
are diagnostic only; `samples.csv` comes from fresh untraced processes.
`host.txt` records revisions, compiler and runner details. Each `paired` line
lists goodput, CPU/reply, p99, reads and writes ratios in that order.
Use [pilot exclusions and pairing](http2-measure.md), seven valid alternating
pairs per transport, cell 1 primary, 9 and 10 as latency and batching checks.
Also guard plain HTTP/1.1 keep-alive and plain TCP echo (one warm connection,
4,096 serial 64-byte replies each, same stream adapter). Use median of the
seven within-round candidate/control ratios for each metric separately.
Require CPU/reply ≤0.95 on both primary cells and ≤1.03 elsewhere, p99
≤1.03 and goodput ≥0.97 everywhere, no errors or new exclusions. Missing
pairs, a changed client bottleneck or noisy hosts are inconclusive. Publish
all rows, not just qualifying cells. This is not the native adoption gate.
