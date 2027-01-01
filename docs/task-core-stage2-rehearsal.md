# Stage 2 fault-finding rehearsal

The immutable subject is
`a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c`.
These are [rehearsal observations](task-core-swap-checks.md#stage-2-fault-finding-rehearsal),
not replacement verdicts. Use the actual checkout and compiler receipts in
all linked run artifacts. Keep original and revised-harness artifacts separate.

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
The next x86-64 control trial should isolate the pacer from the client I/O worker on the available second client CPU without spending the
90% CPU budget twice. Closed cells still need client headroom without
changing lanes, workload or placement isolation.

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

## Connection memory and existing counts

On x86-64 [host 1](https://github.com/mkusaka/ritsu/actions/runs/53196283564)
and [hosts 2–3](https://github.com/mkusaka/ritsu/actions/runs/53206271453) supplied
all five rounds at 2 and 8 workers. All 24 workload cells (four transports ×
three connection counts × two worker counts) reconciled accepted/closed
connections and returned their socket inventory at both drains, with no
extra tasks, timers or body charges. No candidate heap or RSS slope with a
positive present reference exceeded 1.10× present by the median of paired
host ratios. The exact subject's separate x86-64 counts put a trivial sleeping
candidate task at 112.8 requested bytes versus 185.2 present and 128.0 Tokio,
below the 256-byte bound. Neither the count nor a clean connection drain
excludes a leak on a different workload.

## First overload census host on each architecture

The two completed host-3 jobs ([x86-64][ox3], [ARM64][oa3]) both rejected
both planted leaks. Each offered-load level checked five rounds and six
cycles per arm. Candidate recovery always took at most 5.020 s; the largest
across all arms was 5.027 s, against the 20 s limit. Candidate drain
inventories had seven descriptors and zero tasks, timers or charged bytes;
present had twelve descriptors and Tokio seven. Candidate free allocator
pages reached 24.64 MiB, which is neither a retained live allocation nor a
failure of the adjusted RSS limit. One host per architecture does not give
an overload verdict. The separate arrival-rate overload remains distinct.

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
[ox3]: https://github.com/mkusaka/ritsu/actions/runs/53209166952
[oa3]: https://github.com/mkusaka/ritsu/actions/runs/53209769998
