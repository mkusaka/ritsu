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
`gh workflow run http2-repair.yml --ref perf/http2-upload`. Its artifacts record
revisions, compiler, host topology, paired raw cells, live socket capture,
heap plateaus and future sizes. Do not use instrumented runs for CPU timing.
