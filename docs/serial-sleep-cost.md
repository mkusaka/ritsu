# Where serial 1 ms sleep spends CPU

## Criteria before tracing

The [help sweep](help-cost.md#results) left the excess with regular looks
turned off. Use `f5245e3f`, two workers, three free hosts per architecture.
Run native, no regular looks, fixed 1 ms looks, present and Tokio. Do not
change alarm, I/O or wake policy. Run a paired timing control with Tokio's
requested delay shortened until its observed duration resembles Ritsu's,
and lengthen native and present to about Tokio's observed duration. Report
actual completion times, not parameters alone. Predict that a longer wait
increases CPU only if it gives the background thread more opportunities to
run. A timing intervention that does not match the elapsed sleep is not a
matched-latency estimate.

Collect independent windows: untraced process user/system time, thread CPU
and voluntary/involuntary switches; CPU-clock stack samples on a separate
plain process; and per-thread syscall traces joined to marked registration,
expiry and resumption. The trace build adds only role markers, including the
pinned Tokio dependency in the disposable archive. Never time it as the
product. Report `/proc` thread user/system ticks at their native resolution;
process user/system microseconds and thread scheduled nanoseconds are
independent cross-checks. Tracer-induced wake schedules are not native rates.

Predict that a short already-committed lookout wait can avoid the direct
peer call; a slow or absent regular look more often causes both a peer
request and the deadline signal. Look for this difference in the actual
request paths rather than inferring it from lower CPU. To attribute the CPU
excess, assign sampled on-CPU stacks to disjoint timer, event, wake/scheduler,
lookout or probe work; calibrate these proportions against untraced CPU.
Thread totals and syscall counts are checks, not additive CPU costs. Require
at least 90% of the excess over present to be covered by named parts, and
report unknown stacks, accounting gaps and perturbation explicitly. Leave
ARM64 burst alone. Do not pilot a repair without evidence that it can reach
≤2.7 calls/sleep, ≤6.8 per HTTP request, no echo regression and held p99 ≤3 ms.
