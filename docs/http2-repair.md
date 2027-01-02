# HTTP/2 upload and idle TLS repair pilot

This is a candidate against measuring revision `62b76642`. It does not change
`unstable-h2`, the default stream window (65,535 B), the 1 MiB connection grant,
or the 100 protocol-stream and listener admission limits. It is not an
adoption verdict. The separate listener follow-up at `aaa11997` overlaps
`h2/driver.rs`, `h2/acceptance.rs` and `scripts/http-links.py`; keep its open-head
accounting and rejection behavior when joining the changes. The repair does
not consume or replace that lane's `api.rs`, `mail.rs` or header policy.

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
it includes the fixture's remaining suspension state. The original 6,560 B
was a guarded allocation on Linux; the 848 B difference from the bare macOS
handler includes wrapper and layout differences and is not assigned to `Exchange`.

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

## Arc pilot on the repaired driver

Use `36b4b857` as the control, not the pre-repair driver used for the
[original site attribution](https://github.com/mkusaka/ritsu/blob/ee9d3e743b2b98a60439cc1170c47c7de943bba0a4f7adb4981f7d3fd017a7bf/docs/copy-lints.md#handoff-to-the-http2-upload-lane).
The goal is about 38 strong increments and 16 candidate pairs per 16 KiB
upload, with no dropped completion, credit loss, or new memory reservation.
Do not compare totals across different probe builds as if they were paired.

A join probe from a branch that must continue to the driver loop can use a
no-op waker. Its registration is local to that poll and is dropped on exit;
a completion always queues its key, independently of the observer. A real
park continues to register the live task waker. A probe that checkpoints
because the budget is exhausted also returns to the driver loop. This keeps
the [join ownership](http2-design.md) and the [output proof](http2-output-proof.md)
unchanged. The 98 H2 tests passed, including parked deadline, cancellation,
child join, stream handoff and large upload replays.

A cancellation wait now checks a live registered ticket for the same waker
under the queue lock. This is a stutter of the existing cancellation
protocol; publication either already raised the sticky flag or still owes a
wake to the retained registration. On a miss, clone outside the lock and
use the original locked sticky recheck. The runtime test polls both with an
unchanged observer and with a replacement, then verifies exactly the live
observer wakes. This does not pin a user callback to an executor worker.

The driver uses the existing inline panic guard around the handler future
inside the spawned task. Creation is still lazy: invocation happens on the
first guarded poll. A panic or error takes the same mailbox return path;
endpoint drop and terminal accounting do not change. This removes a box by
source, not necessarily the linked 5.7–6.3 KiB move. The larger spawn future
may put the move or allocation in a different place. The sibling-after-panic
and ready and staggered upload tests passed.

The connection owns one mailbox readiness wait until it consumes a notice
or tears down. An unrelated I/O or join wake can start a turn without
cloning the notification pool again. Poll it with the live context before
any park; endpoint ownership, credit refund and the selected permit
rules are unchanged. The mailbox-wake and stopped-clock driver poll tests
passed.

For the receive move, remeasure `Wire::next` on the repair base. It already
does bounded header lookahead and transfers a directly assembled page to
its mailbox. A coalesced header and partial full-size DATA frame can still
require realignment: with a prefix in a 16 KiB allocation there is no room
to finish a full payload at its nonzero offset. A wrapped page or extra
headroom would change the verified slice and page-charge boundaries. Do
not repeat the smaller-header-read trial, which raised positive reads from
129 to 145 per MiB in the repaired fixture. Leave the receive code unchanged
until the paired copy-site receipt establishes how often the large move
survives.

Dispatch `dissect.yml` with `group=h2-arcs`. For each of the product
commits, the same hashed harness checks the exact 16,385-byte echo on
hosted x86-64 and ARM64. Report three 32/64 slopes per image, interleaved
with two labels for the same control image. Retain linked `memcpy` and
`memmove` calls and requested bytes by return PC, strong increments and
drops plus candidate pairs, and ordinary release instructions and RMWs in
three different builds. Link wrapping cannot see inlined moves; a pair
is not proof that two events belong to the same handle. Compare consecutive
product revisions, not just the whole stack. Reject missing completions
and a saving within the duplicate spread. These are pilot criteria; no
copy or Arc limit is added and the target remains unconfirmed before the
receipts return.
