# CPU and latency cost of the blocked-poll help promise

## Predictions fixed before dispatch

The owner is asking what regular help costs, not which design to adopt.
No acceptance threshold changes. The experiment uses the unfrozen shared
base at `f5245e3f`. The rejected one-clock arm `c039f0bf` changes the driver,
alarm enrollment and lookout source and cannot be selected from this base
by build flags; it is not a second sweep here.

- The archived 0.72 / 0.85 no-look serial-CPU ratios (x86-64 / ARM64) predict
  a larger reduction for spaced single arrivals than bursts. Under a simple
  periodic-cost model fixed 3 ms saves about two thirds of the removable
  CPU from 1 ms; 10 ms saves about nine tenths. Keep the original adaptive
  cadence as an anchor; fixed 1 ms is not its 10 ms demotion or confirmation.
- A helper that needs two observations can miss 3 ms already at 3 ms per
  look. The no-look control should expose the complete 50 ms blocked poll.
  A timestamp on poll entry may remove one sampling interval, but a
  timestamp alone cannot wake a sleeping helper after late publication.
- The same-build slope can attribute work to scheduled looks, not every
  remaining cost to moving tasks: event waits, timer service and queue
  sharing remain. A residual Xeon tail can occur before Linux makes a
  waiter runnable. Timer slack, guest idle state and actual dispatch are
  distinct; record the kernel/CPU and default slack without changing them.

Compare five free Linux hosts per architecture, ten rotated matched rounds
with the two-worker present and Tokio controls each repeated. Use one
binary per runtime/workload on each host. The disposable base adds only a
clock override: fixed 1, 3, 5, 10, 20 ms and no regular look in the window;
blocking I/O and timer coverage, immediate offers, and the nap predicate
stay. Keep load/CPU placement the same across arms. `single-1000` is 1,000
single arrivals/s, 64 reused connections and 64-byte replies. The two
5,000/s echo loads use the existing arrival shapes. HTTP/1.1 is one
reused connection, a checked 64-byte response in the protocol fixture
(not public-runtime migration evidence). The serial sleep requests 1 ms;
p99 is total time to resume, not just excess after expiry.

Require eight complete valid matched rounds on each of five hosts per
architecture and cell, or report a partial curve explicitly. Use per-host
ratios of medians paired to each control; show repeated-control spread.
Compare echo CPU to the existing 1.03 limit against both controls and held
p99 to 3 ms; lower-load, sleep and HTTP comparisons are diagnostic, not
new gates. Record held p99 and maximum for two assigned logical CPUs, one
logical CPU and half quota; verify actual throttling, retain raw blocks,
and report loss, not a censored latency. No measured curve qualifies stage 1.

## Results

