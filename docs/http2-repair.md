# HTTP/2 upload and idle TLS repair pilot

This is a candidate against measuring revision `62b76642`. It does not change
`unstable-h2`, the default stream window (65,535 B), the 1 MiB connection grant,
or the 100 protocol-stream and listener admission limits. It is not an
adoption verdict. The separate listener follow-up at `aaa11997` overlaps
`h2/driver.rs`, `h2/acceptance.rs` and `scripts/http-links.py`; keep its open-head
accounting and rejection behavior when joining the changes. The repair does
not consume or replace that lane's `api.rs`, `mail.rs` or header policy.

## Six-host pilot verdict

Do not adopt the combined candidate. [Run 53290346891](https://github.com/mkusaka/ritsu/actions/runs/53290346891)
completed on six GitHub-hosted machines on stable 1.101.0. The measured bundle
misses the 3% incremental parked-stream RSS guard; burst has no qualifying
hosts, and most p99 duplicates are wider than 3%. No arm toggles just one
repair. Keep the three changes open as separate candidates, not three
adoptions or three disproved mechanisms.

| Change | Evidence | Disposition |
| --- | --- | --- |
| Batch delivery and grants | All six ready-peer replays hit 17 handler wakes, 17 driver signals, 16 grant writes, and 129 reads per MiB. The page-at-a-time control stays at 65 wakes/signals. Reconciled cleartext socket reads were 129.4–131.4/MiB versus base 160.4–160.8 and Hyper/Ritsu 133.5–133.8, within 5% on all six. The trace did not count live handler wakes. | Not decidable alone: the bundle improves upload CPU but does not clear other-cell p99 and lacks a paired Hyper/Tokio arm. |
| Idle receive buffers | On all six TLS heaps the 16,384 B H2 and 18,432 B TLS allocations leave the idle plateau and two 256 B allocations replace them: 34,304 fewer requested bytes per connection at these two sites. Both full buffers are back with 16 parked streams. | Not decidable alone: heap mechanism confirmed, standalone RSS and timing guard not tested. |
| Growing stream table | All six TLS heaps show 12,000 + 100 B for the fixed row and order vectors versus 480 + 4 B after one stream and 1,920 + 16 B at 16 parked streams. The latter capacity survives drain, as intended. `live_storage_starts_small_and_stops_at_the_stream_limit` checks the 100-row cap; there is no 100-stream live heap plateau in this pilot. | Not decidable alone: per-site saving confirmed, standalone timing and the growth transient not measured. |

### Valid hosts and paired upload results

Counts are x86-64/ARM64, out of 3/3, with at least five valid head/base
pairs on the host and checked replies. The same host counts hold for
head/Hyper-Ritsu and duplicate/head. The columns marked “calibrated” also
require every same-binary duplicate ratio to stay between 0.97 and 1.03 for
all reported metrics in that cell; a host with valid pairs can still be too
noisy to judge. All valid pairs are included in the descriptive ratios below.

| Cell | Clear valid | TLS valid | Clear calibrated | TLS calibrated |
| --- | ---: | ---: | ---: | ---: |
| Small | 3/3 | 3/3 | 0/2 | 0/2 |
| 16 KiB reply | 3/3 | 3/3 | 0/0 | 0/0 |
| 1 MiB upload | 2/3 | 1/3 | 0/0 | 0/1 |
| Burst100 | 0/0 | 0/0 | 0/0 | 0/0 |
| Mixed | 3/3 | 3/3 | 0/0 | 0/0 |
| Duplex | 3/3 | 3/3 | 0/0 | 0/0 |
| Churn | 3/3 | 3/3 | 0/0 | 0/1 |
| Memory | 3/3 | 3/3 | 2/3 | 1/3 |

Burst misses the 500 µs peer launch-lag cut; incomplete upload pairs miss the
80% busiest-peer-thread cut. Do not infer server latency from either gap.
Ratios below are min / median / max of within-host paired medians (lower is
better). The paired bundle is not an isolated intervention: it includes the
concurrent main merge. The regular build has no test-clock feature; even so,
use a common parent for the next per-change measurements.

| Upload | Valid x86/ARM | CPU vs base | p99 vs base | CPU vs Hyper/Ritsu | p99 vs Hyper/Ritsu | Hyper/Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Clear | 2/3 | 0.810 / 0.837 / 0.875 | 0.899 / 0.911 / 0.942 | 1.162 / 1.198 / 1.207 | 1.003 / 1.028 / 1.096 | Not run (0/0) |
| TLS | 1/3 | 0.937 / 0.948 / 0.950 | 0.960 / 0.969 / 0.996 | 1.056 / 1.062 / 1.224 | 0.962 / 0.975 / 0.994 | Not run (0/0) |

The cleartext CPU win over native is larger than the duplicate spread; the
TLS CPU win also clears all four valid hosts' duplicate CPU ranges. For p99,
0/5 cleartext and 1/4 TLS hosts pass duplicate calibration; the medians are
observations, not guard passes. Other than burst, all non-upload timing
cells clear the 3% bound in their **host medians** for CPU and throughput
(not always in the pair ranges). p99 medians cross it, for example +21.8% on
one clear mixed host and +3.6–9.2% on all three ARM64 TLS reply hosts. Those
cells' duplicate p99 also crosses 3%; neither clear the guard nor attribute
the full p99 move to this patch.

### Resident memory and the parked-stream guard

All six hosts have six resident-memory pairs per transport. These are ranges
of host medians, in KiB, except for ratios. The idle RSS result is calibrated
on all six hosts for each transport (the full memory-cell counts above also
require private and incremental-stream calibration).

| Transport | Idle RSS per connection, base → head | Idle head/base | Idle head/Hyper-Ritsu | Incremental parked-stream head/base | Total RSS per connection with 16 streams, head/base |
| --- | --- | --- | --- | --- | --- |
| Clear | 27.6–28.1 → 24.8–24.9 | 0.880–0.898 | 1.065–1.070 | 1.040–1.051 | 1.017–1.025 |
| TLS | 47.4–48.3 → 43.9–44.4 | 0.912–0.931 | 1.465–1.511 | 1.019–1.049 | 0.995–1.021 |

Cleartext incremental parked-stream RSS misses the 3% guard on all six
hosts; every head/base pair is +3.9% or worse and duplicate RSS stays within
0.4%. TLS also misses on some calibrated hosts. A lower idle baseline makes
incremental memory appear larger when input storage returns under load;
the absolute held plateau (`idle + 16 × increment`) does not show the same
loss. Keep the original metric rather than replacing the guard after the
fact. The TLS allocation census reports about 69.5–71.7 kB requested per
idle connection at base, 23.9–25.8 kB at head and 41.7 kB for Hyper/Ritsu;
this is not RSS. It also confirms 512 live 6,560 B guarded handler allocations
at the held plateau on both native arms. Linux has the same 272 B exchange,
1,280 B minimal read future, 5,712 B bare handler, and 1,616 B recordless
handler layouts as macOS. The Linux guarded-minus-bare delta is 848 B for
this revision and compiler; it includes wrapper/layout state, not a
standalone `Exchange` cost.

### Checks and the Arc follow-up

[Full Checks for the repair](https://github.com/mkusaka/ritsu/actions/runs/53290347178)
failed the borrowed-stream forwarding census on stable, Ohm and Windows: it
expects `PollRead::relax_read_buffer` but the probe does not call it. Test the
new forwarding method if the idle-buffer change comes back; do not remove
it from the census.

`perf/h2-arcs` at `13a22190` changes nonblocking join probes, cancellation
registration, handler storage, and the lifetime of the mailbox wait. The
no-op join waker is used only on paths that keep driving, not the actual
park; the child completion still queues its key. The retained cancellation
ticket checks the sticky flag under the original lock and clones a changed
waker outside it. The retained mailbox wait is safe only for its single
consumer and must still be polled before a real park. Do not merge the
stack. [Its Checks](https://github.com/mkusaka/ritsu/actions/runs/53296946085)
show the inherited forwarding failure plus two new blockers: the standalone
H2 driver fixture no longer uses the shared boxed `guarded` helper and fails
`-D dead-code`; the new cancellation test's atomic wake counter trips
proof coverage and atomic review in quick, GenMC and atomic-cuts. Scope the
shared fixture import or helper, and use an existing non-atomic wake recorder
for the sequential test or review the new test sites explicitly.

[Arc counts](https://github.com/mkusaka/ritsu/actions/runs/53296942435) have no
artifacts in the inspection snapshot. The current 16,385 B echo and 32/64
slopes can establish site-count changes, not live CPU or retained memory.
After green Checks, measure each of the four commits against its immediate
parent and recheck useful ones alone on the eventual accepted base. Keep
same-binary controls and paired hosted x86-64/ARM64 with both matched Hyper
arms; include clear and TLS 1 MiB uploads, validated paced burst/mixed and
request churn. Exercise ready and just-after-probe joins, changed-waker
cancellation and a selected mailbox permit across I/O/join wakes through a
real park. For the inline handler measure allocation and large moves at
spawn, task size, worker stack and parked RSS at 1/16/100 streams; a missing
box is not a saving if it moves into a larger retained task. Use uninstrumented
CPU/p99 and the unchanged 3% guard before proposing any merge.

## Predictions and cuts

- The ready-peer 1 MiB replay must make at most 20 handler wakes, 20 driver
  signals and 20 grant writes, with at most 136 positive reads. A deliberately
  page-at-a-time peer has no batching opportunity: it must still deliver its
  first page without a second page, timer or larger receive window.
- The planned live comparison repeats the eight quick cells for both cleartext
  and TLS, on three free x86-64 and three free ARM64 hosts. Rotate base, head,
  same-binary duplicate and matched Hyper on Ritsu for six rounds per cell. Use
  the same peer binary and the existing 500 µs launch-lag and 80% peer-thread
  cuts. Report min/median/max for at least five valid pairs per host and don't
  borrow pairs across hosts. Use the same-binary spread to identify inconclusive
  differences, not to subtract noise. ARM64 pilot runners, if used separately,
  are diagnostic only.
- The starting gaps were about 1.30× matched Hyper upload CPU and 1.65× matched
  Hyper idle TLS RSS. Require upload CPU and idle TLS RSS to fall versus the
  measuring build; expect successful socket reads within 5% of matched Hyper.
  No other cell may lose more than 3% in CPU, p99, throughput or applicable
  residency. If the duplicate crosses 3%, the cell is inconclusive rather than
  a pass. Exclude peer-bound cells rather than judging their server p99. Missing
  cells or either architecture leave adoption open.

## Replay and layout results

The ready-peer replay recorded **129 positive reads, 17 handler wakes, 17
signals, 16 grant writes and 32 WINDOW_UPDATE frames per MiB**. The first
read-ahead trial with only one byte beyond the header still needed 145 reads;
short remainders could require a second read for the following header. The
page-at-a-time control still needed 65 wakes and signals, but went from 34 to
33 writes. Its peer offers no second ready page; do not use that trace as a
live wake-rate forecast.

On macOS ARM64 with Rust 1.101.0, `future-sizes` reports 272 B for the
`RequestExchange` value, 1,280 B for a minimal future retaining that exchange
across a one-byte read, and 5,712 B for the fixture handler. Substituting a
zero-length record in the same fixture reduces it to 1,616 B, so 4,096 B is
attributable to the benchmark record array. The 1,616 B is not just the exchange:
it includes the fixture's remaining suspension state. The guarded allocation is a separate measurement; see the
[Linux layout and heap comparison](#resident-memory-and-the-parked-stream-guard).

## Mechanism and evidence

The driver consumes already-ready DATA before notifying each live mailbox once.
It stops at Pending or a work limit; it never waits for a larger batch. The
limit is 32 input frames and at most 12 page-processing attempts. A batch can
read up to 80 KiB with one completed field block, or 32 KiB with two; output
keeps its 32 selections and 96 KiB limit. A full-field-block turn is not an
upload batching opportunity. A small read after a DATA frame can include the
next header and a short window remainder; a directly collected large page is
handed off with its charge, without copying the finished page. Connection and
stream grants may share the write after consumption when no control is waiting,
and both still spend a selection. Resets and deadline processing are unchanged.

After a second without input and without live rows, H2 can exchange its 16 KiB
receive page for 256 B. It stays compact across small requests and restores the
page on a full compact read or when a collected frame needs it. TLS uses the
same 18 KiB-to-256 B transition as the existing idle experiment, only when its
ciphertext window is empty. The protocol table starts with four rows, grows
with demand to 100 and retains capacity across requests. Admission continues
to reserve the full worst case; these are requested heap savings, not new
server seats or additive RSS attributions.

Verus links check the receive slices, held pages and notification marker for
its own stream. Executable replays exercise readiness, reset, cancellation,
unread holders and the bounded stream table; they are not scheduler counts.
The successful-byte capture in the pilot reconciles wire DATA before reporting
live read counts. Memory snapshots wait for the existing patrol to pass the
quiet period and use the allocation/site meter from `exp/memory-assert`
(`be698377`) in a separate instrumented executable. The meter's site list is
historical and capped; the live census is requested bytes by allocation size.
Neither measures allocator-owned slack or RSS. The `future-sizes` command
separates the benchmark's record array from the `RequestExchange` value and
the rest of the async layout; the guarded allocation in the original attribution
also includes its driver wrapper.

Reproduce the replay with `cargo +1.101.0 test --locked -p ritsu-http --lib
upload_counts -- --nocapture`. Dispatch the hosted pilot with
`gh workflow run dissect.yml --ref perf/http2-upload -f group=h2-repair`.
Its artifacts record
revisions, compiler, host topology, paired raw cells, live socket capture,
heap plateaus and future sizes. Do not use instrumented runs for CPU timing.
