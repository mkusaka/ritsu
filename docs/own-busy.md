# When the worker responsible for a socket is busy

**Do not switch queues or pay for a larger run.** Even an idle peer that
handles every delayed socket for free leaves the series above 2×. The probe
waits for a newly spawned child, not a socket. In **47/48** paired rounds
on each of the joined and shared adaptive arms, even the **median** child
wait exceeded twice lazy's p99. Change how a waiting child gets help before
trying another I/O policy. No runtime or API change follows from this replay.

## Decision rules before replay

Use the [joined screen](shard-lookout.md#screen-fixed-before-timing-on-x64-and-arm64)
unchanged. Pair by host and round, never pool hosts. Predict busy p99/adaptive,
series p99/lazy and mixed CPU/adaptive separately. For a diagnostic fit require
relative error ≤10% on each architecture median and ≤20% on each held-out
host, with the busy architecture split intact. Check ratios before using the
model for alternatives. This is not the adoption rule: require ≤1.03, ≤2.00
on every service host and ≤1.03 respectively, and keep the other traffic,
first-help, attribution, idle, native service and depth gates. Do not promote a
point prediction inside the model error or use rejected depth pairs to claim
no loss. Keep shared adaptive and unchanged joined as controls. No local timing.

## Fit before comparing policies

`C` = `proto-lazy-shards` (100-look hold), `A` = `proto-lazy-adaptive`
(shared, eight), `L` = `proto-lazy` (worker patrol). The two Actions runs
at `774c1042` used stable 1.101.0, two workers, separate clients, eight
rotating rounds per host, 500 ms warmup and 10 s paced windows. See the
[readout](screen-reading.md#joined-queues-exclusions-and-tails) for p99.9,
exclusions and non-target cells. Reproduce with Python 3.11+:

```sh
gh run download 52845460970 -D x64
gh run download 52845447895 -D arm64
python3 -B perf/own_busy.py x64 arm64
# Separate counts jobs, BOTH ubuntu-24.04 x64, not the timing hosts.
for job in 163589538534 163589492801; do
  gh api "repos/mkusaka/ritsu/actions/jobs/$job/logs" --allow-escape-sequences |
    LC_ALL=C grep -Eo '[|] (busy-worker|blocked-worker) [|] proto-lazy-(adaptive|shards) [|] [0-9, a-z_.|]+'
done
```

[Replay](../perf/own_busy.py), prediction → observed, median of paired
ratios. Each prediction uses controls from that host, **not** its target
joined metric. Its traffic anchors are medians from the other hosts of the
same architecture, excluding duplicate CPU drift (ARM64 even host 3 and
single-64 host 2). Thus sometimes just one anchor remains. This is a
retrospective check on aggregates, not a blind trial or per-request trace.

| Host | Busy p99 C/A | Series p99 C/L | Mixed CPU C/A |
| --- | ---: | ---: | ---: |
| x64 1 | 1.887 → 1.873 | 2.057 → 2.087 | 1.152 → 1.178 |
| x64 2 | 1.885 → 1.870 | 2.074 → 2.042 | 1.173 → 1.113 |
| x64 3 | 2.141 → 2.236 | 2.076 → 2.051 | 1.143 → 1.140 |
| ARM64 1 | 0.857 → 0.942 | 2.094 → 2.215 | 1.104 → 1.090 |
| ARM64 2 | 0.865 → 0.950 | 2.085 → 2.149 | 1.110 → 1.063 |
| ARM64 3 | 1.020 → 1.035 | 2.092 → 2.216 | 1.096 → 1.095 |

Worst relative error 9.1% or less, including architecture medians. The
ARM busy prediction is low; do not use it to judge a 3% change.

### Busy: readiness is not a runnable

[Server](../perf/baseline/src/bin/server.rs), [client](../perf/src/bin/defaults_client.rs),
[registration and work loop](../crates/ritsu-core-proto/src/runtime.rs).
The listener and 64 streams register in rotation **before** the noise task
starts. At 5,000/s the next echo generally needs a read edge, not a new
accept. Write readiness would have the same owner. Stealing the future
does not move its registration. Half the streams meet the worker spinning
100 µs then yielding. The 50 µs or 64-turn check runs **between** polls:
that worker fetches after the slice, then publishes work the peer can steal.
The other half can wake a waiting owner directly. In A a sleeper can hold
the shared role while the computing worker fails a nonblocking role claim.
Lazy release does not immediately ring a successor; another search, or the
lookout's `attend` at a mixed sample, can cover a vacant role. C has no
such handover. A 1 ms confirmation cannot normally catch a 100 µs turn.

[Counts 1](https://github.com/mkusaka/ritsu/actions/runs/52845460970/job/163589538534)
/ [2](https://github.com/mkusaka/ritsu/actions/runs/52845447895/job/163589492801),
per reply in separate instrumented windows: C moves 0.499/0.499 tasks,
fetches 2.599/2.527 times (1.881/1.900 empty), gets **zero** lookout
events and finds, and retries 0.036/0.036 times. A misses the role
1.864/1.909 times, moves 0.075/0.085 tasks. Neither reports a material
handover rate (≤0.0002). These are not ARM busy counters. The host-1
`shard-counts.md` files are singles only: C does about 0.02 lookout
looks/reply and zero finds on both architectures.

For exposed fraction `f`, model a uniform residual to the next yield,
zero elsewhere: `W99 = 100 × max(0, 1 − .01/f)` µs (zero at f=0).
At f=½ the mean addition is 25 µs (observed paired mean delta 16–25 x64,
15–18 ARM64). Estimate p99 as the larger of the ordinary C `even-paced`
tail and a delayed burst (`A busy p90 + W99`). This two-path approximation
uses p90 as a busy burst service allowance, not an identity for sums of
percentiles. It ignores correlations and overlap with client work.

[CPU placement](../perf/defaults.py) keeps siblings together where present.
The x64 environments have two threads per core, ARM64 one. On x64 both
server workers share execution resources; one spinning sibling still
leaves a very short shared wait/wake path. A busy p99 is only **65–75 µs**,
so 98 µs of owner delay dominates (C **137–146 µs**). ARM64 uses separate
cores and already has a **277–338 µs** shared tail (C **283–300 µs**).
The slice still shows up in ARM64 p90, about **166–178 → 193–197 µs**.
The client's millisecond sleeps cluster sends: C busy `near` medians are
0.65–0.66 vs 0.34–0.37 within 25 µs. A faster, tighter x64 burst makes
the slice visible against a smaller denominator. This explains the split
without assuming an x64-only delay. SMT, client spacing, wake latency and
processor family covary. A same-machine sibling vs separate-core repeat
with independent client cores is needed to isolate SMT.

### Series: the two-sample path alone exceeds the budget

[Probe](../perf/baseline/src/bin/probe.rs): after 50 ms quiet and one
discarded rescue, eight children follow 0–6 ms gaps (zero yields), 500
measured starts per round. The parent spawns one child **inside** its turn
and blocks on a channel. [A lone local insertion](../crates/ritsu-core-proto/src/marks.rs)
is not a spare pile. L's idle patrol can steal on its next look. In A and C
[the lookout](../crates/ritsu-core-proto/src/runtime/lookout.rs) observes a
new turn or a rearm baseline, needs another unchanged sample, then offers
the singleton, calls a sleeper and the thief rechecks under lock. The timer
can end the gap; it does not deliver that child. Attribution is 100% calls
for A/C and 100% patrols for L in the separate probes. Both holds normally
span these short gaps; extending a hold does not shorten a tick.

Estimate two fast periods with overshoot using twice L's isolated patrol
p99, plus one short handoff allowance proxied by L's series median
(67–71 µs x64, 105–108 ARM64). This is a scale estimate, not separately
measured wake cost. The 10 ms slow phase plus one confirmation instead
fits C first p99 **11.11–11.19 ms** (limit 12). The model understates
ARM64 series jitter. On the [later ARM64 screen](screen-reading.md#echo-cuts-a-failed-job-is-not-a-blanket-exclusion)
the same formula gives 2.077/2.074/2.080 vs 2.045/2.057/2.119; all
24 joined medians still exceed the limit, despite the echo cuts.

**Conditional lower bound, not a scheduler theorem.** At fixed child
service, p99 ≥ p50. C's median paired `p50 − 2 × L p99` is **27/30.5/37 µs**
x64 and **48.5/44.5/49 µs** ARM64. Even clamping every slower observation
to the median fails every host. In each of the 47 violating rounds at least
246 of 500 waits must move to or below the limit (zero-based indices
250 through 495). Median paired p99 reductions needed are **92.5/44.5/54**
and **235.5/162.5/235 µs** respectively. This is not a universal wall-time
floor: an earlier offer or different confirmation schedule could change it.
For example, buying 236 µs across two full ticks would take about 882 µs
per tick at unchanged overhead, raising nominal hot looks/s from 1,000 to
1,134. That trades against mixed CPU and changes hold aging. Test an earlier
singleton signal separately; also count false calls on short polls.

### Mixed: rescue becomes ordinary delivery

The server alternates 50 ms thread sleep and 50 ms async timer. Expect
½ of sockets × ½ of time = **0.25** exposed (ignoring setup and poll overhead). Unlike a computing owner,
the stopped turn matches repeatedly. [Driver rescue](../crates/ritsu-core-proto/src/driver.rs)
fetches without blocking and detaches live wakers under the gate, then
calls them outside it. External wakes distribute to worker queues; a tell
can ring a sleeper or offer a busy peer's work. Finds refresh 100 fast looks,
long enough to cross the next 50 ms gap while traffic keeps the clock active.
The first cold rescue may need 10+1 ms, subsequent reads on the unchanged
turn just the next fast sample. In A the free worker can handle both halves
but a vacant role can wait for `attend`. Mixed p99 is **better** for C
(1.08–1.25 vs 5.22–5.75 ms); that is not series help. Do not infer
parity with L: mixed p99 C/L is 17.89–19.49 x64 and 2.40–3.91 ARM64.
Both mixed and busy C/A rate ratios round to 1.000; busy CPU C/A is
0.998–1.004, dominated by the spin itself (one CPU / 5,000 replies/s).

The two counts jobs show C lookout events **0.2463/0.2466**, finds
**0.0921/0.0912**, task wakes **0.0914/0.0909** per reply; all zero for A.
At 5,000/s that is about 460 finds/s, 2.7 events per find. C looks
0.1887/0.1878 vs A 0.0199/0.0200; system calls 4.200/4.038 vs 3.790/3.543.
Use one isolated A `single-5000-64` CPU bill per extra look as a proxy for
**all** added sampling, dispatch and wake work, not the cost of a syscall.
Predict `1 + Δlooks × proxy / A mixed CPU`. Transfer the second x64 count
rate to ARM64 explicitly; a native count could refute it. C must save
**0.98–1.84 µs/reply x64, 1.17–2.62 ARM64** to reach 1.03. The counters
support rescue work, not a unique decomposition of its CPU cost.

## What would the smallest change buy?

Architecture medians below are **busy / series / mixed** ratios, in that
order. Grant proportional CPU credit for avoided rescues, no new overhead,
and A traffic for perfect coverage. This favors the alternatives: even a
few remaining finds can keep the clock hot. No socket-only change advances
a child's offer in this replay.

| Policy | x64 | ARM64 | Counterexample or cost |
| --- | --- | --- | --- |
| Place new connections on an idle worker | 1.887 / 2.074 / 1.152 | 0.865 / 2.092 / 1.104 | Noise starts **after** setup. Idle hints cannot predict the future owner; clustering can put all sockets on the next stopped worker. |
| Lend before 90% of long polls | 1.648 / 2.074 / 1.015 | 0.865 / 2.092 / 1.010 | Even 5% exposed gives 80 µs residual. A poll has no advance duration. Lending before every spin means roughly 10,000 transitions/s, plus recall, and must cover panic and shutdown. |
| One idle parent waiter, or perfect lending | 1 / 2.074 / 1 | 1 / 2.092 / 1 | An oracle still misses series. Nested epoll indicates a ready child, not ownership of its batch, deadline or park ring. |
| Shared A through four workers, then C | 1 / 2.050 / 1 | 1 / 2.208 / 1 | Actual two-worker control. A misses series on every host. Above four this leaves C unchanged. |

The startup choice is the smallest structurally: no new knob, wait path or
clock. It is also the easiest to refute. At 166/250 the common round counts
are 0/0/0 at both on x64 and 2/0/2 and 4/7/2 on ARM64; the seven-pair
duplicate fails. On the lone qualified ARM64 host at 250, switching to A
costs **+48.4% p99, +5.9% CPU and −5.5% rate** vs C. Even against Tokio
alone, A CPU/p99/rate is 1.043/1.198/0.959 there. Unfiltered A/C p99
is 1.41–1.68 across both depths, diagnostic only. No architecture qualifies;
neither unchanged depth cost nor paid-worker parity is established.

### Attempts to break the parent idea

* With one busy worker and uniform ownership at **8/12/32** workers the
  model still adds **92/88/68 µs** at p99; one half-time block exposes
  **6.25/4.17/1.56%**. With everyone busy there is no parent waiter.
  Scanning all turns costs 8/12/32 thousand reads/s at 1 ms, before any
  shard fetch. If all stop, retain independent socket/timer rescue; a
  delivered wake is not a poll. On one CPU there is no parallel service;
  with one worker blocked even a published movable child has no thief.
* At the [busy replay](shard-lookout.md#historical-fit-and-transfer) budget
  of 4.29 CPU µs/reply and 11 edges/fetch, a single serialized section
  per batch must take **less than 5.90/3.93/1.47 µs** respectively to keep
  up (`11 × 4.29 / N`). This is capacity arithmetic, not lock timing. One
  hot shard defeats balanced queues. With one busy owner and every idle
  worker watching the same readiness, up to **6/10/30** extra waiters can
  compete. [Linux v6.12](https://github.com/torvalds/linux/blob/v6.12/fs/eventpoll.c#L2292-L2301)
  rejects `EPOLLEXCLUSIVE` on an epoll target. Electing one parent avoids
  that herd but requires reliable successor wakeup and draining stale hints.
* Keep [split wait and lookout obligations](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue):
  publish sleep, recheck work/token, preserve the addressed ring through
  return, leave the gate before callbacks. No fast refresh for mere retries,
  no settled-idle polling, and no gap in timer/stop coverage. Placement at
  registration or a one-time selector changes neither protocol. A borrower
  or parent would need exclusive delivery vs park, removal and retirement,
  including ring routing and minimum deadlines, plus a non-Linux path.
  The shared proof does not prove the joined branches. No proof or native
  service result is inferred here.

### Which designs transfer?

[Tokio](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/park.rs#L132-L156)
tries one driver lock; other workers can park on condition variables.
[Go 1.24](https://github.com/golang/go/blob/go1.24.0/src/runtime/netpoll_epoll.go#L16-L59)
uses shared epoll and [opportunistic netpoll plus sysmon](busy-tail.md#how-other-systems-limit-the-interruption).
These separate polling from a particular connection owner, not a guarantee
of help for a blocked Rust poll. [Seastar](https://github.com/scylladb/seastar/blob/b17bdd5c0e7f9be0915478e68e3033b2790387c2/src/core/reactor.cc#L2803-L2836)
uses per-core reactors and cooperative task quotas. Netty 4.1.118 binds a
[channel to a loop](https://github.com/netty/netty/blob/netty-4.1.118.Final/transport/src/main/java/io/netty/channel/AbstractChannel.java#L476)
and [budgets tasks against I/O](https://github.com/netty/netty/blob/netty-4.1.118.Final/transport/src/main/java/io/netty/channel/nio/NioEventLoop.java#L548-L570).
[Glommio](https://github.com/DataDog/glommio/blob/8434815962ce0bc161ace1967137213dc2334e4b/glommio/src/executor/mod.rs#L1197)
uses a local reactor; [tokio-uring 0.5](https://github.com/tokio-rs/tokio-uring/blob/v0.5.0/src/lib.rs#L34-L46)
scales by current-thread runtimes with owned buffers through completion.
Locality assumes short turns or explicit offload. Moving a runnable alone
neither drains an owner queue nor transfers completion and buffer rights.
