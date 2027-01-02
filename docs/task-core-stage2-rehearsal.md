# Stage 2 fault-finding rehearsal

The immutable subject is
`a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c`.
These are [rehearsal observations](task-core-swap-checks.md#stage-2-fault-finding-rehearsal),
not replacement verdicts. Use the actual checkout and compiler receipts in
all linked run artifacts. Keep original and revised-harness artifacts separate.

## Observation summary

Counts are workload/architecture cells, not metrics or individual rounds.
Near includes both sides of a timing limit. Resource and correctness bounds
have no near band. The rehearsal measurements used standard public
GitHub-hosted runners. The 88 planned measurement jobs completed, plus
six control-only jobs, six paced retimes, two tail count runs, an ARM64
heap count and the soak. The first confirmation job stopped at preflight
and was retried with the repaired fixture. Several report jobs were still
queued after the measurement jobs had uploaded their raw evidence.

| Family | Inside | Near | Outside | No verdict |
| --- | ---: | ---: | ---: | ---: |
| Shipped protocol timing (including calibrated retimes) | 42 | 5 | 7 | 66 |
| Sustained tails and first burst after rest | 7 | 2 | 1 | 0 |
| CPU quota and comparative help | 10 | 0 | 0 | 0 |
| Connection memory and trivial-task heap | 50 | 0 | 0 | 0 |
| Overload census, arrival loads and storm | 14 | 0 | 0 | 0 |
| Quiet idle and lifecycle | 12 | 0 | 0 | 0 |
| Earlier-confirmation help and CPU checks | 4 | 3 | 0 | 1 |

Primitive and ordinary mixed-load timings are report-only. The report below
separates their flags from timing gates. Native HTTP/2 had a correctness
smoke, not a prototype timing cell. No result replaces a proof, the stage 1
conditions, or any stage 2 result on the final replacement hash.

## Original protocol comparisons

The [x86-64 run][x64] and [first two][arm12] and [third][arm3] ARM64 hosts recorded
5,400 samples and 6,912,000 checked replies per architecture, not counting
warmup, with no reply or accounting error. Rust was 1.101.0. Each x86-64 host
used one server worker and each ARM64 host used two; only within-architecture
comparisons have a common width. Each protocol has ten cells (five payload
or connection patterns in both closed and paced modes). The native HTTP/2
implementation was not timed in prototype mode; the exact revision's separate
native smoke ran on [x86-64][native-x64] and [ARM64][native-arm].

| Protocol | x86-64 inside / near / outside / no verdict | ARM64 inside / near / outside / no verdict |
| --- | --- | --- |
| HTTP/1.1 | 3 / 0 / 0 / 7 | 5 / 0 / 1 / 4 |
| HTTPS | 2 / 0 / 1 / 7 | 4 / 0 / 2 / 4 |
| WebSocket | 3 / 0 / 0 / 7 | 2 / 0 / 2 / 6 |
| WebSocket over TLS | 3 / 0 / 0 / 7 | 2 / 0 / 0 / 8 |
| HTTP/2 | 4 / 0 / 0 / 6 | 2 / 0 / 0 / 8 |
| HTTP/2 over TLS | 4 / 0 / 0 / 6 | 4 / 1 / 0 / 5 |
| Total | 19 / 0 / 1 / 40 | 19 / 1 / 5 / 35 |

For each cell, pair common valid rounds and then take the median of each
host's candidate/control median ratio. A cell uses its worst judged metric.
Ratios below list present and Tokio separately; `—` means Tokio did not have a
qualified comparison. Slow metrics are limited to 1.10× present and rates to
0.90×. A near result above the upper limit remains above it.

| Architecture and cell | Metric | Present / Tokio |
| --- | --- | --- |
| x86-64, HTTPS closed upload | CPU/reply, p99, rate | 1.225 / 1.507; 1.229 / 0.704; 0.816 / 0.668 |
| ARM64, HTTP/1.1 closed upload | p99 | 1.181 / 1.684 |
| ARM64, HTTPS closed upload | p99 | 1.457 / — |
| ARM64, WebSocket closed upload | p99 | 1.165 / 1.638 |
| ARM64, HTTPS paced fresh | CPU/reply | 1.136 / 1.055 |
| ARM64, WebSocket paced fresh | CPU/reply | 1.154 / 0.840 |
| ARM64, HTTP/2 over TLS paced fresh (near, over) | CPU/reply | 1.124 / 1.045 |

The original artifacts count replies and connections, not scheduler calls,
waits, futexes or alarms. In x86-64 closed HTTPS uploads the CPU and rate
ratios are nearly reciprocal, consistent with a server CPU cost, not an
explanation for the per-reply work. There was only one server worker, so a
spare-worker handoff is not the explanation for that result. On ARM64 the
closed upload loss crosses three protocols (including cleartext), while the
fresh cost crosses two protocols without a shared requirement for TLS. Do
not transfer the stage 1 immediate-wake, local-alarm or burst-handoff
attribution to these cells. The smallest follow-up keeps the load fixed and
counts socket calls and data per checked reply in separate runs, followed by
request-linked delays only where the counts do not explain the tail.

Closed fresh control clients exceeded 90% CPU in 350 of 360 samples on
x86-64 and 342 of 360 on ARM64. The closed download counts were 328 and
300. Paced bulk failures were late launches at much lower CPU: x86-64
exceeded 100 µs in 215 upload and 252 download control samples, ARM64 in
39 and 53. These are from present and Tokio only. The
[pacer trial](task-core-swap-checks.md#protocol-client-control-trial) leaves the
closed workload and both validity limits unchanged.

## Control-only pacing calibration

The harness-only checkout
`512330f26ea2ee2bf2a01bfdeb14decf8dfbb76007b3063b193d81e4fa64f5c3`
has identical runtime and protocol packages, Cargo manifests and locks, and
Rust protocol fixtures to the subject. It lowers paced-client timer slack to
1 ns without spinning. Calibration ran present, the same present binary in
another fresh process and Tokio, not the candidate, in three hosts per
architecture ([x86-64 hosts 1–2][cx12], [host 3][cx3], [ARM64 hosts 1–2][ca12],
[host 3][ca3]). Only two x86-64 paced cells qualified: HTTP/2 over TLS at 16 KiB
and download. ARM64 qualified 29 of 30; plain HTTP/1.1 download remained open.
On x86-64 the median upload/download launch lag fell from 117/118 to 58/65 µs
for present and Tokio, but 105/101 of 360 samples still exceeded 100 µs and
small/fresh cases had more late rounds. Hosts were not matched across the
old and new setups, so this does not isolate the host's contribution.
Do not generalize the pacer change to x86-64. Retime only the calibrated
cells on this harness; keep the others as open where the original did not
qualify. On the x86-64 replays ([hosts 1–2][rx12], [host 3][rx3]), all
hosts had ten valid pairs at 16 KiB and 9/8/10 for downloads. The 16 KiB
ratios were inside; download p99 moved to near the limit at 1.078× present
and 1.050× Tokio. Its CPU ratio was 1.010× present; the aggregate data
cannot distinguish bytes delivered in larger batches from scheduling delay.
The next x86-64 control trial should isolate the pacer from the client I/O
worker on the available second client CPU without spending the 90% CPU
budget twice. Closed cells still need client headroom without changing lanes,
workload or placement isolation.

On the ARM64 replays ([hosts 1–2][ra12], [host 3][ra3]), all 29 retimed cells
qualified against present. The following were near or outside; the paired
ratio to Tokio is reported separately.

| ARM64 paced cell | Metric | Present / Tokio |
| --- | --- | --- |
| HTTP/1.1 fresh | CPU/reply, near inside | 1.086 / 1.015 |
| HTTPS fresh | CPU/reply, near outside | 1.122 / 1.049 |
| WebSocket download | CPU/reply near inside; p99 outside | 1.088 / 1.166; 1.200 / 1.476 |
| WebSocket fresh | CPU/reply outside; p99 near inside | 1.196 / 0.921; 1.088 / 0.954 |
| WebSocket over TLS download | p99, near inside | 1.081 / 1.255 |
| WebSocket over TLS fresh | CPU/reply, near outside | 1.103 / 1.006 |
| HTTP/2 fresh | CPU/reply, outside | 1.148 / 0.990 |

Use the revised result only for the calibrated retimes, not a pooled set
of original and revised rounds. The protocol totals then become **19 inside,
1 near, 1 outside, 39 no verdict** on x86-64 and **23 inside, 4 near, 6 outside,
27 no verdict** on ARM64. The fresh costs follow whole connection lifetimes
at unchanged connection counts; a CPU price per lifecycle is established,
but attributing it to scheduler turns, registration, handshakes or teardown
would require those phase and call counts. Neither a light echo burst trial
nor a local-alarm change measures those phases.

Reference spread is diagnostic under the preregistered free-runner rule.
Of host/cell combinations with at least eight valid samples for that arm,
at least one of CPU, p99 and rate had interquartile spread above 10% of its
median in 13/104 present and 24/99 Tokio comparisons on x86-64, and 15/121
present and 21/100 Tokio comparisons on ARM64. These are per-control counts,
not the number of matched cells qualifying against the candidate.

## Protocol client headroom trial

Preregistered follow-up: compare **present, present-again (same binary,
new process), and Tokio only** on three free hosts per architecture, ten
rounds per cell, Rust 1.101.0. Keep offered rate, reply/connection counts,
payloads, 16 lanes, and the original server width first. Respect the
90% client CPU and 100 µs p99 launch limits; both CPUs are charged.

- Paced: give the pacer the spare client CPU, keep I/O off it, and sleep
  until at most 25 µs before the due time before spinning. Preserve the
  latency from scheduled arrival; do not subtract pacer lateness.
- Closed: split the 16 lanes and the same total requests between two
  independently pinned single-worker clients. Check every reply and merge
  individual latency samples (not shard quantiles). Judge busiest client
  CPU, not average CPU across an idle and a saturated worker.
- If needed, repeat only deficient cells with one server worker and two
  physical client cores where available. Keep the original-width result
  separate. Eight lanes is a last diagnostic, not evidence for 16-lane
  concurrency unless it preserves the workload's meaning and bottleneck.

The prediction is that isolated pacing removes the x86-64 launch failures
and spreading client I/O removes closed-loop invalidity, without changing
which work the server does. An eligible control result needs eight common
valid rounds on each of three hosts. Run `perf/protocol_controls.py` with
the exact revision, architecture and placement, compare the measured
present repeat against present, then perturb it by +15% CPU or p99 or
−15% rate, one judged metric at a time. Require a miss for every plant.
Three hosts and deterministic offline plants check the fixture, not the
power of a fresh candidate measurement or the full 15-host verdict.

The first split placement left 16 x86-64 paced cells without eight common
rounds on every host. Two Xeon hosts supplied the late bulk arrivals; the
EPYC host had at least eight rounds in all paced cells. Follow up only
these paced cells plus the named ARM64 bulk misses: wake the clock thread
175 µs before the deadline, rather than 25 µs. The limit remains 100 µs
from scheduled arrival to I/O launch. Measure p99 clock release and I/O
pickup separately; their percentiles cannot be subtracted from one another.
At 500/s, 175 µs of spin per arrival costs at most 8.75% of one CPU before
channel and sleep overhead. The prediction is lower clock-release lag, not
that more clock CPU can fix a slow I/O pickup.

### Headroom results

The six full-matrix jobs and twelve focused jobs below recorded **16,920
samples and 20,880,000 checked replies**, with no reply/accounting errors.
None built or ran the candidate. The two [native correctness receipts](#replayed-correctness-receipts)
are unchanged; this trial is not new evidence for candidate correctness.

| Setup | x86-64 run | ARM64 run | Result |
| --- | --- | --- | --- |
| 16 lanes; two client processes for closed and pinned 25 µs pacer for paced | [53266749648](https://github.com/mkusaka/ritsu/actions/runs/53266749648) | [53266753299](https://github.com/mkusaka/ritsu/actions/runs/53266753299) | 23/60 and 29/60 pass equal arms and all plants; one p99 plant escapes on x86-64. |
| Split client, one server worker | [8 lanes, 53274792932](https://github.com/mkusaka/ritsu/actions/runs/53274792932) | [16 lanes, 53273972343](https://github.com/mkusaka/ritsu/actions/runs/53273972343) | None of the 20 x86-64 closed misses qualify at eight lanes. ARM64 at one worker adds 14 closed and four paced calibrations. Do not count them at two-worker width. |
| Isolated pacer, 175 µs lead, original width and lanes | [53277963635](https://github.com/mkusaka/ritsu/actions/runs/53277963635) | [53278442529](https://github.com/mkusaka/ritsu/actions/runs/53278442529) | Nine of 16 and two of three remaining paced cells pass both checks. |

The first two rows use `c9bc2c76`; the last uses `cb987c5d`, both pinned to
Rust 1.101.0. To reproduce, download each run to a separate directory and
run `python3 perf/protocol_controls.py --revision "$SHA" --arch "$ARCH"
--workers "$WORKERS" --lanes "$LANES" "$ARTIFACTS"`. Use the full SHA from
the run and the actual server width (one for x86-64 throughout and for
the ARM64 alternative, two otherwise). The script rejects mixed revisions,
widths and lanes. Do not pool rounds or reuse the alternate width as
original-width evidence.

Across the distinct profiles, **81/120** cells passed equal arms and every
+15% CPU/p99 or −15% rate plant (32 x86-64, 49 ARM64). At the original server
widths, the result is **63/120** (32/60 and 31/60). There were 36 cells
without enough common rounds, one equal-arm miss, and two valid cells
where the p99 plant escaped. All three of these calibrated-but-unreliable
cells were on x86-64: `ws-tls/16k/paced` missed on the present repeat itself
at 1.187× p99, and `h2/64/paced` and `h2/download/paced` had same-binary p99
ratios of 0.955 and 0.952, enough to hide a 15% plant under 1.10. They are not
candidate losses and do not get retimed until they happen to pass.

The repeated paced keys dropped from 830 to 46 late samples out of 1,440
on x86-64, and from 27 to six out of 270 on ARM64, with no 90%-CPU violation
in these slices. These are separate host runs, not matched causal effects.
Of the 46 x86-64 late samples in the retry, seven had clock-release p99
above 100 µs and 19 had I/O pickup p99 above 100 µs. Neither phase's p99
can be subtracted from the end-to-end p99. Increasing the lead did not
eliminate the I/O pickup tail. On the failed x86-64 eight-lane path the
median busiest client CPU remained 99.4% for download and fresh; server
CPU fell short of one full core (0.636 and 0.824 CPU respectively). On
ARM64 at one worker, the median client CPU for closed 16 KiB was 60.4%
with the server at 0.997 CPU, versus 98.5% client CPU for closed fresh at
0.983 server CPU. The one-worker option is workload-dependent.

### Cells still open on the tested free placements

`all` means all six shipped protocol variants. The ARM64 closed list is
what still fails even after the one-worker retry; all 24 non-upload
closed cells remain open at the original two-worker width. This is a list
of tested placements, not a proof that no free placement could work.

| Architecture and reason | Open cells |
| --- | --- |
| x86-64 closed, client CPU (20) | `download` and `fresh`: all; `64`: all; `16k`: `h2`, `h2-tls`. |
| x86-64 paced, >100 µs launch lag (5) | `h1` upload/download; `h1-tls` 16k/upload/download. |
| x86-64 paced, equal-arm miss or escaped p99 plant (3) | `ws-tls/16k`, `h2/64`, `h2/download`. |
| ARM64 closed, client CPU (10) | `fresh`: `h1`, `h1-tls`, `ws`, `ws-tls`, `h2-tls`; `download`: `h1`, `h1-tls`, `ws`, `h2`; `64`: `ws`. |
| ARM64 paced, >100 µs launch lag (1) | `ws-tls/download`. |

The approved Ubicloud 30-vCPU machines have room to try preserving 16
lanes while spreading the closed clients over more physical cores and
keeping them off server siblings. For example, using two saturated
clients and 0.64 server CPU gives a rough upper estimate of 3.1 client CPU
per busy server CPU if the costs scale linearly; four dedicated client
cores at 90% can accommodate that estimate. Check actual topology and
recalibrate with controls first. This predicts a way to remove the
**capacity** limit, not a pass, and says nothing reliable about VM wake
latency or same-binary p99 spread. For the paced and plant failures the
paid machine's benefit is unverified. No paid job was run. Keep the
Stage 2 measures, workload bounds and acceptance thresholds unchanged.

## Sustained tail: `tail-busy`

[Hosts 1–2][tx12], [hosts 3–4][tx34] and [host 5][tx5] each contributed ten
valid rounds with 200,000 latency samples per arm per round. Candidate p99.9
was 3.504× present (host ratios 1.786–5.644) and 1.269× Tokio, against 1.10×
present. Candidate p99 was 0.265× present and CPU/reply 1.087×; the client
launch p99 had a 0.2 µs candidate median versus 1.0 µs present. This is a
rare-tail loss, not an increase in ordinary p99 or a late client. Candidate
and present median-of-host maximums were about 2.70 and 2.82 ms; those are
observed maximums, not bounds. Completed-in-window and actual-send-in-window
counts can differ at a boundary; the client checks each sequence and bounds
the separate drain.

Two separate [count][tc1] [runs][tc2] of the same workload found that the
candidate's noncomputing worker did essentially all socket I/O: about two
receives, one send, and 0.99 event waits per checked reply; the computing
worker made only about 0.02–0.06 empty waits per reply. In the present-core
windows that recorded socket calls, the two workers each sent about half
the replies. One round of each diagnostic did not record the present serving
thread's socket calls, so do not use those rounds for a fixed-core syscall
ratio. The counts support concentrated event service, not a measured cause
for an individual tail request. They do not show whether readiness-to-wake,
wake-to-poll, or runnable time off CPU dominates the delayed requests.

On ARM64, [hosts 1–2][ta12], [host 3][ta3] and [hosts 4–5][ta45] likewise
all qualified. The p99.9 ratio was inside at 0.801× present and 0.756× Tokio;
one host was 3.263× present, so the median is not a guarantee for each
host. In `tail-busy` reference p99.9 interquartile spread exceeded 10% on all
five x86-64 hosts for both controls, and on three ARM64 hosts for present
and four for Tokio. The x86-64 placement prefers two logical siblings for the server,
whereas the ARM64 runners have one thread per core. Do not infer an ISA
effect from the contrast.

The one-CPU kernel-entry repair is already in this candidate but does not
apply when two logical CPUs are available to the two workers. The immediate-wake pilot was
at lighter single-arrival load, the ARM burst work uses grouped arrivals,
and this echo cell has no application alarm to tune. None addresses this
result by evidence. Before a runtime trial, link the same slow requests to
CPU availability, delivery and poll; if a running worker misses service
while the event waiter is runnable but not scheduled, try only an earlier
bounded service opportunity at the existing turn boundary, keeping
exclusive event ownership and idle sleep. Do not change handoff, alarms or
bulk steals on these aggregate counts alone.

The other sustained x86-64 cells ([hosts 1][to-x1], [2][to-x2] and [3][to-x3])
were inside with ten valid rounds per host. Candidate p99.9 ratios to
present/Tokio were 0.153/5.899 for `tail-block`, 1.006/0.896 for `tail-one`,
and 0.675/0.972 for `tail-spike200`. Tokio is not the gate for these cells;
the blocked-worker comparison to it is neither a win nor stable across hosts.
The corresponding ARM64 [hosts 1–2][to-a12] and [host 3][to-a3] also all
qualified and were inside: p99.9 ratios to present/Tokio were 0.169/0.340,
1.017/0.847 and 0.679/1.007, respectively.

## First burst after rest

On [x86-64 hosts 1–2](https://github.com/mkusaka/ritsu/actions/runs/53227530002)
and [host 3](https://github.com/mkusaka/ritsu/actions/runs/53213245480),
`burst-after-rest` qualified all ten rounds per host. Last-reply p99 was near
inside at 1.084× present, 0.998× Tokio; first-reply p99 was 1.076× present and
0.996× Tokio. The median of host send-span p99s was 130 µs for the candidate
versus 134 µs present, all arms counted 800 replies per round, and the client
used about 0.33% of its CPU. On [ARM64 hosts 1–2][ba12] and [host 3][ba3],
all rounds qualified and last-reply p99 was near **outside** at 1.125×
present (host range 1.061–1.289) and 1.045× Tokio. First-reply p99 was
1.132× present and 1.049× Tokio; candidate send span was 149 µs versus
158 µs present and client CPU was about 0.36%. On both architectures the
shift already appears at the first reply; late burst launch and a delay
isolated to later members do not fit these counts. Count the first kernel wake and the first socket poll after quiet
before changing the ordinary burst-handoff or alarm path. This socket probe
does not show that the existing ARM burst CPU repair applies.

## Confirmation harness preflight

[X86-64 host 3](https://github.com/mkusaka/ritsu/actions/runs/53216578982)
stopped before measurement: the confirmation predecessor `ae5e709d` has an
older `probe.rs` and `probe/swap.rs` without the quota help workload. The
existing source-equality guard did its job; do not remove it and compare
different probes. Instead, build just this historical confirmation arm with
the same committed baseline source as the current arm, replacing the archived
source directory rather than overlaying files that could leave an obsolete
probe. Keep both the archived core and its topology settings, require equal
fixture manifests and lockfile, and leave the source guard on other historical
arms. No failed runtime assertion or timing sample came from the refused job.
The successful retries at harness-only
`553099f2d2336dd9779676d1aefd5db2453ef7b2dfbd0019749b7dd0a7c04d4a` compare the
same fixture on all arms. On [x86-64 hosts 1–2][cf12] and [host 3][cf3],
series p99 was 1.062–1.102 ms (1.009–1.046× fixed patrol and 0.495–0.514× the
predecessor). First p99 was 11.08–11.09 ms, inside the 12 ms screen target
and roughly 10.5× the fixed patrol. The separate count window attributed
all first and series rescues to their expected mechanism (call for both
candidate revisions, patrol for fixed). Single-arrival CPU against the
predecessor stayed within 1.1% on all three hosts. On [ARM64 hosts 1–2][cfa12]
and [host 3][cfa3], series p99 was 1.056–1.116 ms (1.007–1.066× fixed and
0.493–0.504× the predecessor); first p99 was 11.08–11.14 ms. Both matched
help screens were inside. The ARM64 64-connection CPU guardrail qualified
and was within bounds; the one-connection `single-5000` guardrail had no
verdict despite eight valid rounds per arm, because host 2's duplicate was
0.962× its base arm, beyond the 3% repeat limit. The busy count runs do not
establish an idle result; the quiet fixture measures that separately.

## Connection memory and existing counts

On x86-64 [host 1](https://github.com/mkusaka/ritsu/actions/runs/53196283564)
and [hosts 2–3](https://github.com/mkusaka/ritsu/actions/runs/53206271453) supplied
all five rounds at 2 and 8 workers, as did ARM64 [host 1][ma1], [host 2][ma2]
and [host 3][ma3]. All 48 workload cells (four transports × three connection
counts × two worker counts × two architectures) reconciled accepted/closed
connections and returned their socket inventory at both drains, with no
extra tasks, timers or body charges. No candidate heap or RSS slope with a
positive present reference exceeded 1.10× present by the median of paired
host ratios. Separate counts on the exact subject ([x86-64][native-x64],
[ARM64][mca]) put a trivial sleeping candidate task at 112.8 requested bytes
versus 185.2 present and 128.0 Tokio on both architectures, below the 256-byte
bound. Neither the count nor a clean connection drain excludes a leak on a
different workload.

## CPU shortage and help

The quota runs on [x86-64 hosts 1–2][qx12] and [host 3][qx3] and [ARM64 hosts
1–2][qa12] and [host 3][qa3] had ten valid matched rounds on every host in all
five judged cells. All ten architecture/cell combinations were inside. The
present repeat differed by at most 1.4% on the judged metrics by the median
of host ratios. The four-worker/two-CPU x86-64 repeat was 0.739× present for
p99.9; that metric is report-only in that placement and does not validate
its tail. The paced half-CPU arm actually throttled. The child probes counted
all turns and tasks with the planted loss detected.

| Workload | x86-64 candidate p99 vs present / Tokio | ARM64 candidate p99 vs present / Tokio |
| --- | --- | --- |
| Two workers, one CPU | 0.847 / 0.619 | 0.845 / 0.617 |
| Two workers, half a CPU | 0.959 / 1.000 | 0.959 / 1.000 |
| Four workers, two CPUs | 0.360 / 1.269 | 0.254 / 0.911 |
| Help, one CPU | 0.020 / 0.040 | 0.020 / 0.040 |
| Help, half a CPU | 0.010 / 0.020 | 0.007 / 0.014 |

In the first two quota cells CPU/reply and rate ratios were effectively 1.00.
Their p99.9 ratios against present were 0.829/0.941 on x86-64 and 0.842/0.941
on ARM64. Held help p99 was 1.986/1.917 ms on x86-64 and 1.987/1.331 ms on
ARM64 (one/half CPU), against 3 ms. Bare help without a timer or socket was
about 6.55 ms held p99 on both architectures. That cell is diagnostic, not
subject to the 3 ms limit, and agrees with the existing 32-turn clock cadence.

## Overload census

[X86-64 hosts 1–2][ox12] and [host 3][ox3] returned their inventories after
each cycle, rejected both planted leaks and stayed inside all hard bounds
at 1.2×, 2× and 10× offered capacity. Across 270 cycles per arm, median recovery was 5.015 s across arms;
the largest individual result was 5.027 s, against the 20 s limit. Candidate
drain inventories had seven descriptors and zero tasks, timers or charged
bytes; present had twelve descriptors and Tokio seven. Candidate free
allocator pages reached 24.66 MiB, compared with 16.54 for present and 40.33
for Tokio. These pages are neither retained live allocations nor a failure
of the adjusted RSS limit. [ARM64 hosts 1–2][oa12] and [host 3][oa3] likewise
detected both plants and stayed within all three bounds. Candidate recovery
there had a 5.011 s median and 5.020 s maximum; the candidate's peak free
allocator pages were 24.65 MiB, versus 16.54 present and 24.51 Tokio. The
separate arrival-rate workload also qualified at all three x86-64 hosts
([1][ax1], [2][ax2], [3][ax3]): all three loads and the storm returned in
all arms, with recovery at the two-window minimum of 2 s. At 10× the
candidate returned 27,647–28,219 busy replies during each high window;
present returned 27,433–28,218 and Tokio 27,088–27,289. The same loads and
storm qualified on [ARM64 hosts 1–2][aa12] and [host 3][aa3], also settling
in 2 s in all arms. The candidate returned 56,450–57,017 busy replies at
10×, present 56,448–57,016 and Tokio 55,588–55,791. Those refusals are
accounted load-shedding, not lost replies.

## Quiet idle and lifecycle

The x86-64 runs checked all four quiet shapes: two workers on hosts [1][ix2],
[2][ix2-other] and [3][ix23], and eight on [1][ix8], [2][ix8-other] and
[3][ix83]. Across all
60 quiet repetitions per arm they recorded zero CPU ms/s and zero scheduling
activations/s at fixture resolution. Hard bounds held in every repetition.
Candidate lifecycle shutdown p99 was 147 µs at two workers and 265 µs at
eight, both well within 1,000 µs. These were 1.52× and 1.27× present on
paired host medians. The report-only two-worker start p99 was 1.31× present
(216 µs candidate across host medians); eight-worker start was 0.93×.
The corresponding ARM64 runs at [2 workers][ia2] and [8 workers][ia8] and
host 3 at [2][ia23] and [8][ia83] likewise read zero quiet CPU and
activations in every sample. Shutdown p99 was 208 and 307 µs, or 1.63× and
1.23× present; report-only start p99 was 1.20× and 1.02×. Each lifecycle
round reconciled its 100 starts and shutdowns.

## Report-only primitive timings

The x86-64 [first][mx1], [second][mx2] and [third][mx3] hosts supplied all
five rounds. Eight of eleven spawn, ping-pong and channel timings had stable
references on all hosts. External single and batched spawn and two-worker
ping-pong did not; respectively two, zero and two hosts passed the reference
spread rule. The stable host ratios flagged single local spawn at
1.188–1.473× present and eight-to-one channels at 1.048–1.158× (two hosts
there exceeded 1.10×). On [ARM64 hosts 1–2][mpa12] and [host 3][mpa3], eight
of eleven likewise qualified. Batched external spawn and both eight-sender
channel cells lacked stable references on all hosts. The clear local single
spawn flag was 1.445–1.654× present and 0.535–0.564× Tokio.

Local tasks cannot migrate. The separate [x86-64][native-x64] and [ARM64][mca]
allocation samples count two allocations and 120 bytes per single local
spawn/join in the candidate, versus one allocation and 32 bytes present;
Tokio made one allocation of 128 bytes. The candidate boxes the local body
separately from the pinned notification task. The extra box and owner-table
work are the next target; these counts do not price the extra nanoseconds.
Try owner-local reuse of the payload allocation without reusing a waker's
identity or moving a pinned future, and keep destructor and cancellation
checks. This is task-cell work, not an immediate-wake, alarm or burst repair.
The channel arms use the same Ritsu channel implementation: count poll/wake
distribution for the fan-in before changing its handoff. Task RSS from the
million-task microbenchmark stays separate from the counted requested heap
bound above. None of these timing flags is evidence of lost work.

## Ordinary mixed-load diagnostics

The [x86-64 hosts 1][dx1], [2][dx2] and [3][dx3] and [ARM64 hosts 1–2][da12]
and [3][da3] finished the report-only workload set. Ordinary computing-load
p99/CPU checks had all three qualified hosts on both architectures. The
candidate p99 medians were 83 µs against 123 present and 67 Tokio on x86-64,
and 69 µs against 120 present and 61 Tokio on ARM64. This does not refute the
20,000/s x86-64 `tail-busy` p99.9 loss. The paced computing load had only
one and two qualified hosts, respectively; blocked-worker echo qualified
three and two. Dedicated first/series child probes attributed every rescue
window to candidate calls; first/series p99s were about 11.1/1.1 ms. The 64-
and 5,000-connection closed cells had no common rounds at the client CPU
limit on either architecture. `even-paced` uses the legacy client clock and
cannot supply a measured launch-lag verdict.

## Replayed correctness receipts

The exact subject's [x86-64][native-x64] and [ARM64][native-arm] candidate
checks each recorded 320 passing thread, process, local executor, local
compatibility and task-cost tests. The named duplex deadline and WebSocket
handoff tests ran on the present public stack, as did the protocol regressions
and native HTTP/2 smoke. The shared prototype's all-workers-blocked test at
1, 2 and 8 workers had observed upper brackets at most 11.064 ms for sockets
and 1.218 ms for timers, across those two runs. These tests are not timed
three-arm primitive cells or proofs of latency on arbitrary hosts.

## Endurance observation

The [long soak](https://github.com/mkusaka/ritsu/actions/runs/53191658549)
used standard GitHub-hosted `ubuntu-24.04` on the public repository, with no
paid runner. The job took 2 h 31 min including setup. Its receipt names the
exact subject, shared candidate and Rust 1.100.1 (the workflow's unpinned
stable), not the 1.101.0 timing compiler. The full 9,000 s finished 45,902
rounds and shut down without a finding. The highest logged RSS was 30,576
KiB versus a logged warm-up high of 26,144 KiB, ending at 27,168 KiB. The
running maximum timer lateness was 25,823 µs; the soak checks early timers
and eventual completion, not the blocked-worker service deadline. This is
bounded endurance evidence, not the final-hash soak or a shutdown proof.

## Runner budget for a real stage 2

Use GitHub job start-to-finish time, including builds, not the advertised
measurement window. Multiply the rehearsal job medians by the dispatcher
matrix for the shared layout; the confirmation budget uses the first
completed job (81 min) rather than its nominal pacing windows. This is a budget for a hash that earns
stage 2, not an approval to run those jobs on this subject.

| Work | Jobs | Minutes/job | Runner-hours |
| --- | ---: | ---: | ---: |
| Protocol timing | 30 | 35.5 | 17.8 |
| Quota and helper | 30 | 51.5 | 25.8 |
| Connection memory | 12 | 20.5 | 4.1 |
| Overload census | 6 | 34.5 | 3.5 |
| `tail-busy` | 50 | 6.8 | 5.7 |
| Other sustained tails | 30 | 17.5 | 8.8 |
| First burst after rest | 30 | 6.3 | 3.2 |
| Idle and lifecycle, both widths | 12 | 6.6 | 1.3 |
| Microbenchmarks | 6 | 2.6 | 0.3 |
| Ordinary diagnostic set | 6 | 21.8 | 2.2 |
| Arrival-rate overload | 2 | 9.2 | 0.3 |
| Earlier-confirmation set | 6 | 81 | 8.1 |
| Total, before correctness replays and soak | 220 | — | about 81 |

At six measuring slots that is at least 13.5 hours before pilot priority,
queue gaps, retries and calibration. The final soak separately uses 2.5
hours plus its build. The report-only bare help case can move to a follow-up:
its 200 × 50 ms blocks, four arms, ten rounds and 30 jobs account for about
3.3 runner-hours before scheduling gaps. Keep both timer-armed help cases
and their planted controls. Remove duplicate report-only first/series help
from the ordinary diagnostic set when the confirmation set keeps it.
Share builds across sustained tails at the same placement, retaining all
25 hosts for `tail-busy` and 15 for each other tail. Deferring the native
HTTP/2 performance report does not remove its separate release condition.
Do not drop a judged sizing endpoint, recovery check, or leak plant to save
runner time.

[x64]: https://github.com/mkusaka/ritsu/actions/runs/53191654714
[arm12]: https://github.com/mkusaka/ritsu/actions/runs/53194621981
[arm3]: https://github.com/mkusaka/ritsu/actions/runs/53196271309
[native-x64]: https://github.com/mkusaka/ritsu/actions/runs/53146421222
[native-arm]: https://github.com/mkusaka/ritsu/actions/runs/53146425345
[cx12]: https://github.com/mkusaka/ritsu/actions/runs/53202344321
[cx3]: https://github.com/mkusaka/ritsu/actions/runs/53202355082
[ca12]: https://github.com/mkusaka/ritsu/actions/runs/53202365696
[ca3]: https://github.com/mkusaka/ritsu/actions/runs/53206259685
[rx12]: https://github.com/mkusaka/ritsu/actions/runs/53212278073
[rx3]: https://github.com/mkusaka/ritsu/actions/runs/53212835951
[ra12]: https://github.com/mkusaka/ritsu/actions/runs/53215047526
[ra3]: https://github.com/mkusaka/ritsu/actions/runs/53212839537
[ox12]: https://github.com/mkusaka/ritsu/actions/runs/53223561429
[ox3]: https://github.com/mkusaka/ritsu/actions/runs/53209166952
[oa3]: https://github.com/mkusaka/ritsu/actions/runs/53209769998
[oa12]: https://github.com/mkusaka/ritsu/actions/runs/53224296066
[tx12]: https://github.com/mkusaka/ritsu/actions/runs/53191748119
[tx34]: https://github.com/mkusaka/ritsu/actions/runs/53215453565
[tx5]: https://github.com/mkusaka/ritsu/actions/runs/53208136726
[tc1]: https://github.com/mkusaka/ritsu/actions/runs/53217369225
[tc2]: https://github.com/mkusaka/ritsu/actions/runs/53217373142
[ta12]: https://github.com/mkusaka/ritsu/actions/runs/53228181045
[ta3]: https://github.com/mkusaka/ritsu/actions/runs/53228541150
[ta45]: https://github.com/mkusaka/ritsu/actions/runs/53216383484
[cf3]: https://github.com/mkusaka/ritsu/actions/runs/53220864775
[cf12]: https://github.com/mkusaka/ritsu/actions/runs/53232090432
[cfa12]: https://github.com/mkusaka/ritsu/actions/runs/53239370220
[cfa3]: https://github.com/mkusaka/ritsu/actions/runs/53229433284
[mca]: https://github.com/mkusaka/ritsu/actions/runs/53239509002
[ba12]: https://github.com/mkusaka/ritsu/actions/runs/53240698142
[ba3]: https://github.com/mkusaka/ritsu/actions/runs/53213449387
[mx1]: https://github.com/mkusaka/ritsu/actions/runs/53248756468
[mx2]: https://github.com/mkusaka/ritsu/actions/runs/53248938093
[mx3]: https://github.com/mkusaka/ritsu/actions/runs/53215052852
[ax1]: https://github.com/mkusaka/ritsu/actions/runs/53252079960
[ax2]: https://github.com/mkusaka/ritsu/actions/runs/53252084047
[ax3]: https://github.com/mkusaka/ritsu/actions/runs/53217377396
[aa12]: https://github.com/mkusaka/ritsu/actions/runs/53258258965
[aa3]: https://github.com/mkusaka/ritsu/actions/runs/53230687501
[dx1]: https://github.com/mkusaka/ritsu/actions/runs/53249113282
[dx2]: https://github.com/mkusaka/ritsu/actions/runs/53249619510
[dx3]: https://github.com/mkusaka/ritsu/actions/runs/53216012226
[da12]: https://github.com/mkusaka/ritsu/actions/runs/53257928103
[da3]: https://github.com/mkusaka/ritsu/actions/runs/53226126272
[ia2]: https://github.com/mkusaka/ritsu/actions/runs/53254083452
[ia8]: https://github.com/mkusaka/ritsu/actions/runs/53255206216
[ia23]: https://github.com/mkusaka/ritsu/actions/runs/53223928208
[ia83]: https://github.com/mkusaka/ritsu/actions/runs/53224851387
[mpa12]: https://github.com/mkusaka/ritsu/actions/runs/53256939694
[mpa3]: https://github.com/mkusaka/ritsu/actions/runs/53225768847
[to-x1]: https://github.com/mkusaka/ritsu/actions/runs/53241127790
[to-x2]: https://github.com/mkusaka/ritsu/actions/runs/53245319421
[to-x3]: https://github.com/mkusaka/ritsu/actions/runs/53213843184
[to-a12]: https://github.com/mkusaka/ritsu/actions/runs/53252087723
[to-a3]: https://github.com/mkusaka/ritsu/actions/runs/53221058403
[ix2]: https://github.com/mkusaka/ritsu/actions/runs/53245324063
[ix2-other]: https://github.com/mkusaka/ritsu/actions/runs/53245865514
[ix8]: https://github.com/mkusaka/ritsu/actions/runs/53246042819
[ix8-other]: https://github.com/mkusaka/ritsu/actions/runs/53247737933
[ix23]: https://github.com/mkusaka/ritsu/actions/runs/53214057335
[ix83]: https://github.com/mkusaka/ritsu/actions/runs/53214469452
[ma1]: https://github.com/mkusaka/ritsu/actions/runs/53218742088
[ma2]: https://github.com/mkusaka/ritsu/actions/runs/53229603789
[ma3]: https://github.com/mkusaka/ritsu/actions/runs/53229977759
[qx12]: https://github.com/mkusaka/ritsu/actions/runs/53217742814
[qx3]: https://github.com/mkusaka/ritsu/actions/runs/53208860797
[qa12]: https://github.com/mkusaka/ritsu/actions/runs/53218547670
[qa3]: https://github.com/mkusaka/ritsu/actions/runs/53209011808
