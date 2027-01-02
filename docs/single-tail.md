# Where single arrivals wait on the Xeon

**Keep the shared core unchanged and the miss open.** On three Xeon 6975P-C guests the main delay was between Linux starting to wake the epoll waiter and reporting it runnable. The same binary against itself varied by 4.72× in one round and 3.46× over ten. But the present core with two alternating workers was consistently less exposed. This is a host wake cost with a workload interaction, not permission to discard a host.

The [attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record) miss is real under its rule. It is not a general x86-64 or Intel result. The [immediate-call pilot](https://github.com/mkusaka/ritsu/blob/8e048a96/docs/task-core-swap-checks.md#counts-and-immediate-wake-pilot-after-attempt-1) did not establish a repair: the right tail survived in the [next pilot](https://github.com/mkusaka/ritsu/blob/8e048a96/docs/task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base).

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

Run [single-trace](https://github.com/mkusaka/ritsu/blob/8e048a96/perf/single_trace.py) on free x64, retain hosts by model only, seek at least three 6975P-C jobs. Rotate A/B labels on each identical executable through ten 10 s rounds. Keep the [original limits and validity rules](https://github.com/mkusaka/ritsu/blob/8e048a96/docs/task-core-swap-checks.md#rule-of-the-free-runners), including eight common rounds, CPU 1.03 against both controls, p99 1.10 against present, and held p99 ≤3 ms. A model-selected pilot never qualifies a replacement. In separate 2 s windows compare plain, traced and `SCHED_IDLE` background work on both server CPUs (a diagnostic, never a repair). The tracer uses the other client sibling; the spinning client has its own logical CPU. Use monotonic timestamps in per-CPU BPF perf rings and buffered user marks, not syscall interception. Require the [existing join checks](https://github.com/mkusaka/ritsu/blob/8e048a96/perf/quota_trace.py), no dropped records and a 1–5 ms planted compute interval between frame read and client reply. Report perturbation; only untraced numbers compare performance. Missing or distorted traces cannot clear a gate.

```sh
gh workflow run prototype.yml --ref exp/xeon-tail -f checks=false -f runner=ubuntu-24.04 \
  -f 'groups=["single-trace"]' -f 'hosts=[1,2,3,4,5,6,7,8,9,10]' \
  -f runtimes=ritsu,tokio,proto-candidate -f workers=2 -f rounds=10 -f window=10000
```

## Same executable, different window

[Run 53204926666](https://github.com/mkusaka/ritsu/actions/runs/53204926666), `f362ec02`, stable 1.101.0. Jobs 4–6 matched; seven others kept receipts only. All three report KVM, server siblings 0,2 and client 1,3. The numbers below use only `samples.jsonl` A and B, ten valid rounds per label. No rebuild, flag, worker or affinity difference between labels. Each row shows medians of p99 in µs; CPU ratios compare the corresponding labels, present then Tokio.

| Job | P A/B | T A/B | C A/B | C CPU/P A/B | C CPU/T A/B | Held p99, ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 30.85/29.55 | 30.35/30.20 | 45.15/33.00 | .999/1.005 | 1.024/1.050 | 1.976 |
| 5 | 32.40/31.10 | 38.50/39.80 | 41.60/143.90 | .989/1.003 | 1.035/1.028 | 1.992 |
| 6 | 32.55/32.00 | 38.95/60.50 | 146.90/137.20 | 1.011/.977 | 1.036/1.025 | 1.982 |

Larger divided by smaller in each pair exceeded 1.9 in 11/30 C rounds, 6/30 T and 0/30 P. Job 5 round 2 gave 38.5 and 181.8 for C, while the p99.9 medians across that job were 262.4 and 277.5. The largest ten-round A/B spread for P was only 1.044. All six C medians missed 1.10 P; CPU against T also missed in three of six comparisons. The one-CPU held probe lost 0/600 tasks. No new half-quota claim.

## Where the time went

One example from job 5, `proto-candidate-0/requests.csv`, sequence 34359738422. Times in µs relative to the client's estimated send (completion stamp minus measured duration). TID 7112 handled the preceding exchange, entered epoll at −168.58 and switched to idle on CPU 2 at −167.72. `sock_def_readable` at +2.56, `sched_waking` +3.78, **`sched_wakeup` +153.54**, switch from idle +159.42, epoll exit +162.72, user waker +166.19, read poll +168.50, frame read +173.13, reply seen +191.77. Last lookout switch-in was 4.21 ms before send. The 149.76 µs gap is **before** runnable-to-running time, not that time and not time on a Ritsu queue.

Across nine trace windows per arm, count a complete chain only with a nonempty `waking` and `enter <= ready` in `requests.csv`. These rows have an ordered wake, switch-in and epoll return on the waker. Do not impute missing events. For slow and other replies separately average `runnable − waking` on those rows. Check `kernel.txt` for the previous `S` switch on the CPU of `running`.

| Arm | Joined / 90,000 | Over 100 µs | Complete slow chains | Wake path > half the reply | Wake path mean, slow / other µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Present | 89,969 | 227 | 222 | 202 | 143.42 / 10.68 |
| Tokio | 89,997 | 2,120 | 1,933 | 1,912 | 159.99 / 10.74 |
| Shared | 89,997 | 1,721 | 1,570 | 1,552 | 159.16 / 9.51 |

For all 1,570 complete slow C chains, epoll entry preceded send and the waker polled its own task. In 1,563 the eventual CPU was in the guest idle task from before `sched_waking` to switch-in. That is also true for 87,568/87,692 other complete chains: idle alone is not sufficient. No guest trace identifies physical CPU sleep, an interrupt delay or time taken away by the hypervisor. In `plant/requests.csv` each job captured 36 planted waits (1.117–4.879 ms) within read-to-reply. No lost ring records reported.

**Not the 1 or 10 ms look.** Index by `(seq >> 32) + 64 × ((seq & 0xffffffff) − 1)` within a window. Given a slow reply, the next was slow 30.1% of the time. At offsets 4/5/6 the fractions were 22.9/19.1/12.1%, at 49/50/51 they were 11.5/10.8/10.9%, counting only joined pairs. Clusters, no peak at 5 or 50. The lookout (`ritsu-proto-loo` in `before-threads.json`) switched in between readiness and completion for 2/1,721 slow C replies, against 440/88,276 others. This and the already waiting worker contradict explanation 1 as the main cause.

**Perturbation.** Paired with `short`, the rings, user marks and counters added a median 4.60 CPU µs/reply and 4.2 µs to C p50. Only four C traces had p99 within 15% of plain (4:1, 4:2, 5:0, 5:2; job:round), one T and no P. In those four C traces alone 550/609 slow replies still spent over half their time between the two kernel wake marks. Do not compare traced frequencies as performance. The `awake` prediction of explanation 2 **failed**: keeping both siblings runnable with idle-priority loops raised C p99 to 821–961 µs and hurt both controls. The loops compete for the same CPUs. This is not evidence for a particular sleep state or a reason to spin.

## Change the waiter, not the binary

In the traces P alternated waiters (same as previous in only 31/89,733 complete non-slow chains), while C reused one in 87,617/87,692 and T in 87,089/87,162. Median time from epoll entry to readiness was 375 vs 176 vs 175 µs respectively. The [present server](../perf/baseline/src/bin/server.rs) assigns connections cyclically. Before a second run we predicted that removing alternation with `ritsu@w1` would raise p99 above 1.9× P on at least one matching host. If handoff between workers were necessary, `proto-candidate@w1` should instead clear the tail. `@c1` tests two workers on just one logical CPU; `@w2` repeats C unchanged.

[Run 53209667828](https://github.com/mkusaka/ritsu/actions/runs/53209667828), same commit and dispatch as above except `groups=["any"]`, `only=single-5000-64`, `runtimes=ritsu,tokio,proto-candidate,ritsu@w1,proto-candidate@w1,ritsu@c1,proto-candidate@c1,proto-candidate@w2`. All 800 rounds valid. Ten-round p99 medians in µs on the two matching hosts:

| Job | P / T / C | One worker P / C | One CPU P / C | C repeat |
| --- | ---: | ---: | ---: | ---: |
| 5 | 31.85 / 39.95 / 94.70 | 253.95 / 245.25 | 31.75 / 31.75 | 68.85 |
| 6 | 30.85 / 33.15 / 73.45 | 251.40 / 216.10 | 28.35 / 28.75 | 65.45 |

The present binary reproduced the cliff, and no second worker was necessary. Worker count also changes scheduling and placement; it does not isolate the precise Linux mechanism. On a 6973P-C (job 3) P also went from 51.95 to 314.65 µs with one worker; on the other seven nonmatching hosts the ratio was 0.90–1.06. Restricting affinity is **not** a repair: C CPU went from 10.64 to 12.32 and 10.16 to 11.64 µs/reply and it sacrifices parallel capacity. No scheduler change, no new runtime setting.

**Measurement rule.** Keep attempt 1 a miss and retain all hosts, the original ten-round host medians, 1.10 p99, 1.03 CPU and 3 ms held limits. The second run's all-host medians C/P p99 1.009, CPU/P .951 and CPU/T 1.007 are diagnostic, not a retry verdict. For a future screen publish model, guest topology, absolute tails, paired same-binary controls and ranges alongside the existing verdict. Predeclare a matched-host repeat if the duplicate itself crosses the limit; treat attribution as unresolved, never subtract the spread, remove a model or replace a failed score. The host wake interval is real client latency. Why alternating waiters avoid it more often remains open.
