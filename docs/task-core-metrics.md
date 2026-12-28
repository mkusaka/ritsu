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
