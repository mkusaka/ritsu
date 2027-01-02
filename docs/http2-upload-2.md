# Isolated HTTP/2 upload and memory pilot

The [first pilot](https://github.com/mkusaka/ritsu/blob/795bfbbc/docs/http2-repair.md#six-host-pilot-verdict)
showed faster uploads and lower idle RSS but missed the 3% guard for cleartext
incremental parked-stream RSS. Do not adopt the bundle. Start at `4297a1fc`;
compare every product commit with the old native subject, its immediate
parent, and both matched Hyper arms. The successive deltas add only delivery
batching, table growth, then quiet-buffer reclamation. Also include the original
bundle for the allocation/RSS attribution, not as the candidate or duplicate.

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

## Arc handoff to copylint

Keep `perf/h2-arcs` separate. `6390c5f1` added the cancellation-test wake
counter that trips proof coverage and atomic review; use the shared
non-atomic recorder or review those test sites. `fc298142` leaves the boxed
`guarded` helper unused in the standalone H2 driver fixture under
`-D dead-code`; scope that fixture import without weakening the warning.
The common borrowed-read forwarding failure is fixed here, not in the Arc
stack. No Arc changes are included in this pilot.

## Arc follow-up on the isolated base

The follow-up starts at `63360bf3`. The four trial commits change the
nonblocking join probe, cancellation observer, inline handler and mailbox
wait in that order. Reuse the existing cancellation recorder: poll twice
with the same observer, then change it before publishing cancellation. A
contains-only ticket check failed because it woke the stale observer. The
inline trial keeps the H1-only boxed helper out of the shared fixture rather
than exempting the warning. The standalone driver suite passed 107 tests
(one ignored) with the inline change; all four cancellation tests passed.

Run `dissect.yml` with `group=h2-arcs-2`. One free hosted x86 job compares
adjacent commits and an unchanged duplicate. `counts.jsonl` records raw
integer counts at 32 and 64 verified 16,385-byte uploads over three rounds.
`deltas.tsv` subtracts startup and compares adjacent arms for Arc increments,
ordinary-release Callgrind RMWs and instructions, and DHAT allocations and
requested bytes. DHAT includes linked native allocations; it is not used to
price instructions. The Arc trace uses its own instrumented sysroot.

For the inline arm compare its immediate parent at one, sixteen and one
hundred parked streams per connection, over plaintext and TLS. The same
parked peer and live meter as the upload pilot reconcile requested and usable
allocation sizes and stacks. Preserve the 3% parked-memory guard; check
`quiet_held` minus `idle` per stream, not just aggregate process heap.
The compiler type report measures the spawned future payload, and the ELF
stack records measure static per-function frames, not thread stack peaks.
Keep missing layout or heap measurements inconclusive rather than treating
absence as a zero-size task or frame.

Reject a change if no saving exceeds the duplicate spread and the 1%
operation bar, or if it raises instructions, RMWs or allocation work beyond
the control spread. None of the candidates changes the checked production
tree at the tip. The four commits remain available for counting; only a
passing change can be applied and measured again after excluding misses.
Paired CPU and p99 belong to the later pilot, after the base verdict.

### Arc pilot results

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
new full Checks were dispatched.