[Run 53232203980](https://github.com/mkusaka/ritsu/actions/runs/53232203980)
used the harness at `9d2968cd`, the pinned base, and stable Rust 1.101.0.
All ten jobs supplied all ten rounds (8,800 records). The x86-64 EPYC 9V45
job was red: 11 burst samples failed client-lag validation, leaving two
common rounds there. The x86-64 burst slice below is **partial (4/5 hosts)**;
all other cells have five usable hosts per architecture. No held work was
lost and the half-quota probes saw throttling. Retrieve the receipts,
`samples.jsonl` and raw held blocks from that run; do not mix artifacts
from different builds.

Each entry is **x86-64 · ARM64**. Workloads report **CPU µs per operation /
p99 µs**, median of the host medians over common valid rounds. Held columns
report **worst host p99 / largest observed wait, in ms** on the held clock
(excluding observed cgroup throttle time), using the 400 blocks per host
and arm. The two-CPU case uses the assigned logical CPUs, not necessarily
two physical cores. Controls are shown separately; discussion ratios use
the median of same-host ratios to the mean of the two control medians.

| Look period (ms) / control | Single 5k | Burst 5k | Single 1k | Sleep | HTTP/1.1 | Held two CPUs | Held one CPU | Held half quota |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| native | 10.65/39.30 · 13.49/30.30 | 9.31/46.15 · 13.25/45.45 | 15.99/53.35 · 16.79/39.30 | 16.90/1022.54 · 12.33/1012.59 | 16.44/51.99 · 19.92/49.79 | 2.00/2.03 · 2.00/2.02 | 1.99/2.00 · 2.00/2.00 | 1.96/1.98 · 1.65/1.93 |
| 1 | 11.54/33.70 · 14.23/31.80 | 10.18/46.40 · 14.06/46.60 | 19.25/47.00 · 19.38/41.75 | 11.83/1022.21 · 6.91/1012.67 | 16.92/51.95 · 20.56/50.31 | 2.01/2.09 · 2.00/2.03 | 1.99/2.00 · 1.99/2.00 | 1.92/2.04 · 1.92/1.95 |
| 3 | 11.08/41.60 · 13.68/30.85 | 9.32/45.92 · 13.43/45.95 | 17.21/45.95 · 17.89/40.10 | 15.85/1022.19 · 10.97/1012.80 | 16.58/51.72 · 19.96/49.97 | 6.01/6.13 · 6.02/6.11 | 5.99/6.03 · 5.98/6.02 | 5.99/51.98 · 5.98/50.71 |
| 5 | 10.90/39.60 · 13.85/29.95 | 9.20/46.08 · 13.22/46.10 | 16.36/51.55 · 17.30/40.30 | 16.50/1022.09 · 11.91/1012.94 | 16.46/51.75 · 20.13/50.45 | 10.02/10.06 · 10.03/10.13 | 10.00/10.09 · 10.01/10.04 | 10.00/53.88 · 10.00/51.48 |
| 10 | 10.81/40.60 · 13.62/29.95 | 8.98/45.52 · 13.13/46.20 | 15.82/50.95 · 17.13/39.65 | 16.81/1022.07 · 12.62/1012.88 | 16.47/52.17 · 19.96/49.65 | 20.06/20.10 · 20.08/20.15 | 20.04/20.06 · 20.04/20.09 | 50.02/61.27 · 19.31/19.35 |
| 20 | 10.22/39.15 · 13.67/30.30 | 9.12/46.90 · 12.97/45.85 | 15.98/52.10 · 17.08/39.05 | 17.42/1021.96 · 12.83/1012.93 | 16.41/52.29 · 19.57/48.39 | 40.07/40.15 · 40.11/40.19 | 40.02/40.09 · 40.12/40.18 | 52.25/65.27 · 39.16/39.76 |
| off | 10.09/39.80 · 13.63/29.50 | 9.05/45.62 · 12.78/45.20 | 15.02/52.85 · 16.45/40.10 | 17.99/1021.91 · 12.96/1012.67 | 16.46/51.08 · 20.00/48.23 | 100.18/100.62 · 103.22/107.70 | 100.17/102.66 · 100.12/102.75 | 196.94/196.95 · 196.76/196.76 |
| ritsu | 10.46/31.75 · 13.83/30.40 | 9.71/43.45 · 11.34/42.65 | 16.96/50.60 · 17.33/40.70 | 6.97/1022.43 · 3.85/1011.80 | 17.32/52.05 · 21.41/49.76 | 100.14/100.25 · 100.18/100.23 | 100.13/100.13 · 100.11/100.55 | 193.88/196.92 · 193.51/193.52 |
| ritsu@again | 10.47/30.20 · 13.65/30.45 | 9.53/42.60 · 11.58/42.75 | 16.75/54.30 · 17.21/40.30 | 6.94/1022.04 · 4.08/1012.31 | 17.45/51.44 · 22.85/50.56 | 100.14/100.84 · 100.15/100.22 | 100.12/100.14 · 100.11/100.11 | 193.88/195.85 · 193.51/193.53 |
| tokio | 9.88/33.70 · 13.26/29.10 | 8.98/50.25 · 12.13/48.80 | 15.52/51.45 · 16.05/38.80 | 8.50/2137.45 · 4.67/2111.47 | 20.42/52.53 · 24.64/48.78 | 50.10/52.47 · 50.18/51.70 | 50.35/52.89 · 50.09/50.88 | 102.11/102.79 · 99.92/102.58 |
| tokio@again | 10.16/36.70 · 13.25/29.30 | 9.05/52.05 · 12.16/47.85 | 15.45/51.85 · 16.44/40.20 | 8.66/2138.32 · 4.84/2111.49 | 20.35/52.33 · 24.90/50.31 | 50.10/50.56 · 50.12/51.03 | 50.19/53.07 · 50.09/51.00 | 102.03/102.15 · 99.94/102.57 |

**What the clock buys.** On x86-64 at 5k singles, fixed 1 ms is
1.068× present and 1.133× Tokio. The excess over present disappears at
3 ms; the excess over Tokio falls to 1.049× at 3, 1.026× at 5 and
0.990× at 20. At 1k singles the excess over present is gone at 5 ms;
Tokio parity first occurs with looks off (0.971× x86-64, 0.998× ARM64).
The archived 0.72 / 0.85 serial ratios do not carry over: off/native
on the 5k singles is 0.953 / 1.006, and on 1k singles 0.971 / 0.979.
HTTP CPU remains below both controls in these paired medians. Sleep
moves in the opposite direction: fixed 1 ms is cheapest, and with the
looks off sleep still costs 2.587 / 3.264× present and 2.125 / 2.815×
Tokio. No-look ARM64 burst remains 1.116× present and 1.049× Tokio.
That residual does not come from periodic help; it includes sharing and
unchanged event/timer paths, not a pure measurement of queue transfers.

**No tested period buys both.** Native and fixed 1 ms kept every host's
held p99 below 3 ms; fixed 3 ms already takes about 6 ms. At 1 ms ARM64
burst CPU is 1.221× present and 1.137× Tokio; even the no-look floor misses
1.03 against both. A poll stamp and a sticky offer when movable work
appears could remove one observation: it would need to wake a helper
before 3 ms even after late publication, with room for dispatch and quota.
This sweep neither measured its held time nor shows that it can overcome
the no-look CPU floor. Do not adopt a delay or change the promise.

**What the host can explain.** The near-2× held slope on both architectures
with two and one CPUs is consistent with two observations, not with the
50 µs default timer slack alone. Under half quota, long maxima include
outliers near the 50 ms blocked turn and persist on the held clock.
Single-arrival p99 is noisier: the same Tokio binary differed by up to
1.68× on x86-64 and 1.63× on ARM64 at 5k; present differed by 1.15× and
1.10×. Both Xeon 6975P-C guests expose idle-state names, but exposure is
not residency. The earlier [wake trace](single-tail.md) places much of
that Xeon delay before the waiter is runnable. This sweep did not vary
slack, collect idle residency, or isolate a kernel or hypervisor cause.
The [serial-sleep follow-up](serial-sleep-cost.md) separates timer roles,
CPU and the value of later resumption from the help curve.
