# Protocol control headroom on free Linux runners

Board ID: `protocol-control-headroom`.

## Plan

- **Hypothesis:** isolating client workers and the pacing clock will make some of the [39 open protocol cells](../task-core-swap-checks.md#controls-only-protocol-calibration) reusable without rebuilding the replacement. Most closed cells may still lack physical client cores on free runners.
- **Difference:** the earlier two-client and one-worker ARM64 scouts did not clear the required width. Retain one x64 or two ARM64 server workers and 16 lanes. Split closed clients across up to four or eight disjoint physical cores respectively; use distinct physical I/O and pacing cores for paced cells with the existing 175 µs lead. If the runner is narrower, report the closed sample as a scout, not a wide-placement pass. A missing dedicated pacer or missing original server width makes the cell unfit; no shared-core substitute.
- **Limits:** run ten rotated two-second samples with present, a fresh process of the same present binary, and Tokio. On every expected host keep at least eight common valid rounds: exact checked replies/connections, no wire or process error, busiest client core at most 90%, paced p99 launch lag at most 100 µs, and present/Tokio interquartile spread at most 10% of their medians for judged metrics. Present's repeat must stay within 0.90–1.10×. Planted +15% CPU/p99 and −15% checked rates must be rejected. Missing artifacts, escaped plants and the wrong topology leave the cell open; never pool narrower widths or treat a scout as replacement evidence.
- **Invariant and breaking schedule:** stop accepting at the same request/connection totals across arms, even with clients closing concurrently. A full client or late pickup must void a round, not count as a runtime loss. The untimed H1 smoke is the cheapest plumbing refuter; it cannot clear a timed cell.

## Do

Use the morning-base plumbing branch without any replacement code. Rust 1.101.0 on x64, 1.100.0 plus an executed atomic receipt on ARM64. Three independent free GitHub-hosted VMs per architecture run the closed and paced sets in one reservation; one additional VM per architecture repeats the paced set (eight jobs). The local `--controls --smoke --only h1/64/closed` checked four replies per process, 12 total, before hosted timing. Both Rust fixture tests passed, including the HTTP/2 close barrier. Compare closed and paced receipts separately with `perf/protocol_controls.py --revision SHA --arch ARCH --calibration-load LOAD ARTIFACTS`.

```sh
gh workflow run prototype.yml --ref chore/qualification-main -f protocol_work=calibrate -f 'groups=[]' -f checks=false -f rounds=10 -f arm_mode=qualifying
```

Hosted sweep: [53340383167](https://github.com/mkusaka/ritsu/actions/runs/53340383167),
checkout `cc7f1631`, dispatched once. The artifacts record the full checkout
and both compiler and runner receipts. All eight jobs finished successfully
in 15m32s including the queue; a green job is not a usable cell.

## Check

The preregistered judge finds **1 usable, 38 unfit, 0 undecided**. Each x64
host exposed two physical cores: one for the server, one for the client, so
all eight paced cells stopped before timing. ARM64 provided two server and
two client cores; the latter suffice for separate I/O and pacing but not
for the eight-core closed placement. Closed results below are scouts.

**Occupancy** is the median / maximum of the busiest client core across all
recorded arms and rounds. CPU time is bracketed by process barriers, so
ratios may round slightly above 100%. **Repeat** is the largest absolute
host-median shift of the present duplicate versus present for CPU/reply,
p99 and checked rates respectively. It uses common valid rounds for the
usable cell and all completed rounds for the closed scouts. **MDL** is the
loss detectable in 90% of modeled screens, not a changed limit. A dash on
an unfit cell means no qualifying measurement or power estimate.

| Architecture | Protocol / payload / load | Verdict | Occupancy median/max (%) | Repeat max CPU / p99 / rates (%) | MDL | Needs |
| --- | --- | --- | ---: | ---: | --- | --- |
| x86_64 | h1/64/closed | Unfit | 99.8/100.1 | 0.8 / 2.4 / 0.8 | — | C4 |
| x86_64 | h1/download/closed | Unfit | 100.0/100.0 | 0.3 / 9.8 / 0.6 | — | C4 |
| x86_64 | h1/fresh/closed | Unfit | 99.8/100.0 | 1.8 / 3.6 / 0.7 | — | C4 |
| x86_64 | h1-tls/64/closed | Unfit | 98.4/100.1 | 0.4 / 0.9 / 0.7 | — | C4 |
| x86_64 | h1-tls/download/closed | Unfit | 99.9/100.0 | 1.2 / 6.1 / 0.3 | — | C4 |
| x86_64 | h1-tls/fresh/closed | Unfit | 100.0/100.0 | 2.4 / 3.1 / 0.8 | — | C4 |
| x86_64 | ws/64/closed | Unfit | 100.0/100.1 | 0.9 / 1.2 / 0.5 | — | C4 |
| x86_64 | ws/download/closed | Unfit | 99.7/100.0 | 0.8 / 5.3 / 1.2 | — | C4 |
| x86_64 | ws/fresh/closed | Unfit | 99.9/100.0 | 2.0 / 1.9 / 3.0 | — | C4 |
| x86_64 | ws-tls/64/closed | Unfit | 100.0/100.1 | 0.9 / 2.4 / 1.2 | — | C4 |
| x86_64 | ws-tls/download/closed | Unfit | 99.7/100.0 | 1.6 / 5.8 / 0.3 | — | C4 |
| x86_64 | ws-tls/fresh/closed | Unfit | 100.0/100.0 | 0.5 / 1.5 / 0.3 | — | C4 |
| x86_64 | h2/64/closed | Unfit | 99.9/100.0 | 0.3 / 0.9 / 0.4 | — | C4 |
| x86_64 | h2/16k/closed | Unfit | 99.9/100.1 | 0.9 / 5.1 / 0.5 | — | C4 |
| x86_64 | h2/download/closed | Unfit | 97.9/100.0 | 4.0 / 8.1 / 2.0 | — | C4 |
| x86_64 | h2/fresh/closed | Unfit | 99.9/100.0 | 1.3 / 5.0 / 0.7 | — | C4 |
| x86_64 | h2-tls/64/closed | Unfit | 99.9/100.1 | 0.1 / 0.8 / 0.5 | — | C4 |
| x86_64 | h2-tls/16k/closed | Unfit | 99.3/100.1 | 0.1 / 7.6 / 1.0 | — | C4 |
| x86_64 | h2-tls/download/closed | Unfit | 97.1/100.0 | 4.4 / 8.1 / 0.7 | — | C4 |
| x86_64 | h2-tls/fresh/closed | Unfit | 100.0/100.0 | 1.5 / 1.6 / 0.7 | — | C4 |
| x86_64 | h1/upload/paced | Unfit | — | — | — | P2 |
| x86_64 | h1/download/paced | Unfit | — | — | — | P2 |
| x86_64 | h1-tls/16k/paced | Unfit | — | — | — | P2 |
| x86_64 | h1-tls/upload/paced | Unfit | — | — | — | P2 |
| x86_64 | h1-tls/download/paced | Unfit | — | — | — | P2 |
| x86_64 | ws-tls/16k/paced | Unfit | — | — | — | P2 + repeat |
| x86_64 | h2/64/paced | Unfit | — | — | — | P2 + plants |
| x86_64 | h2/download/paced | Unfit | — | — | — | P2 + plants |
| aarch64 | h1/download/closed | Unfit | 100.0/100.1 | 1.2 / 4.9 / 0.9 | — | C8 |
| aarch64 | h1/fresh/closed | Unfit | 94.3/100.0 | 1.1 / 9.0 / 3.7 | — | C8 |
| aarch64 | h1-tls/download/closed | Unfit | 99.9/100.0 | 0.8 / 7.9 / 0.5 | — | C8 |
| aarch64 | h1-tls/fresh/closed | Unfit | 100.0/100.0 | 0.4 / 1.5 / 0.3 | — | C8 |
| aarch64 | ws/64/closed | Unfit | 99.2/100.1 | 0.5 / 5.2 / 4.8 | — | C8 |
| aarch64 | ws/download/closed | Unfit | 99.2/99.9 | 1.0 / 13.0 / 0.5 | — | C8 + repeat |
| aarch64 | ws/fresh/closed | Unfit | 91.9/100.0 | 1.7 / 2.4 / 2.0 | — | C8 |
| aarch64 | ws-tls/fresh/closed | Unfit | 99.9/100.0 | 0.4 / 0.3 / 0.5 | — | C8 |
| aarch64 | h2/download/closed | Unfit | 98.9/100.0 | 14.0 / 41.8 / 3.3 | — | C8 + repeat |
| aarch64 | h2-tls/fresh/closed | Unfit | 100.0/100.0 | 0.3 / 0.8 / 0.5 | — | C8 |
| aarch64 | ws-tls/download/paced | Usable | 10.2/12.5 | 1.0 / 3.3 / <0.01 | see below | — |

**C4/C8:** four/eight disjoint physical client cores beside the original
server width, then recheck the unchanged 90% ceiling. **P2:** two disjoint
client cores (I/O and pacer) beside the x64 server, then recheck 100 µs.
**Repeat/plants:** also verify duplicate stability / planted-loss rejection
after fixing placement; the earlier pacing scouts flagged those cells. A
longer window is a separate control trial if noise remains after isolation.
Fewer lanes may diagnose saturation, but cannot qualify these 16-lane cells.

ARM64 paced WSS download kept 9, 9, 9 and 10 common rounds. Reference IQR
peaked at 3.5% CPU and 6.1% p99; valid launch-lag p99 was at most 73.8 µs,
while a rejected sample reached 534.8 µs. The +15% CPU/p99 and −15% checked
rate plants all failed as required. **Calibration only, not a verdict:**
present Ritsu/Tokio ratios were **1.094× CPU/reply, 1.184× p99 and 1.000×
checked rate/goodput**, medians of within-host median ratios on common rounds.

| ARM64 WSS paced modeled screen | Screens with enough valid hosts | Conditional 90%-detected loss: CPU / p99 / rates | Unconditional 90% |
| --- | ---: | ---: | --- |
| 4 hosts × 10 rounds (calibration) | 54.36% | +10.63% / +11.51% / −10.00% | not attainable in model |
| 15 hosts × 10 rounds (Stage 2) | 36.22% | +10.11% / +10.64% / −10.00% | not attainable in model |

The 5,000-draw paired bootstrap samples recorded hosts with replacement,
then ten whole rotated round blocks from each (including invalid blocks).
It keeps ≥8 common rounds, the reference IQR check, and ≥90% of hosts. Seed
is run ID plus host count. Normalize each duplicate/present metric by its
recorded host ratio, then take the median across retained hosts. At ratio
`r` the crossing losses are `1.10/r − 1` for CPU/p99 and `1 − 0.90/r` for
rates; column values are the 90th percentiles on eligible draws. Ineligible
screens never detect a loss. This estimates repeat sensitivity, not power
on a new host fleet or independent build; correlated rate columns share a
single mechanism. No wide-placement power is estimated from the scouts.

## Act

Keep the replacement gate open. Only ARM64 paced WSS/download carries over
its placement. Wire that exact cell into the candidate-capable workflow
and replay it once with controls only before relying on the handoff.
[Run 53343721506](https://github.com/mkusaka/ritsu/actions/runs/53343721506)
uses `bdb021ac` and four hosted ARM64 jobs for only that cell; no candidate
was built and no result has been read. Keep all 38 unfit cells out of the
free candidate matrix until suitable topology
is approved. Do not widen launch, CPU, repeat, rate or acceptance limits.
If the isolated replay still loses coverage to sporadic late pickups,
price a longer window separately and check its detection power before
requesting a candidate run.
