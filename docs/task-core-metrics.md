# Measuring the prototype scheduler (unstable)

No features: compile the sites out. `counters`: one 128-byte-aligned block
per worker thread, including a separate block for a lookout when registered.
Only that thread writes, by relaxed load and store. Register at thread start,
fold into retired totals at exit. Only registration, retirement and the reader
lock the registry. `runtime::counts()` keeps the old names and order; unlike
the old `COUNTS` and `marks::WRITES`, it excludes work on outside threads.
Read differences modulo 2^64. Samples are not simultaneous. `diagnostics`
(names, hooks and the existing core's process counters) stays independent.

`metric-times` adds paired samples: mark roughly 1 in 64 runnable publications
with a thread-local pseudo-random selector. Read the monotonic clock then,
at dispatch and on return, not every turn. Histograms count samples, not
estimates; upper bounds are inclusive microseconds, last bucket unbounded.
For independent samples a bucket fraction p has standard error about
sqrt(p(1-p)/n) for n samples. Correlation, clock resolution and measurement
cost can bias it; there is no worst-case relative guarantee. Poll duration
includes task bookkeeping. Compare 64 times sampled poll nanoseconds with
awake nanoseconds (completed intervals outside the wait only).

Read queue hints and admission state on demand on the spawner. Match distinct
live holders against queued wakers, not just the number waiting. This is a
warning, not proof: alternate branches may progress, wrapped wakers may hide
holders. Cancellation and grants leave the line by the existing room rules.
A wake is empty if neither a turn nor a delivery follows before the next wait.
Reasons describe observed work, not kernel causality; calls can coalesce.

## Reading a run

- `Spawner::metrics()` returns `shortest`, `longest`, `waiting`, `waits`,
  `all_waiting`. The last three concern the runtime limit, not scope quotas.
  The line counts insertions under its existing lock, even from outside.
- `runtime::counts()` and `metrics::workers()` expose totals and live blocks.
  Use `migrations / polls`; first polls cannot migrate. `moves` is not this
  numerator. `shortest` and `longest` here remain sums at deliveries.
  `sleep_{event,timer,work,look}` counts actual wait calls by intended duty.
  `wake_` and `empty_` use stop, event, timer, task already queued, look
  deadline, then spare (including role calls and spurious returns), in that
  order. The worker wake reason `lookout` is reserved. `lookout_wakes` counts
  the separate thread's wait returns, `lookout_events` and `lookout_timers`
  its socket events and due timers. `lookout_locks` counts worker entries
  into the gate and `lookout_signals` their requests to end a rest.
  `fetches`, `fetch_empty`, `fetch_full` count
  queue waits including nonblocking ones by returned event count, not kernel
  calls. `fetch_role_miss` counts unsuccessful nonblocking role requests.
- `metric-times`: `runnable_us_*`, `poll_us_*`, `awake_ns`, `sample_poll_ns`.
  `metrics::turns()` keeps 64 paired observations per live worker: previous,
  publisher and next worker (one-based, zero absent), runnable and poll µs
  (floor, capped at 16,777,215). Publication survives transfers; a wake during
  poll starts its next interval on requeue. Cancelled before Begin means no
  sample. The publisher need not be an event deliverer. No request IDs, batch
  positions or depth history. Do not combine marginal percentiles.

## Cost on arm64 macOS

Median process instructions per operation (`proc_pid_rusage` v4, five runs
of 500,000, stable release, one codegen unit, one worker, watch disabled).
The parent read before starting a task and after shutdown. The task either
woke itself on every pending poll or spawned and awaited one ready child at
a time. These are counts, not estimates of contention or elapsed time.

| Operation | Off | counters | metric-times |
| --- | ---: | ---: | ---: |
| Self-wake turn | 392 | 509 | 581 |
| Spawn and join | 2,009 | 2,296 | 2,483 |

The `scripts/same-code.sh` comparison with a prototype two-worker nested
spawn/join client instead of the current-core client found 1,663 symbol and
94,874 normalized disassembly lines identical to 63bc6e35 with features off.
