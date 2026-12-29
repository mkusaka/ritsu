# Light-load lookout screen — fixed before implementation

Keep the default. Compare only the sharded prototype against its merged
control `745f55d2`. The [previous screen](task-core-shards-experiment.md)
found 0.485/0.493 outer returns per 5k single reply on x64/arm64, close to
one per 400 µs. Removing both lookout and callers did not isolate a cause.

**Prediction.** Rest on an all-asleep scan instead of waiting for 25 quiet
scans. On queues with a movable alarm the first worker out can request a
scan one interval later, covering intervening short turns with one alarm.
Expect fewer outer returns and lower CPU/reply at 5k for both arrival shapes;
20k may leave too few idle gaps. Immediate notification alone may replace
periodic returns with one interrupt per request. As in [Go 1.24.0 sysmon](https://github.com/golang/go/blob/go1.24.0/src/runtime/proc.go),
rest requires a wake path; unlike Go we cannot observe blocking calls or
back off scans for awake workers to 10 ms. Do not change steals or delivery.

## Protocol

Official Rust 1.101.0, free Ubuntu 24.04 x64 then arm64 separately, three
hosts each, two workers and two separate client CPUs. Rotate all five arms
within five paired 10 s rounds per host after 500 ms warmup: Ritsu, Tokio,
`proto-lazy+745f55d2`, identical `proto-lazy+745f55d2@h32` (default haul),
`proto-lazy` at the new tip. Require identical benchmark sources and passing
checks. Record SHAs, host/CPU details, raw rounds, valid counts and host ratios.

- 64 B bursts (`even-paced`, `even-paced-1000`, `paced-64`, `paced-1000`)
  and singles (`single-5000`, `single-20000`, each also with `-64`):
  5,000 and 20,000/s at 64 and 1,000 connections. Include `blocked-worker`
  and busy `closed-1000-64`, `closed-1000-16384` with two client threads.
- Separately after timing use one instrumented window per host and cell:
  delta `lookout_wakes` / completed replies (all returns, including interrupts
  and assisted events), plus re-arms/reply for the new arm. Never mix counters
  with timing. Idle with a registered socket must stop scanning. On Linux
  require lone-child help p99 ≤1 ms over 500 starts and socket and timer
  callback maxima ≤20 ms with 1/2/8 workers blocked. Not poll or OS bounds.
- Reject failed, incomplete or zero-reply samples, single-client p99 launch
  lag >100 µs and closed samples missing busiest-thread utilization or above
  90%. Pair by round. Gate each metric separately: at least three valid pairs
  per host including controls, duplicate/control median in [0.97,1.03] on
  every host. Missing hosts, failed gates or missing reference data mean
  inconclusive, never a pass. Take median paired ratios within host then
  median across the three hosts per architecture. Before reading candidate
  results choose the better Ritsu/Tokio reference per metric by median of
  within-host medians. Report both separately.
- Require CPU/reply and p99 ≤1.03 of the better reference; busy replies/s
  ≥0.98 (stricter than 3% parity); fixed-rate p50 and p99.9 ≤1.03. Also
  enforce these limits against unchanged, **p99 ≤1.00 against unchanged**.
  Any decided regression beyond these limits rejects the change. Require
  >3% CPU savings and fewer median returns/reply versus unchanged in every
  5k cell on both architectures to support the prediction. Flat or higher
  returns refute the mechanism there; fewer returns without the CPU drop
  refute the proposed saving. No extrapolation to paid hosts or replacement.

## Reading the screen

Use workflow group `lookout` with `only=.*` and `window=10000`. Each host
writes `lookout.csv` for timing, `lookout-counts.md` for the subsequent
instrumented windows and `rescue.txt` for the release tests. Apply the
rules above to the raw rows, not the workflow's descriptive summary.
`client_peak` is the busiest closed client thread's CPU fraction. A
`lookout_rearms` increment counts an alarm request or interrupt, not
necessarily a timer system call. The [Loom model](../crates/ritsu-core-proto/tests/lookout_loom.rs)
found that clearing rest before making the request lets a second worker
enter user code with no deadline and no request. Serialize rest publication
and re-arm, keeping rest visible through the request. A worker that sees
no rest still skips the lock. An interval that overflows the clock falls
back to 100 years for both the scan and the re-arm.
No new per-poll write is needed. An all-asleep sample clears subscriptions
and turn history before rest. An alarm installed before wait entry survives
because an empty deadline does not cancel an earlier alarm. On queues with
no movable alarm the first worker interrupts the wait instead. Two unchanged
observations still take at most two nominal intervals absent scheduling or
service delays.
