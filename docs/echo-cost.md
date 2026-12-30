# Echo cost: count the server, then screen the runtime

The candidate is the opt-in joined arm, not a replacement for the present
core. Keep the shared lazy, shared adaptive, present Ritsu and Tokio arms in
the count matrix. The earlier [cost map](cost-map.md) included the peer and
varied with parking; its totals are not a per-reply budget. Preserve readiness,
rescue, timer delivery and shutdown. Nonblocking socket I/O, epoll wakeup and
the runnable handoff are distinct costs; only work the present core avoids is
a plausible prototype-specific saving.

## Criteria fixed before counting

Use official stable and Linux release code. Trace only the server; verify every
reply in a separate peer. For each arm collect echo, WebSocket and cancel
of a freshly polled timer at three doubling sizes. Measure a gated single
exchange after observing the server workers asleep, and a short train without
that gate. Report all sizes and disagreement instead of reporting just the
most favorable slope. Treat latest adjacent slopes more than 5% apart as
unstable; a small function need not itself be stable to account for its exact
sample contribution. Count syscall types separately with strace, report
executed, identifiable linked-ELF atomic instructions separately from lock
calls, and do not count a local saving offset by more atomics or syscalls.
Instruction counts under instrumentation are not CPU or tail measurements.

Timer cancellation uses the 64-byte echo as a control: add one first poll and
cancel before the reply, then report both the combined server cost and its
paired difference from echo, including any scheduling side effects. A train
has at most eight outstanding exchanges; it has no guarantee against parking.

The deciding screen uses the [adaptive rules](adaptive-lookout.md) and
[join guardrails](shard-lookout.md#screen-fixed-before-timing-on-x64-and-arm64).
Use paired free hosts on both Linux architectures, with CPU/reply and p99 on
the same rows; report p99.9 and service checks separately. Do not adopt an arm
from the instruction counts.
