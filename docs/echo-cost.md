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
exchange after observing the server workers asleep, and traffic without that
gate. The initial unforced run uses eight-request trains. If parking makes
the trains unstable, collect a separate stream as well; keep both. Report all
sizes and disagreement instead of reporting just the
most favorable slope. Treat latest adjacent slopes more than 5% apart as
unstable; a small function need not itself be stable to account for its exact
sample contribution. Count syscall types separately with strace, report
executed, identifiable linked-ELF atomic instructions separately from lock
calls, and do not count a local saving offset by more atomics or syscalls.
Instruction counts under instrumentation are not CPU or tail measurements.

Timer cancellation uses the 64-byte echo as a control: add one first poll and
cancel before the reply, then report both the combined server cost and its
paired difference from echo, including any scheduling side effects. A train
has at most eight outstanding exchanges, a stream up to 1,024, and neither
claims to prevent parking.

The deciding screen uses the [adaptive rules](adaptive-lookout.md) and
[join guardrails](shard-lookout.md#screen-fixed-before-timing-on-x64-and-arm64).
Use paired free hosts on both Linux architectures, with CPU/reply and p99 on
the same rows; report p99.9 and service checks separately. The rest workload
schedules eight requests together every 100 ms across 64 connections. Require
80 replies/s ±1%, launch p99 ≤100 µs and at least 75% of arrivals within 25 µs
of the preceding one. Compare the entire burst against the unchanged joined
arm: at most 3% more CPU/reply or p99. The first- and series-help tests are
separate from these burst results. Do not adopt an arm from the counts.

## Dispatch (integrator only)

Publish the integrated ref with `c33085b0` available as the unchanged joined
control. Verify `LONG_RUNNER` is unset or free. Use eight rotating rounds on
three hosts per architecture; the duplicate adaptive control detects drift.

```sh
for runner in ubuntu-24.04 github-arm64; do
  gh workflow run prototype.yml --repo mkusaka/ritsu --ref "$REF" -f runner="$runner" \
    -f groups='["any"]' -f hosts='[1,2,3]' -f rounds=8 -f workers=2 -f window=10000 -f checks=true \
    -f runtimes='ritsu,tokio,proto-lazy,proto-lazy-adaptive,proto-lazy-adaptive@w2,proto-lazy-shards+c33085b0,proto-lazy-shards' \
    -f only='^(single-(5000|20000)(-64)?|rest-burst-64|closed-64-64|busy-worker|even-paced|paced-64|blocked-worker(-first|-series)?)$'
done
```

Download each architecture's artifacts separately; compare shared rounds by
host and scenario. Require at least three qualified matches on each host and
check the existing adaptive-reference CPU and service limits before ranking
arms. Keep raw rows, environment, throughput, lag and p99.9. If the result
qualifies, run the separate same-depth replay screen before any paid run.
