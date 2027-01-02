# Isolated HTTP/2 upload and memory pilot

The [first pilot](https://github.com/mkusaka/ritsu/blob/795bfbbc/docs/http2-repair.md#six-host-pilot-verdict)
showed faster uploads and lower idle RSS but missed the 3% guard for cleartext
incremental parked-stream RSS. Do not adopt the bundle. Start at `4297a1fc`;
compare every product commit with the old native subject, its immediate
parent, and both matched Hyper arms. The successive deltas add only delivery
batching, table growth, then quiet-buffer reclamation. Also include the original
bundle for the allocation/RSS attribution, not as the candidate or duplicate.

## Ten-host verdict

[Hosted pilot 53300177220](https://github.com/mkusaka/ritsu/actions/runs/53300177220)
completed on five hosts per architecture. [Full Checks 53300176804](https://github.com/mkusaka/ritsu/actions/runs/53300176804)
passed on the measured revision `63360bf3`; correctness does not qualify a
performance change. The three trials stayed out of that train. Batching is
still a candidate: the upload CPU win is real, but the p99 guard lacked power.
The four-row table and quiet buffers are rejected as built. Pinned subjects
remain reproducible.

| Change (adjacent control) | Upload outcome | Resident / table outcome | Disposition |
| --- | --- | --- | --- |
| Batching (`8f4d2197` vs base) | Local ready replay 17 wakes, 17 signals, 16 grant writes, 129 reads/MiB. Hosted CPU median −15.5% clear / −5.1% TLS; p99 −6.5% / −1.1%, not calibrated. | Idle RSS medians 0.0% clear / −0.6% TLS; incremental parked −0.1% / +0.1%. | Retest batching with a guard that can decide; this is not a p99 miss. |
| Table (`bf136c90` vs batch) | CPU +0.3% clear / −0.3% TLS; p99 −1.4% / −0.1%, descriptive. | Idle RSS −10.8% clear / −7.7% TLS; incremental parked −0.3% / −1.3%. 484/1,936/12,100 requested table bytes at 1/16/100 slots, vs 12,100 fixed; no old block remains live in the local site census. | Reject the four-row start: clear duplex CPU reached +4.8%. |
| Quiet receivers (`2caeaba6` vs table) | CPU +0.2% clear / +0.5% TLS; p99 −0.4% / −0.3%, descriptive. | Idle RSS +0.25% clear / +0.08% TLS; immediate incremental parked +2.4% / +0.9%, with a calibrated clear host at +3.01%. Quiet requested bytes are not the immediate RSS guard. | Drop: no measurable idle RSS win and the original parked-memory guard still does not pass. |

Valid hosts below are x86-64/ARM64 (at least five of six valid pairs in the
reported adjacent comparisons). Same-binary calibration uses the entire
pair range, not the host median. The duplicate trial repeats the quiet
binary only; it cannot establish narrower noise for the other arms.

| Cell | Clear valid hosts | TLS valid hosts | Duplicate p99 within 3%, clear / TLS (all hosts) |
| --- | ---: | ---: | ---: |
| Small | 5/5 | 5/5 | 0 / 1 |
| 16 KiB reply | 5/5 | 5/5 | 0 / 0 |
| 1 MiB upload | 5/5 | 4/5 | 0 / 1 |
| Burst100 | 0/0 (not run) | 0/0 (not run) | — |
| Mixed | 5/5 | 5/5 | 0 / 0 |
| Duplex | 5/5 | 5/5 | 0 / 0 |
| Churn | 5/5 | 5/5 | 0 / 0 |
| Memory | 5/5 | 5/5 | n/a |

The hosted test builds shared a replay target; all six archived labels printed
the old 65-wake/65-signal serial control and the old 64/96-wake ready fixtures.
They are not six independent replay receipts for the new code. The 17/17 result
is the previous six-host replay and the isolated local replay, not a live wake
count. Use separate targets and require the new fixture marker on reruns. The
release executables were separately compiled and the timed upload results do
not come from the replay executable.

The following ratios are medians of paired host medians, not chained across
references. The complete tested candidate (`quiet`) still cost 1.095×/1.184×
cleartext CPU vs matched Hyper on Ritsu/Tokio and 1.069×/1.085× under TLS.
Upload p99 ratios were 1.006×/1.010× clear and 1.030×/1.042× TLS; p99 did not
have qualifying duplicate coverage. Versus old native, its CPU/p99 ratios were
0.846×/0.924× clear and 0.947×/0.981× TLS. These figures are not for the reverted,
merged tip. The checked x86-64 host 1 wire capture (eight cleartext MiB)
shows why **stream-credit feedback cadence** is the next cause to isolate:
batching brings positive reads from 160.4 to 129.4/MiB (both Hyper arms
133.5), but WINDOW_UPDATE stays at 32.1/MiB vs 18.9 on both Hyper arms,
including setup. Price how many separate credit publications and flushes
cause driver and peer turns after matching reads. Keep the 1 MiB connection
window and single-page progress; do not repeat eager grants or the dropped
Arc changes.

## Follow-up guard

Use ten independent free GitHub-hosted runners, five per architecture, with
stable 1.101.0. Keep the same checked replies, at least five of six valid
pairs per host, 500 µs paced launch-lag cutoff and 80% busiest peer-thread
cutoff. Burst100 remains in the dedicated gate. Compare batching to base and
both additional interventions to batching; compare candidate upload timing
to both Hyper runtimes. Duplicate the batch binary against itself on the
same hosts, with separate executions and the same pairing and validity rules.

For each cell and transport, take the median p99 ratio of its valid paired
rounds on each host, then report the median over hosts and a two-sided exact
95% sign-test interval for that median. Use sorted host ratios and the largest
rank `k` with `2 × P(Binomial(n, 0.5) < k) ≤ 0.05`; the endpoints are ranks
`k` and `n + 1 − k` (2 and 9 at 10 hosts, 6 and 15 at 20). Require ten valid
hosts before judging. An upper endpoint strictly below 1.03 passes, a lower
endpoint strictly above 1.03 misses, and all other outcomes are inconclusive.
The duplicate must itself pass this rule for the cell. Add balanced hosts up
to 20 total if inconclusive; do not substitute pooled requests or relax 3%.

Use costgate's fixed-clock Callgrind instructions, executed RMWs and counted
heap allocations and bytes in both recorded `h2-stream` cores and one added
native duplex and mixed window each. Recorded cells allow no growth beyond
the ledger tolerance against the matched base (and also compare each added
intervention to batching); new windows use zero tolerance against the matched
control until recorded. Keep each capture; unstable counts are inconclusive,
not a license to raise the tolerance. The 3% CPU, idle and incremental parked
RSS limits and the ready replay limits (20 wakes, 20 signals, 20 grant writes,
136 positive reads per MiB) stay in force. Keep separate replay targets and
require old and new fixture markers on the corresponding binaries.

The fixed dry windows run the actual native driver and mailbox with a scripted
socket on one measuring thread. Duplex alternates two input pages with one
output page; mixed keeps a parked sibling and serves a checked small reply
beside the upload on each turn. Connection setup, pre-opened handlers, and
validation of written frames are outside the measured window. These counts
complement live timing; they do not price listener admission, TLS or peer
scheduling. A local macOS ARM64 smoke found one extra duplex reallocation
and 16,393 more allocated bytes for batching; the Linux comparison must
report that metric rather than treating the upload CPU win as a waiver.

Dispatch `dissect.yml` with `group=h2-upload-guard` and
`hosts=[1,2,3,4,5]`. Keep raw per-host artifacts. If another cohort is needed,
use IDs 6–10 per architecture on the same harness commit and combine the
artifact directories with `python3 -B perf/h2_upload_guard.py summary HOSTS...`.
The interval is exact for each fixed sample size, not a simultaneous or
sequential confidence claim. Do not infer a pass from a missing receipt.

[Run 53320916748](https://github.com/mkusaka/ritsu/actions/runs/53320916748)
stopped at setup: both architectures printed the pinned base replay's 34
writes, not the expected 33. Before redispatch, use
`python3 -B perf/h2_upload_guard.py run bins results --smoke` on Linux with
the same separately built binaries. It checks one clear duplex round across
all seven arms and writes `smoke.jsonl`, which cannot qualify a host.

### Credit cadence

Use `h2` 0.4.21's threshold: pending credit reaches half the remaining
advertised window (integer division), or the window is spent. Keep each
window's trigger; sending a connection grant for every normal stream grant
would hide the cadence being tested. Put simultaneously due grants in the
same prefix, ahead of the next ready response when selection space permits.
Defer routine connection-only writes until another selection unless the
peer has less than one maximum DATA frame of room. Opening credit, discards
and a stalled stream are not deferred. This changes selection, not credit
conservation, the 1 MiB/65,535 B limits, or the h2spec recovery paths.

## Follow-up verdict

All ten hosts (five x86-64 and five ARM64) completed [run 53326911689](https://github.com/mkusaka/ritsu/actions/runs/53326911689)
at `cc84718b`. **Reject all three arms on exact costs.** There is no reason to
spend the second cohort on unresolved tails: ten more hosts cannot reverse
an exact byte miss on ten independent boots. The branch returns to the
native base implementation; no pilot ceiling is lowered or raised.

| Arm | Exact miss | What improved |
| --- | --- | --- |
| `d64f8e84` batching | Duplex **+1 reallocation and +16,393 allocated B** versus base, on all 30 captures on each arm (three per host); allocation count unchanged. New windows allow zero growth. | x86-64 duplex −13,988 instructions / −65 RMWs; mixed −96,515 / −82. Upload CPU fell on both architectures and transports. |
| `4d089791` batching + cadence | Same duplex bytes vs base; independently **+3,821 x86-64 mixed instructions** vs batching (zero tolerance), despite −8,451 duplex instructions. | Clear upload CPU/p99 fell further vs batching; x86-64 idle RSS was +6.65% clear / +3.63% TLS vs base, so cadence did not clear the memory guard either. |
| `62926331` batching + 16 rows | Same duplex bytes vs base; independently **+160 x86-64 / +176 ARM64 `h2-stream` instructions** in both cores vs base (zero tolerance, total per 16 streams). x86-64 mixed also adds 49 vs batching. | Idle RSS −7.54% / −4.59% clear/TLS on x86-64, −8.37% / −4.46% on ARM64; incremental parked RSS −0.90% to −1.30%. |

All tested variants matched base allocation counts and mixed allocated bytes.
The stream counts for batching and cadence were unchanged where stable;
ARM64 instructions and RMWs fluctuated within the three launches on all
five duplex and mixed hosts, so neither unit provides an ARM64 exact pass.
The byte and reallocation receipts were stable on both architectures.
The dry counted windows exercise native clear scripted I/O, not TLS or
Hyper. The ready replay on all hosts for all three variants remained
17 wakes, 17 signals, 16 writes and 129 positive reads/MiB.

### p99 guard by cell

Ratios are candidate/control, median `[exact sign-test interval]`. Pool the
independent host medians, not requests. Valid hosts are 5/5 (x86-64/ARM64)
except where shown. A missing interval cannot decide against 1.03. Only the
bold duplicate cells establish power; among the candidate/base comparisons,
only 16 rows on small TLS then clears the p99 bound. The other tails remain
inconclusive, not misses. Burst100 was not run.

| Cell | Duplicate/batch | Batch/base | Cadence/base | 16 rows/base |
| --- | --- | --- | --- | --- |
| Small clear | 1.0165 [0.9701, 1.0709] | 0.9958 [0.9658, 1.0225] | 1.0045 [0.9708, 1.0422] | 0.9952 [0.9589, 1.0239] |
| Small TLS | **0.9966 [0.9686, 1.0078]** | 1.0096 [0.9913, 1.0307] | 1.0112 [0.9840, 1.0355] | **1.0026 [0.9865, 1.0239]** |
| Reply 16 KiB clear | 1.0405 [0.9930, 1.0790] | 0.9696 [0.9281, 0.9933] | 0.9822 [0.9456, 1.0655] | 0.9750 [0.9448, 1.1657] |
| Reply 16 KiB TLS | 1.0032 [0.9444, 1.0309] | 0.9956 [0.9649, 1.0293] | 0.9920 [0.9588, 1.0065] | 0.9952 [0.9403, 1.0453] |
| Upload clear | **0.9953 [0.9614, 1.0063]** | 0.9506 (4/5) | 0.8902 (4/5) | 0.9394 (4/5) |
| Upload TLS | 0.9973 (3/5) | 0.9819 (3/5) | 0.9581 (3/5) | 0.9888 (3/5) |
| Mixed clear | 0.9958 [0.8791, 1.2300] | 0.9972 [0.9544, 1.0662] | 0.9875 [0.9087, 1.0872] | 0.9929 [0.9413, 1.2317] |
| Mixed TLS | 1.0174 [0.9778, 1.0504] | 1.0038 [0.9750, 1.1281] | 0.9938 [0.9351, 1.0556] | 1.0255 [0.9556, 1.0976] |
| Duplex clear | 1.0122 [0.9903, 1.0718] | 0.9734 [0.9395, 1.0844] | 0.9900 [0.9611, 1.0857] | 1.0098 [0.9615, 1.1335] |
| Duplex TLS | 0.9997 [0.9754, 1.0305] | 0.9956 [0.9484, 1.0166] | 0.9861 [0.9623, 1.0610] | 0.9940 [0.9142, 1.0135] |
| Churn clear | 0.9769 [0.9018, 1.0604] | 1.0143 [0.9773, 1.1487] | 0.9928 [0.9331, 1.0254] | 1.0026 [0.9651, 1.1198] |
| Churn TLS | **0.9914 [0.9693, 1.0138]** | 0.9803 [0.9544, 1.0424] | 1.0038 [0.9660, 1.0317] | 0.9983 [0.9668, 1.0465] |

Cadence/batch did clear the paired p99 bound for clear upload (0.9461
[0.8896, 0.9919]) and small TLS; 16 rows/batch also cleared small TLS.
Neither result overrides the exact or other-cell guards.

### Upload gaps to Hyper

Per-architecture medians of paired CPU / p99 ratios, with valid hosts in
parentheses. Five hosts per architecture cannot qualify a 10-host sign
interval. The clear candidate/Hyper pairs had all ten hosts, but every
p99 interval overlapped 1.03, including cadence versus Hyper/Ritsu
[0.9828, 1.0476] and Hyper/Tokio [0.9854, 1.0722]. TLS had at most nine
valid hosts for these comparisons, so there is no qualifying interval.

| Architecture | Transport | Arm | Native base | Hyper/Ritsu | Hyper/Tokio |
| --- | --- | --- | --- | --- | --- |
| x86-64 | Clear | Base | — | 1.3188 / 1.1994 (4) | 1.3569 / 1.2095 (4) |
| x86-64 | Clear | Batch | 0.8687 / 0.9362 (4) | 1.1265 / 1.1023 (5) | 1.1684 / 1.1106 (5) |
| x86-64 | Clear | Cadence | 0.8092 / 0.8524 (4) | 1.0587 / 1.0221 (5) | 1.0963 / 1.0223 (5) |
| x86-64 | Clear | 16 rows | 0.8693 / 0.9328 (4) | 1.1304 / 1.0954 (5) | 1.1602 / 1.1128 (5) |
| x86-64 | TLS | Base | — | 1.0671 / 1.0638 (4) | 1.0682 / 1.0645 (4) |
| x86-64 | TLS | Batch | 0.9715 / 0.9777 (3) | 0.9807 / 1.0154 (3) | 0.9854 / 1.0411 (3) |
| x86-64 | TLS | Cadence | 0.9294 / 0.9843 (3) | 1.0018 / 0.9865 (3) | 1.0080 / 0.9927 (3) |
| x86-64 | TLS | 16 rows | 0.9864 / 0.9934 (3) | 1.0018 / 1.0547 (3) | 1.0034 / 1.0749 (3) |
| ARM64 | Clear | Base | — | 1.2430 / 1.1103 (5) | 1.3630 / 1.0823 (5) |
| ARM64 | Clear | Batch | 0.9281 / 0.9615 (5) | 1.1256 / 1.0850 (5) | 1.2270 / 1.0234 (5) |
| ARM64 | Clear | Cadence | 0.8706 / 0.8902 (5) | 1.0891 / 0.9977 (5) | 1.2072 / 0.9921 (5) |
| ARM64 | Clear | 16 rows | 0.9155 / 0.9394 (5) | 1.1340 / 1.0361 (5) | 1.2452 / 1.0261 (5) |
| ARM64 | TLS | Base | — | 1.1090 / 1.0339 (5) | 1.0984 / 1.0495 (5) |
| ARM64 | TLS | Batch | 0.9522 / 0.9861 (5) | 1.0601 / 1.0354 (5) | 1.0553 / 1.0248 (5) |
| ARM64 | TLS | Cadence | 0.9342 / 0.9424 (5) | 1.0392 / 0.9781 (5) | 1.0328 / 1.0168 (5) |
| ARM64 | TLS | 16 rows | 0.9473 / 0.9875 (5) | 1.0496 / 1.0355 (5) | 1.0382 / 1.0119 (5) |

The retained base's pooled upload CPU gap to Hyper/Ritsu and Hyper/Tokio
is +29.5%/+36.3% clear and +10.9%/+9.8% TLS. The corresponding p99 gaps are
+11.2%/+10.2% clear and +3.4%/+6.2% TLS, descriptive only (9 valid hosts).
These are measurements of the pinned base, not of the merged morning tip.
In clear wire captures on both architectures, cadence leaves the batch's
32.125 WINDOW_UPDATEs/MiB unchanged versus 18.875 for either Hyper arm.
All three arms read about 129.4 times/MiB versus 133.5 for both Hyper arms
and 160.4–160.5 for base. First attribute the extra 16,393 B duplex growth
before retesting batching; do not treat cadence's CPU saving as evidence
that it removed WINDOW_UPDATEs.

## Next upload experiment after the new core lands

Defer upload timing and new I/O changes until the new core lands: wake,
readiness and scheduling costs must be measured on the runtime we would
ship. The separate batching repair (`18be0870`) stays on the branch as
**counts pass, timing open**, not adoption. [Exact run 53335934805](https://github.com/mkusaka/ritsu/actions/runs/53335934805)
passed three captures per arm on one free host per architecture. Both cores'
`h2-stream` windows, native duplex and native mixed had no growth in
allocations, reallocations, bytes, RMWs or syscalls. Duplex stayed at 34
allocations, zero reallocations and 524,848 B on both architectures. x86-64
instructions/RMWs fell by 35,172/95 in duplex and 92,853/82 in mixed;
ARM64 ranges were disjoint in the same direction. x86-64 `h2-stream`
instructions retained the base's warnings against the recorded values;
ARM64 `h2-stream` instructions are report-only. One host per architecture
is a paired screen, not ledger recalibration. No limits changed.

**Measured** cleartext medians per MiB from the ten archived hosts
(`53326911689`, amortized setup). Opening grants are excluded from the last row.

| Metric | Native | Batch | Hyper/Ritsu | Hyper/Tokio |
| --- | ---: | ---: | ---: | ---: |
| DATA frames | 96 | 81 | 81 | 81 |
| Positive reads | 160.4 | 129.4 | 133.5 | 133.5 |
| Bytes per positive read | 6,544 | 8,111 | 7,860 | 7,860 |
| EAGAIN | 2 | 34 | 18 | 9 |
| Socket writes | 34.5 | 17.5 | 18.3 | 18.3 |
| Total socket calls | 197 | 181 | 170 | 161 |
| Stream / connection updates | 31 / 2 | 16 / 16 | 16 / 2.75 | 16 / 2.75 |

**Measured:** native spends +241/+319 µs/MiB clear and +152/+131 TLS versus
Hyper/Ritsu and Hyper/Tokio (paired host deltas); batching leaves +110/+185
clear. The extra 13.25 updates on batch are **connection**, not stream,
grants: D14 returns both at a stall, sharing 16 grant writes. The replays
count 65 paced wakes/signals, 66 handler polls and 205 mailbox locks;
split-input delivery can wake 96 times, versus 17 on ready batching. An
extra payload pass cost 2.6–3.9% in earlier tests. Older CPU profiles are
not additive attribution. **Inferred:** roughly 128–192 versus 34 task
switches, 256 budget and 128 Arc RMWs for 64 charged pages before signal
swaps and locks, and roughly 243 Hyper acquisitions. Live wake/RMW counts
and DATA parse cost remain **unverified**.

**Measured allocation site:** duplex read-ahead takes 34 bytes: two 13-byte
WINDOW_UPDATEs followed by eight header bytes. The old codec saves those
eight, misses the direct DATA path, and `Input::collect` grows its `buf` at
`self.buf.reserve_exact(h.len)` in `crates/ritsu-http-proto/src/h2/frame.rs:280`
(15 B to 16,393 B for a 16 KiB payload). A local site probe found one such
growth in the first of both two and four 16-turn windows on a single
connection; later windows reuse it, and mixed never hits this site. The
repair completes that header in the already allocated wire page, preserving
Pending, the read deadline, and the connection's original allocation.

**Unverified design:** `readv([remaining validated DATA, next 9-byte header])`
on TCP using the existing vectored socket primitive, scalar fallback on TLS
and other transports, and no wait to fill either slice. The batch traces
have 64 tiny 34-byte reads/MiB and 47 large/34-byte/large sequences/MiB;
the optimistic model is about 85 rather than 164 receive attempts/MiB, not
a CPU prediction. Preserve 65,535 B / 1 MiB windows, D14, charged 16 KiB
pages, 16 MiB connection cap, turn limits, cancellation and separate
handlers. Extend the wire link for concatenated prefixes and short reads;
keep refund proofs and the existing kernel-readiness assumption. Use the
polling, split and borrowed transports and the H2 wire/driver/ledger paths;
any new default-scalar trait method needs API review.

**Falsifier:** after the new core lands, on one free x86 host check eight
reconciled MiB with `perf/h2_attribution.py` against repaired batching.
Reject above 100 receive attempts/MiB or 20 wakes, signals or grant writes,
or for any exact growth; then require at least 6% untraced clear CPU savings
before expanding. No structural floor or TLS gain is established.

**Timing instrument (unverified):** nearest-rank p99 of 32 uploads is the
maximum; the old duplicate passed only 3/12 cells. Use adjacent randomized
AB/BA, independent A/A processes, at least 10,000 warmed completions per arm
per window, seven pairs and up to 20 independent free hosts (10/ISA). Keep
peer cuts, scheduled arrivals, planted slowdown, host sign intervals and
the 3% adoption guard. Screen CPU/MiB and fixed-threshold exceedance rates;
if duplicate power is still insufficient, p99 remains undecided. Do not
pool requests for confidence intervals.

Stop Arc microtrials, eager credit or new credit heuristics, table/RSS
bundles, and further timing after an exact miss.

## Fixed criteria

- Use stable 1.101.0; require exact replies and at least five of six valid
  pairs per host. Keep the 500 µs p99 launch-lag and 80% peer-thread cuts.
  Use five free hosted machines per architecture, three peer workers in
  unpaced cells, the reserved pacer core in mixed, and duplicate final binaries. Do not infer server p99 when peer pacing fails.
- Target at most 20 ready-peer handler wakes, 20 driver signals, 20 grant
  writes and 136 positive reads/MiB; retain the single-page progress control
  and the 1 MiB receive grant. Compare uninstrumented CPU and p99 of the
  1 MiB upload in cleartext and TLS to native and both Hyper runtimes.
- Keep the 3% bar for other cells, including idle and incremental parked
  memory. Measure total held memory as additional evidence, not a new guard.
  Duplicate spread crossing the bound is inconclusive. Burst100 belongs to
  the dedicated gate while the hosted peer cannot meet the existing lag cut;
  the remaining quick cells retain their original scripts.

## Batching

Bounded ready-only delivery is the first arm: it does not change input-buffer
retention or reserve the protocol stream table differently. It keeps one
notification per reader for the ready batch, no waiting to fill a batch, and
keeps paired credit inside the output-selection limit. The original bundle's
17 wakes and 17 signals/MiB motivate this arm, not a standalone timing claim.

## Table growth

The second arm starts with four rows (480 B) and four order bytes, reaches
1,920 + 16 B at 16 streams and caps at 12,000 + 100 B at 100. Report the
current live classes at each depth. A previous size class returning to the
allocator is not a live table allocation; distinguish it from resident pages.
Admission continues to charge for the worst case.

## Quiet receivers

The original TLS census returned the 16,384 B HTTP/2 page and the 18,432 B
TLS receiver (34,304 B over their two quiet allocations) when 16 streams
parked. Their return and the 1,452 B table growth account for the observed
roughly 35.8 kB/connection increase in the *idle-to-held requested-byte delta*
relative to base. Both native arms still allocated 6,560 B per guarded handler.
This identifies the TLS heap transition, not the cause or allocator classes
of the separate cleartext RSS loss.

The third arm trims empty receive windows after a second without positive
input even when handlers are parked. Neither a live handler nor its unread
mailbox pages are modified. A partial frame still pins its bytes, an empty
TLS window can be replaced without losing records, and regrowth copies only
the collected DATA prefix to a fresh zeroed page. The borrowed-stream
forwarding test exercises the new hint rather than excluding it from the
trait census. Compare immediate and quiet held plateaus, so that recovering
quiet memory cannot hide a regression while receiving. The one-second cutoff
uses the existing driver patrol; it does not add a sleep before reading.

## Allocation and pilot receipts

The diagnostic overlays the `scopebudget` heap implementation from
`b14fb5b6`, collecting stacks only for blocks still live instead of keeping a
bounded sample of historical sites. It reports exact requested sizes, usable
allocator classes, and block counts by allocation stack. The live ledger is
locked while observing the usable class; previous reallocations are not live
blocks. It fails on missing stacks or totals that do not reconcile. Both
limits remain: allocator-owned freed pages are not live classes, and FFI
allocations outside the Rust allocator are not in the ledger.

Use fresh processes with four connections per transport at 1, 16, and 100
parked streams per connection. The peer has verified each stream's first
4 KiB duplex reply before the immediate held snapshot, and checks remaining
records and trailers after the quiet snapshot. `heap.jsonl` includes empty,
idle, held, quiet held and drained snapshots. Uninstrumented runs use 32
connections and 16 streams for the resident guard, and record paired CPU,
p99 and throughput for the remaining quick cells. Wire counts are separate.
One fixture, compiler, and peer build are used throughout. On the branch:

```sh
gh workflow run dissect.yml --ref perf/http2-upload-2 -f group=h2-upload-2
```

## Arc pilot results

Imported as documentation only from [`8b7810da`](https://github.com/mkusaka/ritsu/commit/8b7810da).
[Run 53301811041, job 165069127343](https://github.com/mkusaka/ritsu/actions/runs/53301811041/job/165069127343)
completed on hosted x86-64 (EPYC 7763, Rust 1.101.0). Each range is the
minimum and maximum across three paired deltas of 64 minus 32 verified
uploads, against the preceding arm. Positive is more work. The two labels
for the unchanged baseline quantify noise, not a product change.

| Trial | Arc increments | RMWs | Instructions | Allocations | Requested bytes | Decision |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Base duplicate | −263 to +456 | −597 to +46 | −52,269 to +14,037 | −4 to 0 | −552 to +424 | Control |
| Nonblocking join (`cf006515`) | −77 to +165 | −448 to +881 | −244,146 to +43,841 | −6 to −1 | −616 to −32 | Drop: RMW regression and no stable saving |
| Cancellation reuse (`8d658c2f`) | −311 to +51 | −947 to −193 | −54,189 to +148,352 | 0 to +2 | 0 to +488 | Drop: instruction regression despite fewer RMWs |
| Inline handler (`e9e35958`) | −262 to +272 | −1,227 to +218 | +111,870 to +221,192 | −33 to −30 | −3,872 to −3,341 | Drop: allocation win trades for more instructions and stack |
| Retained mailbox wait (`ca2b760f`) | −134 to +32 | −650 to +317 | −297,862 to +32,984 | 0 to +4 | −424 to +128 | Drop: inconsistent, with instruction and allocation increases |

Only the inline cut was profiled for layout and live heap, against its
immediate parent. The actual spawned future grew from 464 B to 6,896 B
on both transports; the old 6,560 B inner handler future moved into it.
The largest captured handler spawn-path frame grew from 1,320 B
(`JoinSet::spawn`) to 14,104 B (`Spawner::spawn_observed`), and its guarded
poll frame grew from 24 B to 536 B. These are static frames, not peak stack
usage. Requested quiet-held heap minus idle fell by 120 B per stream
at 1, 16 and 100 streams per connection on both transports; usable live
heap fell by 104–121 B per stream. This is a live-memory improvement, not
an RSS or latency result. It does not offset the consistent instruction
regression. No trial is active at the branch tip; no CPU/p99 pilot or
new full Checks were dispatched for those trials.
