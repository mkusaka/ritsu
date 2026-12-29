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

**Execution.** `server` spawns the driver once. Per stream, hyper-util
`src/rt/tokio/executor.rs` calls `tokio::spawn`; [HyperExecutor](../crates/ritsu-compat/src/hyper.rs)
allocates an ID, reserves and publishes a handle and retires it in `Entry::drop`
(three task-table lock acquisitions on this path, not three measured futexes).
Equal poll counts do not imply equal scheduling, allocation or wake costs.

**Headers.** The [lockfile](../perf/receive/Cargo.lock) selects one h2 0.4.21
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
2. **Task submission and retirement:** predict another 3–10% on both. Compare
   a benchmark-only direct detached spawn for this fixed-lifetime server,
   keeping one task per stream and checking admission and completion. Below
   3% with equal polls rejects that size. Detaching is not a replacement for
   executor cancellation on drop.
3. **Zeroing:** predict less than 5% plain and no direct TLS saving. Vary only
   the plain read offer with a safe cap above the request size; check actual
   initialization and require unchanged frames, calls and polls. A ≥5% plain
   gain refutes the estimate. This cannot explain the common TLS penalty.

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

#### First screen and the repeat

[One ARM host](https://github.com/mkusaka/ritsu/actions/runs/52554815671), seven
valid pairs per cell. Medians of candidate/control:

| Cell | Goodput | CPU/reply | p99 |
| --- | ---: | ---: | ---: |
| HTTP/2 serial, plain / TLS | 1.106 / 1.087 | 0.827 / 0.866 | 0.929 / 0.925 |
| HTTP/2 cell 9, plain / TLS | 1.000 / 1.000 | 0.898 / 0.873 | 0.996 / 0.995 |
| HTTP/2 cell 10, plain / TLS | 1.000 / 1.000 | 0.987 / 0.939 | 0.978 / 0.941 |
| HTTP/1.1 | 1.005 | **1.157** | **1.039** |
| Echo | 0.980 | **1.113** | **1.047** |

Empty receives fell from 4 to 2 and from 5 to 2 per reply as predicted. The two
guards miss their limits, so this is **not adopted**. Their single pairs range
from 0.90 to 1.27 and from 0.89 to 1.18, too wide for one host to decide.

Rule for the repeat, fixed before it runs: four new hosts, the same command with
`hosts='[1,2,3,4]'`. Take the median of the pairs on each host, then the median
of the four hosts. The same limits hold. The first host is reported and not
counted. A guard above 1.03 again rejects this form.
