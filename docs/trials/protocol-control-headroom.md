# Protocol control headroom on free Linux runners

- Board ID: `protocol-control-headroom`; latest stage: adopted (placement only).
- Rounds: one of 39 original placements cleared Round 1. ARM64 WSS capacity cleared Round 2. Six of eleven repairs cleared Round 3.
- Next: seven free votes, nine larger-host measurements; three of the latter need new approval. No candidate verdict.

## Round 3, 2027-01-04

### Plan

Keep the [Round 2 rules](../task-core-swap-checks.md#split-protocol-decision),
clients, rates, lanes, topology, compilers, arm rotation and host counts.
Change only the sample size. Longer windows may reduce the influence of
isolated late pickups and unstable reference tails. They cannot fix a
consistently saturated peer or persistent process-to-process variation.
Require four of four eligible hosts per cell with the same duplicate,
plant, IQR, lag and CPU cuts; any shortfall refutes free qualification for
that cell. No cherry-picking hosts or combining rounds across runs.

- Both architectures: four fixed loads, eight seconds instead of two
  (16,000 H2, 800 per bulk direction, 4,000 fresh). Keep the separate
  150 ms stop in the original two-second, 4,000-request H2 control.
- ARM64 only: double closed counts to 256,000 H2, 8,192 upload and 16,384
  fresh. The receipt's nominal `seconds=4` scales counts, not elapsed time.
  Preserve the 1 s minimum and ≥95% server CPU. Do not rerun WSS capacity.

### Do

Merge `647cd1af` into the controls branch (`4597ff04`) first. The noon
HTTP and runtime sources differ from Round 2; this is independent
recalibration, not attribution of changes to window length. Present,
same executable restarted, Tokio only. No paid or candidate jobs.
[Repair run 53349564188](https://github.com/mkusaka/ritsu/actions/runs/53349564188)
was dispatched once at `71aac7f0d61e211e4934a740d87633f790c1507f078ac630696e27d697b85bac`.

```sh
gh workflow run prototype.yml --ref chore/qualification-main -f protocol_work=calibrate-repair -f 'groups=[]' -f checks=false -f rounds=10 -f arm_mode=qualifying
```

### Check

**No job failures.** All eight jobs succeeded and all 1,320 measured rows
reconciled. All eight stopped peers returned 4,000 replies and failed the
lag check (p99 130.63–131.89 ms). Six of eleven cells met every cut on all
four hosts. The other five have **no verdict**, not a server regression.
Replay the three Round 2 commands with `--repair` and the repair SHA and
artifacts. Each invocation exits 2 because each group has an open cell.

Host order is 1–4. `Common` counts paired valid rounds before reference
spread. `Valid` lists hosts also clearing spread, duplicate and all plants.
Repeat is duplicate/present on common rounds, diagnostic on invalid hosts;
fixed pairs are CPU ns/reply and deadline p99 ns, capacity is replies/s
(the same ratio for byte and applicable connection rates). No ratio for
zero pairs. Peak p99 launch lag in µs, maximum client CPU and server CPU
range include invalid samples. Closed loops have no scheduled launch.

| Architecture / load | Workload | Common | Valid | Repeat by host | Lag µs | Client % | Server % | Route |
| --- | --- | --- | --- | --- | ---: | ---: | ---: | --- |
| x64 fixed | H2 small | 10,10,9,10 | 2,3 | .988/.960, .995/1.091, 1.016/1.024, 1.017/1.032 | 515 | 51.1 | 4.5–11.1 | Larger |
| x64 fixed | H1 upload | 10,10,10,10 | 1,2,3 | .993/1.032, 1.002/.999, 1.002/1.012, .975/1.023 | 53 | 5.7 | 4.8–10.0 | Larger |
| x64 fixed | WSS download | 10,10,10,10 | all | .993/.967, 1.001/1.058, .999/.978, .979/.984 | 91 | 13.0 | 5.3–10.0 | Free |
| x64 fixed | HTTPS fresh | 10,10,9,10 | all | 1.029/.987, .993/.991, .989/.960, 1.003/1.006 | 294 | 36.0 | 9.7–17.1 | Free |
| ARM64 fixed | H2 small | 10,10,9,10 | 1,2,3 | 1.001/1.008, 1.028/.997, 1.001/.992, .958/.963 | 276 | 35.3 | 2.9–8.7 | Larger |
| ARM64 fixed | H1 upload | 10,10,10,10 | all | 1.004/1.008, 1.000/1.011, 1.002/1.013, .995/.996 | 39 | 3.2 | 4.1–8.8 | Free |
| ARM64 fixed | WSS download | 10,10,10,10 | all | .999/1.003, .985/.994, .997/1.020, 1.009/1.010 | 54 | 12.1 | 4.5–8.4 | Free |
| ARM64 fixed | HTTPS fresh | 10,10,10,10 | all | .998/.983, 1.004/1.003, .990/.997, 1.006/1.001 | 50 | 30.2 | 6.0–16.4 | Free |
| ARM64 capacity | H2 small | 10,10,10,10 | all | 1.000, .978, 1.009, 1.024 | — | 67.7 | 99.7–100 | Free |
| ARM64 capacity | H1 upload | 10,10,10,10 | 3,4 | .996, 1.057, .976, 1.007 | — | 13.8 | 99.9–100 | Larger |
| ARM64 capacity | HTTPS fresh | 10,0,10,7 | 1,3 | 1.000, —, .994, 1.012 | — | 91.9 | 97.6–99.5 | Larger |

- Three fixed samples exceeded 100 µs. Every host still had enough rounds.
  x64 H2 failed present p99 IQR on host 1 (12.44%) and CPU IQR on host 4
  (present 12.93%, Tokio 22.87%). Host 4 also missed Tokio p99 IQR for
  x64 upload (10.94%) and present p99 IQR for ARM64 H2 (11.68%).
- ARM64 upload saturated the server but present rate IQR reached 13.23%
  and 11.21% on hosts 1 and 2. For HTTPS fresh, Tokio's peer exceeded 90%
  in all ten rounds on host 2 and three on host 4. No pooling or exemptions.
- Eligible hosts rejected all 84 single-column plants: 56 cost/tail and
  28 rate losses. Skipped tests on ineligible hosts confer no credit.

**Calibration only, not candidate evidence.** Present/Tokio median of
host ratios for fixed CPU/p99: x64 WSS 1.072/1.044, HTTPS 1.081/1.016;
ARM64 upload 1.329/1.274, WSS 1.075/1.013, HTTPS 1.019/.962. ARM64 H2
capacity was .824× Tokio. Retain Round 2's .920× WSS capacity separately.

### Act

[Decision 0685](../task-core-swap-checks.md#split-protocol-decision) ends
free calibration. Use the six passing profiles here and Round 2's original
ARM64 WSS capacity profile on free hosts. Send the five unresolved repairs
and four previously excluded x64 rates to the [revised combined plan](../multicore.md#paid-replacement-qualification).
Only the six capacity measurements and 8/12-worker work have conditional
spending approval. Fixed H2 on both architectures and fixed x64 upload
add 90 machine-minutes (about $1.69 at standard rates) outside it.
No larger placement has been shown incapable of qualifying, so none of
these sixteen loses its veto. No dispatch or further free repair.

## Round 2, 2027-01-04

### Plan

**Prediction:** the existing peer can deliver four representative fixed
loads on each free architecture without a second physical client core on
x64. One unusable cell refutes full coverage. Separately, can one ARM64
server worker keep three client cores below the limit while saturating its
own core? Test each rate independently; no extrapolation to x64.
The [proposed changes and losses](../task-core-swap-checks.md#split-protocol-decision)
were not in force at dispatch.

| Representative on both architectures | Fixed requests/s | Closed requests per arm and round | What the count guards miss |
| --- | ---: | ---: | --- |
| Hyper H2 through compat, 64 B each way | 2,000 | 128,000 | The native codec count does not exercise Hyper wakeups |
| HTTP/1.1, 1 MiB upload | 100 | 4,096 | Body assembly and kernel reads under backpressure |
| WebSocket over TLS, 1 MiB download | 100 | 4,096 | Record splitting and blocked writes through both layers |
| HTTPS, fresh connection for 64 B | 500 | 8,192 | TCP accept plus a full handshake with resumption off |

Four is the minimum for these **distinct** payload/lifetime classes, not
proof that other cells are redundant. With fixed checked sizes and exact
counts, both byte rates and fresh connection rates are multiples of the
same completion rate. They need no extra run. Keep [`costgate`](../../perf/costgate.py)
first/reused H1, H2 stream, WS message, TLS record, spawn and wake windows
(instructions, RMWs and qualified heap/syscall counters), plus [counts](../../perf/baseline/limits.csv)
for HTTP, accept, WS allocations and wake/sleep. They can reject extra
work, not clear time: identical counts can hide contention, cache misses,
delayed wakeups or one costly combination. Keep unsupported counters unknown.

Server CPU comes from server threads only. It needs equal delivered work
and arrival shape, not a fast closed client. p99 includes lateness from the
planned deadline through the checked reply: a slow sender **or reader** can
set it. Require both launch and occupancy checks even for CPU to share one
window. A low-rate result bounds capacity only from below. A rate ladder
would need a last sustainable rung and an overloaded one with a healthy
client; 10% steps alone could hide a 10% loss. Instead keep the checked
closed driver and require sustained server saturation. Do not price an idle
server from reciprocal CPU or count a full client as a slow server.

Freeze before dispatch: four independent free Linux hosts per architecture,
Rust 1.101.0 x64, 1.100.0 ARM64 with matching executed atomic receipts. Apply
the checklist placements and cuts above, two seconds paced, ten rotating
rounds, present / fresh start of that binary / Tokio. All three arms must
reconcile warmup, replies and closes. Require ≥8 common valid rounds per
host, present and Tokio IQR ≤10% of each judged median. Report ratios of
medians per host, then their median. Require every host to detect a +15%
CPU or p99 or −15% rate injected into the repeat, one column at a time.
Stop the paced client for 150 ms after 250 ms in a separate H2 control:
require all replies and p99 launch lag ≥100 ms, rejected, never a vote.
Lost work, a missing host or plant, or wrong placement leaves the test open.

### Do

[Run 53345693753 and artifacts](https://github.com/mkusaka/ritsu/actions/runs/53345693753),
dispatched once at `ad93d334f5e43a0879f3245e278c114ccb0241a26361f67ae27cd9f00ab93465`
from base `1e4340ae`, no product changes. Eight free jobs, four in parallel
at most. ARM64 runs capacity after fixed load on the same hosts.

```sh
gh workflow run prototype.yml --ref chore/qualification-main -f protocol_work=calibrate-split -f 'groups=[]' -f checks=false -f rounds=10 -f arm_mode=qualifying
```

Use the dispatch SHA, not a later branch tip. After completion download the
eight `protocol-calibration-*` artifacts with `gh run download "$RUN" -D artifacts`.
Each contains the runner and topology, compiler, binary hashes, raw rows
(including invalid rows), and the nonvoting pause receipt. Replay separately:

```sh
for arch in x86_64 aarch64; do
  python3 perf/protocol_controls.py --revision "$SHA" --arch "$arch" --calibration-load moderate artifacts
done
python3 perf/protocol_controls.py --revision "$SHA" --arch aarch64 --calibration-load capacity artifacts
```

### Check

**Job failures: none.** All eight jobs succeeded, all 1,440 measured rows
reconciled, all eight stopped clients returned 4,000 replies and failed
the launch check (p99 130.99–133.96 ms). The prediction failed: **no fixed
cell and only one capacity cell** cleared all four hosts. No candidate ran.

**Fixed load.** Hosts 1–4 in order. `Valid` identifies hosts with ≥8 common
rounds, quiet references, stable duplicate and every plant rejected. Each
other host failed for too few rounds (51 arm samples exceeded 100 µs) or
reference IQR above 10%. `Lag` is median/max of launch p99 in µs, client
occupancy median/max and server occupancy min–max in percent over **all**
120 samples per line, including invalid ones. Server occupancy is server
CPU per reply × replies / elapsed. `Repeat` is duplicate/present CPU and
p99 on common rounds, diagnostic even on ineligible hosts. `Plants` counts
rejected/tested metric plants on eligible hosts only, not credit for skips.

| Arch | Workload | Common rounds | Valid IDs | Lag | Client % | Server % | Repeat CPU/p99 by host | Plants |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| x64 | H2 small | 6,10,10,10 | 3 | 18/166 | 42.1/47.9 | 3.8–8.7 | 1.001/1.341, .992/.938, 1.011/1.014, .995/1.025 | 2/2 |
| x64 | H1 upload | 6,7,8,10 | 3 | 32/1616 | 4.2/5.2 | 3.3–9.9 | 1.012/1.235, 1.000/1.019, 1.002/1.006, .993/1.011 | 2/2 |
| x64 | WSS download | 5,7,9,8 | none | 32/1485 | 9.3/15.6 | 3.5–11.3 | .934/1.063, .987/1.026, 1.015/.983, 1.004/1.004 | 0/0 |
| x64 | HTTPS fresh | 7,6,10,10 | 3 | 19/1554 | 25.9/37.6 | 7.5–17.6 | 1.010/.986, .973/.989, 1.026/1.003, .994/.981 | 2/2 |
| ARM64 | H2 small | 9,10,10,10 | 1 | 14/102 | 35.1/35.4 | 6.3–11.9 | 1.041/1.011, 1.007/.972, .978/.907, 1.061/.963 | 2/2 |
| ARM64 | H1 upload | 9,9,10,10 | 2,3,4 | 28/256 | 3.0/4.5 | 6.1–10.3 | 1.015/1.009, 1.002/.996, .992/1.024, .999/.985 | 6/6 |
| ARM64 | WSS download | 9,9,10,7 | 3 | 30/812 | 12.1/13.5 | 7.2–10.5 | .980/1.045, 1.024/.996, 1.000/1.015, .994/1.009 | 2/2 |
| ARM64 | HTTPS fresh | 10,10,9,10 | 1,3,4 | 17/476 | 29.3/34.5 | 14.2–19.8 | 1.000/1.007, 1.011/1.052, 1.004/.997, 1.016/1.018 | 6/6 |

Every fixed host with enough rounds that failed spread exceeded the p99
IQR cut. ARM64 H2 hosts 2 and 4 also exceeded CPU IQR (12.48%, 10.01%).
On x64 host 1 even the H2 and H1 upload duplicate tails crossed 1.10×,
but those pairs already lacked rounds. Low average peer CPU did not ensure
punctual pickup: ARM64 H1 upload launch p99 reached 255.52 µs while issue
p99 never exceeded 21.92 µs. These observations do not identify an OS cause.

**Capacity.** Closed, so launch lag is not applicable. All four x64 rates
are unmeasured, not failed samples: the free host lacks separate client
cores. ARM64 figures use the same conventions, one rate ratio per host;
checked byte and fresh connection rates have the same ratio.

| ARM64 workload | Common rounds | Valid IDs | Client % | Server % | Repeat rate by host | Plants | Verdict and cause |
| --- | --- | --- | --- | --- | --- | --- | --- |
| H2 small | 10,10,10,10 | 1,3,4 | 53.6/68.8 | 99.5–100 | 1.042, .978, 1.032, .996 | 9/9 | Open: host 2 present IQR 10.73% |
| H1 upload | 10,10,10,10 | 1,2 | 7.3/16.8 | 99.8–100 | .927, .972, 1.080, 1.025 | 6/6 | Open: hosts 3/4 present IQR 14.58/11.47% |
| WSS download | 10,10,10,10 | 1,2,3,4 | 55.3/58.2 | 99.5–100 | 1.007, 1.029, 1.027, .994 | 12/12 | **Pass** |
| HTTPS fresh | 9,10,10,7 | 1,2,3 | 79.8/91.1 | 95.5–99.9 | 1.014, .984, 1.014, 1.018 | 15/15 | Open: four samples over 90% client CPU, three on host 4 |

**Calibration only:** ARM64 WSS download present/Tokio checked replies/s
were 1,322/1,413, 1,165/1,276, 1,230/1,362 and 1,292/1,395. The median
of paired host ratios is **0.920×** (also byte rates). No other cell
supports a comparison. All 64 eligible single-column plants were rejected.

#### Sensitivity of the four-host calibration

No cell reached **90% unconditional detection** in the model. Even the
passing cell retained 89.36% of screens. This is not a new veto. Conditional
MDL is the smallest modeled loss crossing the limit on every host in 90%
of eligible draws, rounded in percent (CPU/p99 increases or rate decrease).
Very sparse conditional estimates, especially two draws, are not reliable.

| Workload | x64 fixed eligible / MDL | ARM64 fixed eligible / MDL | ARM64 capacity eligible / MDL |
| --- | --- | --- | --- |
| H2 small | 65 / 12.36, 20.79 | 123 / 14.19, 20.29 | 17,116 / 16.67 |
| H1 upload | 78 / 13.29, 19.35 | 1,935 / 12.09, 15.39 | 3,660 / 15.38 |
| WSS download | 2 / 14.70, 16.43 | 661 / 16.96, 21.38 | 44,681 / 14.36 |
| HTTPS fresh | 698 / 15.30, 15.47 | 3,707 / 12.30, 11.26 | 22,730 / 12.46 |

For each cell reset Python `Random(53345693753 + 4)`. In each of 50,000
draws use `choices` on hosts 1–4 for four slots, then `choices` on each
slot's ten chronological whole rounds for ten blocks including invalids.
Stop drawing blocks at the first failed slot: require ≥8 common, quiet
references and duplicate in [0.90, 1.10] on every judged column. Before
planting, use the uncentered duplicate/present ratio `r` as in the actual
plant. Take the worst host crossing (`1.10/r − 1` or `1 − .90/r`), then
the nearest-rank 90th percentile over eligible draws. Ineligible draws
never detect a loss. Unlike Round 1 this models all-host calibration, not
the fleet median, a 15-host candidate screen or fresh independent builds.

Local fixture checks, not hosted timings: `python3 perf/test_protocol_controls.py`
accepts identical synthetic repeats, detects each +15% cost/tail and −15%
rate plant, and refuses a single host whose 0.94× repeat hides the plant.
The four-cell debug smoke checked 48 replies. In a separate local H2 fault
check, `sample` with `stall=True` stopped a real peer. With no Linux affinity,
pacer lead or CPU accounting (snapshots stubbed), the release peer checked
4,000 replies in each arm. Launch p99 was 13.3 ms without the pause and
138.6 ms with it. **Neither qualifies.** The debug pause reached 1,198 ms;
that peer cannot isolate the fault. The hosted pause and the clean control
must both be checked, not just the synthetic replay.

### Act

[Decision 0677](../task-core-swap-checks.md#split-protocol-decision) accepts
the split subject to calibration and assigned post-swap measurements. Retain
only the passing ARM64 capacity profile. Run one free repair of the eleven
open measured cells, not the passing profile or the four x64 rates. No
replacement verdict follows from this calibration.

#### Combined run budget

Historical Round 2 estimate only. The [current reservation](../multicore.md#paid-replacement-qualification)
prices both the controls and candidate phases and separates new work.

Use [screened hosts and reference prices](../multicore.md#runs-and-cost).
Three m8i.8xlarge (16 physical cores) take the four x64 rates. On the three
m9g.8xlarge (32 cores) run any ARM64 fallback sequentially with 8/12, never
concurrently. Reserve a system core; one server, four closed clients or the
fixed-load pair. Recalibrate each new placement with the same cuts and
plants before counting its candidate. Keep the duplicate as a fourth arm.

At $0.01875/min, allow four setup minutes per protocol host. For ten rounds
× four starts use six minutes per eight-second fixed load; for the original
closed counts allow six for H1 upload (up to 6.56 s observed per start),
three each for H2, fresh and WSS. This replaces the earlier flat three-minute
estimate. Three x64 hosts cost 3 × (4 + 6 + 3 + 3 + 3) = 57 minutes. With
55 historical ARM64 spread minutes, **112 minutes ($2.10)** if repair clears
all eleven. Add 18 minutes per unresolved fixed cell, 12 setup minutes once
if any ARM64 fallback, and 18/9/9 for unresolved ARM64 upload/H2/fresh rates.
If none recovers, **304 minutes ($5.70)** per layout. The worst ARM64 plan
averages 58.3 minutes per job; split reservations if the 60-minute cap cannot
hold. Estimates exclude retries, extra setup and stable confirmation. Paid
ARM64 is pilot-only today; qualifying venue, budget and dispatch still need
approval.

## Round 1, 2027-01-04

### Plan

- **Hypothesis:** isolating client workers and the pacing clock will make some of the [39 open protocol cells](../task-core-swap-checks.md#controls-only-protocol-calibration) reusable without rebuilding the replacement. Most closed cells may still lack physical client cores on free runners.
- **Difference:** the earlier two-client and one-worker ARM64 scouts did not clear the required width. Retain one x64 or two ARM64 server workers and 16 lanes. Split closed clients across up to four or eight disjoint physical cores respectively; use distinct physical I/O and pacing cores for paced cells with the existing 175 µs lead. If the runner is narrower, report the closed sample as a scout, not a wide-placement pass. A missing dedicated pacer or missing original server width makes the cell unfit; no shared-core substitute.
- **Limits:** run ten rotated two-second samples with present, a fresh process of the same present binary, and Tokio. On every expected host keep at least eight common valid rounds: exact checked replies/connections, no wire or process error, busiest client core at most 90%, paced p99 launch lag at most 100 µs, and present/Tokio interquartile spread at most 10% of their medians for judged metrics. Present's repeat must stay within 0.90–1.10×. Planted +15% CPU/p99 and −15% checked rates must be rejected. Missing artifacts, escaped plants and the wrong topology leave the cell open; never pool narrower widths or treat a scout as replacement evidence.
- **Invariant and breaking schedule:** stop accepting at the same request/connection totals across arms, even with clients closing concurrently. A full client or late pickup must void a round, not count as a runtime loss. The untimed H1 smoke is the cheapest plumbing refuter; it cannot clear a timed cell.

### Do

Use the morning-base plumbing branch without any replacement code. Rust 1.101.0 on x64, 1.100.0 plus an executed atomic receipt on ARM64. Three independent free GitHub-hosted VMs per architecture run the closed and paced sets in one reservation; one additional VM per architecture repeats the paced set (eight jobs). The local `--controls --smoke --only h1/64/closed` checked four replies per process, 12 total, before hosted timing. Both Rust fixture tests passed, including the HTTP/2 close barrier. Compare closed and paced receipts separately with `perf/protocol_controls.py --revision SHA --arch ARCH --calibration-load LOAD ARTIFACTS`.

```sh
gh workflow run prototype.yml --ref chore/qualification-main -f protocol_work=calibrate -f 'groups=[]' -f checks=false -f rounds=10 -f arm_mode=qualifying
```

Hosted sweep: [53340383167](https://github.com/mkusaka/ritsu/actions/runs/53340383167),
checkout `cc7f1631`, dispatched once. The artifacts record the full checkout
and both compiler and runner receipts. All eight jobs finished successfully
in 15m32s including the queue; a green job is not a usable cell.

### Check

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

### Act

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
