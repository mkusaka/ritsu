# Where single arrivals wait on the Xeon

The [attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record) miss is real under its rule. It is not a general x86-64 or Intel result. The [immediate-call pilot](task-core-swap-checks.md#counts-and-immediate-wake-pilot-after-attempt-1) did not establish a repair: the right tail survived in the [next pilot](task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base).

## Archived windows

`gh run download` runs 53153147703, 53182263562 and 53197879529 to separate directories. Read `environment.txt` and `placement.json` beside `any.csv` (scenario, runtime) or `samples.csv` (cell, arm, tool `timing` only). Select `single-5000-64`, two workers, 64-byte echo, stable 1.101.0. The client rotates sockets every 200 µs, not a closed loop: a late reply can overlap another request. Take each metric's median over ten rounds (five in each pilot), not the percentile of pooled replies. The table uses µs. P is present, T Tokio, C the tested core. Last column counts rounds with C p99 above 1.10 P in that round, **not** the gate.

| Run, host | Model | P / T p99 | C p50 / p90 / p99 / p99.9 | C/P p99 | Rounds |
| --- | --- | ---: | ---: | ---: | ---: |
| Attempt 1, 1 | Xeon 6975P-C | 32.25 / 34.85 | 24.35 / 26.60 / 49.80 / 274.45 | 1.544 | 8 |
| 2 | EPYC 7763 | 495.10 / 513.55 | 24.95 / 32.30 / 448.50 / 4206.60 | 0.906 | 4 |
| 3 | EPYC 9V45 | 21.85 / 22.85 | 16.20 / 17.60 / 21.95 / 230.90 | 1.005 | 3 |
| 4 | Xeon 6975P-C | 31.75 / 39.80 | 24.45 / 26.80 / 163.35 / 277.50 | 5.145 | 9 |
| 5 | Xeon 6975P-C | 30.40 / 103.05 | 24.35 / 26.80 / 159.25 / 285.70 | 5.238 | 10 |
| 6 | EPYC 9V74 | 26.65 / 25.65 | 19.40 / 21.30 / 27.05 / 40.45 | 1.015 | 3 |
| 7 | EPYC 9V45 | 29.80 / 50.65 | 16.60 / 18.10 / 76.30 / 297.95 | 2.560 | 7 |
| 8 | EPYC 9V74 | 27.50 / 27.40 | 19.75 / 21.70 / 28.10 / 43.10 | 1.022 | 4 |
| 9 | Xeon 6975P-C | 31.20 / 35.30 | 24.80 / 26.90 / 161.80 / 275.50 | 5.186 | 10 |
| 10 | Xeon Platinum 8370C | 25.35 / 26.00 | 18.00 / 20.70 / 25.55 / 40.45 | 1.008 | 1 |
| Immediate pilot, 1 | Xeon 6975P-C | 32.20 / 29.80 | 23.90 / 24.90 / 32.60 / 271.40 | 1.012 | 3 |
| Base pilot, 1 | Xeon 6975P-C | 32.30 / 42.40 | 24.50 / 27.10 / 149.00 / 283.60 | 4.613 | 5 |

All 16 x64 jobs report full virtualization, four logical CPUs, two cores, two threads per core. Both workers share the **same guest core** by affinity, not a fixed logical CPU each. On 6975P-C, KVM, server 0,2 and client 1,3; elsewhere Microsoft, server 0,1 and client 2,3. See [CPU selection](../perf/defaults.py). No proof of physical host placement or exclusivity. In both pilots hosts 2/3 were 9V74/7763; immediate ratios 0.993/0.987 and base 0.895/1.042.

On the four 6975P-C jobs of attempt 1, p99 exceeded 100 µs in 29/40 C rounds, 9/40 T and 0/40 P. Seven of those nine T rounds also had a slow C. Yet P p99.9 was 172–180 µs and T 239–268 µs. In the base pilot C p99 ran 40.6, 39.0, 151.0, 160.3, 149.0 against P 35.5, 30.4, 32.3, 37.0, 30.1 and T 42.4, 86.3, 38.5, 32.9, 56.4. Arms rotate, not simultaneous. Neither periodicity nor the location of the delay can be read from these quantiles.

## Before tracing

[Tokio 1.55.0](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/park.rs#L132-L153) tries the shared driver on park; a loser sleeps on a condition variable. [Eager handoff before a poll](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/worker.rs#L677-L700) is unstable and not enabled here. [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/runtime/proc.go#L3747-L3798) elects one blocking poller by exchanging `lastpoll` for zero, restores it on return and can run one ready goroutine after acquiring a processor. Its monitor can poll after 10 ms without a poll. Neither requires a second thread to take the role for every singleton. Ritsu [gives the role back before callbacks](task-core-idle.md); the next idle worker can reclaim it. Do not transfer either runtime's help assumptions.

Two competing explanations, with a slow reply defined here as over 100 µs:

1. **Role or lookout delay.** After readiness there is no waiter, or the waker has to wait to publish or poll. Expect most excess in those gaps, or recurring with the 1/10 ms looks. Refute as the main cause if a waiter was already in epoll and most excess precedes its return in the kernel wake path, not in callbacks. Check lags 5 and 50 sends against neighboring lags, and actual lookout switches: a fixed 200 µs client already has both harmonics.
2. **Idle guest wake delay.** The socket wakes a sleeping waiter but its CPU is late. Expect over half the excess in the wake path, even on the same waiter. Refute if already-running workers account for most slow replies or keeping both guest CPUs runnable fails to cut the slow tail. Require a same-executable A/B spread of at least 1.9× on this host type before calling a large ratio host noise; distinguish individual rounds from ten-round medians. A repeat cannot by itself exclude a runtime interaction.

Run [single-trace](../perf/single_trace.py) on free x64, retain hosts by model only, seek at least three 6975P-C jobs. Rotate A/B labels on each identical executable through ten 10 s rounds. Keep the [original limits and validity rules](task-core-swap-checks.md#rule-of-the-free-runners), including eight common rounds, CPU 1.03 against both controls, p99 1.10 against present, and held p99 ≤3 ms. A model-selected pilot never qualifies a replacement. In separate 2 s windows compare plain, traced and `SCHED_IDLE` background work on both server CPUs (a diagnostic, never a repair). The tracer uses the other client sibling; the spinning client has its own logical CPU. Use monotonic timestamps in per-CPU BPF perf rings and buffered user marks, not syscall interception. Require the [existing join checks](../perf/quota_trace.py), no dropped records and a 1–5 ms planted compute interval between frame read and client reply. Report perturbation; only untraced numbers compare performance. Missing or distorted traces cannot clear a gate.

```sh
gh workflow run prototype.yml --ref exp/xeon-tail -f checks=false -f runner=ubuntu-24.04 \
  -f 'groups=["single-trace"]' -f 'hosts=[1,2,3,4,5,6,7,8,9,10]' \
  -f runtimes=ritsu,tokio,proto-candidate -f workers=2 -f rounds=10 -f window=10000
```
