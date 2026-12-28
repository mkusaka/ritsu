# Refill one ring without waiting for the slowest read

## Read in source (`crates/ritsu/`, `.rs` implied)

`src/uring:126,186,522–542` bounds queued plus running requests by permits and
starts one SQ/CQ owner. In `src/uring/owner` (O), `drive` takes the inbox,
compacts starts into one vector under one epoch (O552–603), publishes all,
then waits for zero outstanding (O187–215). Replies already leave individually.
**Even a lone slow read blocks a later arrival with free slots**: the owner
waits for a CQE, not the inbox. See [principle 2](principles.md#2-do-not-wait-for-the-slowest-of-a-group).

O36–119 moves file and initialized storage (including pool loans) from request
to `Flight`, protected by `ManuallyDrop`. On failure the owner closes admission,
separates the unconsumed SQ suffix, and hands unresolved flights to a reaper
(or drains inline). Only final data CQEs or a successful armed drain release
kernel-visible storage (O279–317,323–411,453–550).

## Wait decision

Use external poll only for partial occupancy. A one-shot in-ring `PollAdd`
would combine submission and wait in one enter, but consumes SQ space and
introduces a non-data CQE even at full depth. On failure the reaper would
have to retain the eventfd, signal or cancel the poll and distinguish its
completion (and any cancel CQE) from data and markers: a sleeping poll can
hold up `IO_DRAIN`. External poll costs a separate wait but leaves every
active CQE attributable to a live flight and no wake request to reap.

## Proposal (inference, not implemented)

* Keep one owner and a fixed, sparse slot table. Drain visible CQEs, commit
  the CQ head, then fill holes from `try_recv` and submit together without
  waiting to fill. Give each start a fresh nonwrapping generation plus slot
  index (`src/ring_steps:92–104`); fail closed on exhaustion. Claim by full
  tag before delivery. One CQE per live slot, depth ≤ CQ capacity:
  even a full CQ drains before reuse. Treat lost entries as failure, not release.
* When full, keep `submit_and_wait(1)`; with no live work, block on the inbox.
  With live work and vacancies, submit, then poll ring readability **and** a
  nonblocking eventfd. Arm an atomic sleeping flag, recheck inbox and CQ,
  then sleep; send/close swaps the flag off after publication and signals
  if armed. Drain stale signals. Reset the stall clock on data completions
  only; steady completions can mask one hung request. No new unsafe site:
  enable io-uring 0.6.4 `io_safety` for `AsFd` and use rustix poll/eventfd.
* Finish submitting each wave before publishing another. Journal its slot IDs
  in SQ order before push. On interruption reconcile SQ length and retry only
  pending entries. On failure freeze first: remove never-pushed and provably
  unconsumed IDs, **not** a suffix of slot indices. Scan all survivors in
  place; forbid any further enter, including markers, with pending data.
  Retain uncertain storage rather than replay a write or recycle early.
* Keep `src/uring:72–89,579–635` and O44–119 semantics: cancellation before
  start returns `Interrupted`; drop abandons observation, not kernel ownership.
  Return exact short count (zero at EOF), no retry. Close drains accepted work;
  shutdown joins, drop only closes. Keep setup-only Auto fallback to blocking
  workers (`src/files:510–558`), never migrate accepted work.

## Proof impact (read → proposed, paths under `proofs/`)

* **Keep verbatim:** gate exclusion (`uring:57–78`), region bounds
  (`submission:8`), tagged take and debit (`support/drain_batch:21,151`),
  descriptor/status pairing (`flight_descriptor:87`), armed marker retries
  (`uring:281,316`), shrinking frozen scans and exit-plus-empty refund
  (`support/drain_batch:553,620`, `ring_prefix:13`).
* **Compose per start:** `active_prefix:36,112` and `active_descriptor:145,218`
  preserve ordered unique receipts up to the first bad tag and transfer survivors.
  Keep these between refills; across them track rights by generation, with
  live = starts − claims. Prove journal membership before withdrawal.
* **Retire** append-only staging and physical prefix = consumed slots
  (`support/drain_batch:81,166,245`, `uring:112,168`). Update adapter checks
  (`scripts/ring-prefix-cuts.py:559`); add sleep/send/close races beside
  `loom/tests/uring:97,173`. Neither proves kernel CQE authenticity.

**Unknowns and gates.** Estimate 200–350 Rust lines (loop, notifier, failure
cut), 500–900 Verus lines (two receipt histories, journal and freeze bridge).
Two half-depth drivers reuse batch proofs but cost another ring/thread and
still block same-ring peers. On matched Linux runs require a later cached read
beside a 1 s read <1 ms from admission to reply, and cached-only throughput
≥0.97× baseline at equal depth. Separately count enters, polls, eventfd reads/
writes and total syscalls per completion on both versions. Wake cost and
kernel latency are unmeasured. **Recommend one ring; test partial enters and
lost wakes before benchmarking.**
