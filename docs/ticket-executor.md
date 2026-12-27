# Opt-in ticket executor

On targets with 64-bit atomics, `ritsu::ticket_executor::TicketExecutor`
accepts a caller-selected number of local futures. The default constructor
still reserves seven slots. Opt-in ticket, inline and atomic worker pools use this scheduler.

```rust
use ritsu::ticket_executor::TicketExecutor;

let mut executor = TicketExecutor::with_capacity(513);
let (abort, result) = executor.try_spawn_result(async { 42 }).ok().unwrap();
drop(abort);
executor.run();
assert_eq!(ritsu::LocalExecutor::new().run_until(result), Ok(42));
```

`try_spawn` returns the original unpolled future when all slots are
occupied or draining. The returned AbortHandle can cross threads.
Dropping the handle leaves the task running. Calling abort requests
owner-side destruction. A poll already in flight may finish.
`try_tick` consumes one available ticket, including a retired wake.
`run` blocks until every live job finishes or is cancelled. It owns the
thread's park token and must run outside other drivers using that token.

## Capacity, ordering and results

`with_capacity(n)` accepts n tasks. It allocates slots in blocks of 56 and
keeps them until the executor is dropped.
Zero capacity rejects all admissions. Owner-side slot selection and release
take constant time. `available()` excludes slots awaiting a stale publication.
Each direct admission boxes the future. A slot may reuse its signal. A typed result uses
additional one-shot storage.

`try_spawn_result` returns the original future on saturation. On success
`abort()` requests cancellation and the [one-shot](../crates/ritsu/src/oneshot.rs)
receiver observes a value or closure. Dropping either observer leaves work
running. An abort observed before polling, executor destruction or unwind
drops the sender. Panic still propagates through the owner tick. Sending
the value can wake its recipient before the slot retires. The one-shot is
a result channel, not a retirement barrier.

Each group of seven consecutive slot IDs maps to one independent atomic
FIFO. The last group can be partially populated. Only the local index
enters the FIFO, so global indices larger than a byte remain distinct.
A compile-time check binds the routing width to the ticket capacity.
The sole consumer rotates after every examined shard. This preserves
FIFO order within a shard and gives other shards service even if one
task wakes itself continuously. With S shards a published ticket has at
most six peers ahead and is consumed within 7S shard visits, assuming
the owner continues polling, each operation finishes and no shutdown
occurs. There is no global FIFO order or wall-clock bound. Sparse work
can cost a full scan of S shard headers per tick.

## Publication and reuse

Each task starts with a reset or freshly allocated Arc signal. Only a wake that changes Idle to
Queued publishes a [ticket](queue.md) and unparks the owner. Coalesced
wakes still perform a release operation. After dequeue the owner swaps
Queued back to Idle with acquire semantics before checking cancellation
and polling. A racing wake thus either publishes its prior writes to
this poll or schedules another one.

A guard retires the signal before future destruction, including unwind.
If retirement observes Queued, the owner quarantines the slot until
it consumes the outstanding ticket. This includes a wake that has
claimed publication but has yet to enqueue. Later wakes cannot clear
the retired bit. A stale waker can never target a replacement task.
Each slot has at most one outstanding claim or ticket, so a publisher
has at most six other tickets ahead of it in its shard. Shutdown seals admission
before dropping jobs and permits delayed publishers to observe Closed.

The atomic gate and queue operations require no mutex. A stalled
publisher can delay its own job or keep its slot quarantined. Other
slots remain usable. Parking, unparking, allocation, future execution
and destruction have no lock-free guarantee. Typed result delivery uses
the existing locked one-shot. There is no root future, overflow queue
or work stealing.

## Checks

Run `cargo nextest run --locked -p ritsu --test ticket_executor` and
`bash scripts/memory.sh`. Native cases cover eight concurrent wakers per
slot, saturation, cancellation, reuse and panic. Loom exercises the
same gate source against the queue with six occupied peers and two
racing wakes, plus visibility across coalescing and two identical local bytes in
different shards. Native coverage includes exact capacity through 1,025
slots, unequal shard sizes under sustained requeue, 513 typed results
resumed by remote threads, stale wakers and abort, panic and shutdown.

Run `.tools/verus-x86-linux/verus crates/ritsu/proofs/ticket_route.rs`.
The [routing harness](../crates/ritsu/proofs/ticket_route.rs) checks the
same split, restore and cursor bodies used in Rust. It proves identity
round trips, shard bounds and decreasing cyclic distance to any chosen
shard. It assumes all received bytes came from a valid slot and that the
allocated shards cover capacity. The Verus FIFO proof covers each queue's
transitions. The [E2E witness](e2e.md) now composes gate and free list for one generation. Unrestricted composition with parking
remains open. The inbox benchmark measures queue delivery
only and cannot establish a speedup for this executor.

## Signal storage

Each slot can retain one retired Arc. It can reset that Arc only after
quarantine drains and Arc::get_mut confirms unique ownership. Escaped
wakers and abort handles force a fresh signal. The shard, owner thread
and slot index stay fixed. Reset clears cancellation and restores the gate
to idle. This adds one pointer per slot and retains signal storage up to
the prior occupancy peak. Uniqueness and the absence of outstanding
tickets are distinct obligations. Arc semantics remain trusted.

The release perf binary ticket_reuse drives 32,768 one-poll jobs on one
slot, dropping their abort handles before the poll. On Linux x86_64
EPYC 9V74 with stable 1.101.0 the ten warm batches had a median elapsed
time of [2.486 ms](../perf/ticket-reuse-before.csv) before and
[1.686 ms](../perf/ticket-reuse.csv) after reuse. Allocations fell from
65,536 to 32,768 and bytes from 1,835,008 to 524,288. Cold setup still
needs one signal. Typed results and remote admission have separate costs.

## Shared ticket storage

Eight independent seven-slot FIFO words now share one Arc allocation.
Each signal holds its own block and byte offset. Shutdown closes the words
before destroying jobs. A retained waker can keep its 56-slot block alive
without keeping all the worker's queues alive. The Verus routing check
covers block, word and slot identity. Loom exercises concurrent publication
and close, and Miri checks stale wakers across a block boundary. Arc
lifetime and the Rust memory model remain trusted.

With four atomic workers and 1,024 slots each, median process allocation
counts for construction, one joined child per worker and shutdown fell
from [646](../perf/worker-cold.csv) to [134](../perf/worker-cold-words.csv).
Allocated bytes fell from 526,620 to 509,788. A one-slot worker pays 48
extra bytes for unused words. The [initial](../perf/ticket-packet-before.csv)
and [follow-up](../perf/ticket-packet.csv) sequential reuse runs on a shared
host differed substantially. In [12 alternating pairs](../perf/ticket-word-pairs.csv)
pinned to CPU 3, excluding round zero and taking the median of process
medians, reuse took 58.22 ns before and 58.07 ns after. These measurements
support an allocation reduction. They do not demonstrate a speedup.

## Sparse scheduling

The owner tracks the highest installed shard since its last completely
free scan. It never shrinks that bound in the presence of live jobs or
an outstanding stale ticket. A growing scan range keeps the cursor in
bounds. The [routing proof](../crates/ritsu/proofs/ticket_route.rs) uses
the full reservation as a fixed upper bound on distance to the target
even if the active range expands between ticks. Previously high occupancy
can still force long scans when multiple slots remain occupied.

Atomic workers also avoid a full local admission scan after an empty
pass, until they see a publication hint or a mandatory scan. They keep
draining the inbox while a scan succeeds. A stale hint cannot skip the
final pre-park check or the next periodic scan. The [idle proof](../crates/ritsu/proofs/idle.rs)
bounds the delay by 31 intervening busy ticks when there is physical
room. The forced-miss test suppresses the hint behind a self-waking
task and observes the newly admitted child.

The release sparse_ticks benchmark keeps one self-waker active for
16,384 polls with the remaining reserved slots unused. Median ns per
poll over [eight alternating process pairs](../perf/sparse-pairs.csv),
CPU 3, each with eight warm rounds, follow. [Initial](../perf/sparse-before.csv)
and [updated](../perf/sparse-ticks.csv) raw samples are separate runs.

| Capacity | Local before | Local after | Atomic slots before | Atomic slots after |
| ---: | ---: | ---: | ---: | ---: |
| 7 | 26.1 | 27.8 | 54.5 | 56.0 |
| 64 | 41.5 | 28.3 | 75.7 | 57.6 |
| 1,024 | 352.8 | 25.9 | 746.8 | 62.9 |
| 4,096 | 1,310.3 | 26.9 | 2,769.6 | 92.4 |

The small reservation pays for additional state checks. These samples
measure sparse self-wake costs and exclude worker setup, concurrent
submissions and tail latency.

### Last active slot after a burst

When the scan covers more than eight shards, the owner checks whether
the previous ticket identifies the sole occupied slot. Both live jobs
and quarantined slots count as occupied. On a match, the owner probes
only the corresponding FIFO. A stale hint pointing at a free slot goes
through the regular sweep. Growth or reuse cannot invalidate the check
during a probe because only this owner changes slot membership.

The routing proof checks uniqueness given an exact free count and
occupied set. `worker_history.rs::last_slot` checks a gate claim, packed
FIFO publication and dequeue, slot reconstruction and either live begin
or late retirement cleanup. An unpaid wake can still arrive after the
owner observes an empty FIFO. Progress requires publication and unpark.

The [benchmark](../perf/src/bin/post_burst.rs) fills the executor,
drains every peer and times the remaining self-waking task at either
end of the reservation. Entries are ns per poll, medians over eight
alternating [process pairs](../perf/post-burst-pairs.csv) on CPU 6
with one discarded and eight measured rounds per process.
[Before](../perf/post-burst-before.csv) and [after](../perf/post-burst.csv)
samples are separate runs and exclude admission and burst drain.

| Capacity | Low before | Low after | High before | High after |
| ---: | ---: | ---: | ---: | ---: |
| 7 | 23.87 | 22.99 | 23.91 | 22.94 |
| 64 | 35.67 | 23.46 | 35.83 | 23.46 |
| 1,024 | 267.40 | 23.36 | 262.28 | 23.58 |
| 4,096 | 1,006.21 | 23.20 | 1,002.22 | 23.24 |

### Rejected poll context caching

Keep the worker registration across pending polls, but construct the
owner's separate poll context on demand. An experiment retained the last
context waker in the executor after a single live task returned Pending.
The next selection removed it, reusing it only for the same slot. It
saved about one nanosecond for repeated [singleton polling](../perf/poll-rotating-pairs.csv)
on CPU 6 but the [ready task check](../perf/poll-cold-pairs.csv) regressed
from 51.68 to 55.04 ns per task. The [worker benchmark](../perf/poll-cache-pairs.csv)
also varied by reservation. The candidate was removed. A separate
per-slot version regressed ready-task latency further.

The paired CSVs compare the retained implementation (pre) with the
experimental candidate (post). Each record is one release process
median excluding round zero. `sparse_ticks` and `rotating_ticks` use
eight alternating pairs. `ticket_reuse` uses sixteen. The rotating
benchmark exercises permanently runnable widths from one to 512.
The control lifetime proof counts the separate context reference held
by an embedded task until poll return.

### Cancellation visibility

The [iRC11 abort proof](../crates/verus-memory/irc11/worker_abort.rs)
links the actual abort store and poll check signatures and orders to
the gate and packed FIFO histories. For one signal generation, it
starts from a false flag, allows any finite sequence of true stores
with timestamps newer than initialization, and follows a selected
store through its notification. Its wake can publish the ticket or
merge with another producer. If this wake precedes the owner swap,
the following flag load must suppress the poll. A later wake may race
an in-flight poll and claim a new ticket.

The proof relies on Rust's unique reference check before recycling a
signal and on the owner receiving the matching FIFO entry. It does not
model Arc internals or OS scheduling. Loom exercises both sides of
the swap and multiple writers. Ignoring the flag in the proof
(`--cfg abort_ignore_control`) violates the skip postcondition.

### Several survivors after a burst

Above 32 scanned shards, when fewer slots remain occupied than the
number of scanned shards, the owner skips groups of eight empty words.
Each group has a private machine-word counter alongside its existing
Arc. No extra allocation or cross-thread write is needed. A quarantined
slot remains counted until stale delivery, including unwinding polls.
A sparse pass still takes linear time in the number of groups.

The shared [region transitions](../crates/ritsu/src/region_steps.rs)
are [checked](../crates/ritsu/proofs/ticket_route.rs) for count updates,
strictly decreasing scan budget and preservation of an occupied target
through a skip. The proof takes the region membership invariant at each
call as input. An integration test exercises a short tail, simultaneous
wakes, panic, debt and recycling the entire allocation.

`cargo run --release --manifest-path perf/Cargo.toml --bin sparse_workers`
times only self-waking survivors after reaching full occupancy. One
pinned local comparison using stable release builds and eight measured
rounds per case gave the following median nanoseconds per delivered tick.

| Initial capacity | Survivors | Previous scan | Region scan |
| ---: | ---: | ---: | ---: |
| 1024 | 2 | 176 | 58 |
| 4096 | 2 | 670 | 132 |
| 4096 | 4 | 339 | 83 |
| 4096 | 16 | 97 | 48 |
| 4096 | 64 | 39 | 38 |

At capacity 64, two survivors measured about 29 ns in both builds.
The owner pays bookkeeping on admission and release. In three local
paired probes, median single-slot recycling rose from roughly 51 to
54 ns per task. These host-specific measurements exclude reactor work
and do not establish a general throughput improvement.

### Compact poll guard

The poll guard keeps an exclusive owner borrow and slot index. Pending
polls no longer resolve the group counter. A one-word scan leaves its
cursor at zero and uses the same byte restoration as a general scan.
Verus checks that specialization against the shared advance step.

A follow-up comparison rotated three binaries on the same core over
six passes. Medians for one continuously running job were 22.9 ns
before group counts, 23.3 ns with counts, then 21.8 ns with the compact
guard and one-word path. Respective single-slot recycling medians were
52.2, 53.5 and 52.9 ns. The extra count maintenance can still show up
on very short jobs. The 4096-slot two-survivor case stayed at 132 ns
after the guard change.

### Shared signal storage

A ticket slot now keeps its separately allocated signal in one field
throughout use and retirement. Installing an embedded job leaves the
spare in place and bypasses it for both notification and polling.
Retiring an embedded job also leaves the spare alone. The next routed
job takes the spare and resets it only if `Arc::get_mut` succeeds.
An escaped waker or abort handle therefore prevents reuse of that
allocation. The active route stays explicit because inline completion
can consume the reservation before the poll guard runs.

The Verus harness in `proofs/ticket_route.rs` imports installation,
selection and unwind removal from `src/ticket_storage.rs`.
`pick_spare_control` incorrectly chooses the cached signal while
running an embedded task. The mixed-route test runs three generations
in one physical slot under Miri and invokes both kinds of stale wake.

[Storage measurements](../perf/ticket-storage.csv) compare release
builds of the same source snapshot with the two executor layouts.
Each executable ran 24 times in alternating order, excluding round
zero. The table records median allocator counts, bytes or nanoseconds
per task or tick. CPU affinity is recorded per case. On this 64-bit
host every preallocated slot saved eight bytes. With four workers and
1,024 slots each the atomic lifecycle fell from 510,516 to 477,748
bytes at 134 allocations. The inline pool fell from 306,148 to 273,380
bytes at 136 allocations.

Warm slot reuse went from 58.1 to 56.0 ns. Post-burst medians moved by
at most 3.4%. The first two-CPU sample showed 10–14% higher latency
on large retained captures. Repeating on the same CPU pair gave
changes from -1.6% to +2.2% for those captures. Another pair gave
mixed results including an 11% slowdown in the bounded case. Treat
these timings as inconclusive on a shared host. The memory reduction
was consistent. Recheck large captures on isolated cores before using
the timing data for a default-backend decision.

`proofs/ticket_reuse.rs` checks the reset and publication decisions
with a linear pointer permission and a separate SC owner counter.
Given the exclusivity decision of `Arc::get_mut`, a sole owner may
clear cancellation and reset the existing gate. With outstanding
owners, the fresh allocation is disjoint, and a stale publication
remains suppressed until those owners release the old gate. This
models the Arc contract, including the absence of weak references
for this private signal. `alias_reset_control` attempts to reset
without exclusivity. Loom races recycling against the last escaped
notification. Miri checks both pointer reuse after cancellation and
the distinct allocation with a retained abort handle.

### Admission ownership and timing

Private installation drops the transient abort handle. Public installation
returns it to the caller. The SC counter in `ticket_reuse::export_signal`
checks the clone, route selection, publication and final release under
the Arc contract. A Miri test checks the actual counts and same-slot reuse.

Keep this sequence for now. Returning a borrowed route and cloning only
for public spawns saved about 4% of CPU time in private installation,
but two-worker inline round-robin wall time regressed in 22 of 32
paired runs (median ratio 1.38). A const-generic variant cost 15% in
the focused two-worker atomic hot-source test. Skipping initial self
notification gave little standalone benefit. These are shared-host
measurements. Repeat on dedicated cores before revisiting the change.

- [Installation samples](../perf/worker-install.csv) use release builds
  on CPU 3. Each case rotates all six orders of three binaries four times.
  Values include process CPU startup amortized over 11 × 32,768 tasks.
  The private harness substitutes pinned worker admission for public spawn
  in the ticket reuse benchmark in a temporary build.
- [Admission samples](../perf/worker-admission.csv) use elapsed ns per
  task from `atomic_workers` with alternating process order. Each pair
  compares medians of nine warm rounds on the same CPU set. Focused
  reruns use four warm rounds. The full matrix has 16 pairs per CPU set
  for borrowed routes and eight for const specialization. Hot work goes
  to worker zero, otherwise submissions rotate.

### Pending scan

`ticket_route::reach_pending` proves that a fixed owner snapshot covering
every live and quarantined slot reaches a pending word if preceding probes
miss. This includes the singleton hint, wraparound and empty-region skips.
`worker_scan::pending_scan` connects that word to the shared receive
candidate after an Acquire observation synchronized with publication.
Every such observation proposes a real dequeue, possibly of a predecessor.
OS notification, snapshot validity and eventual CAS success remain premises.

### Preserving the owner snapshot

The iRC11 owner proof starts from a reverse free vector and empty
regions. Each region counts the complement of the free vector within
its own 56-slot range, including any short final block. The cardinality
equation rules out out-of-range identifiers on the free stack.
`worker_grow` preserves the partition under admission and retirement.
`worker_partition` derives the scan premise from those counts and
updates the exact region when a stale predecessor is removed.

`worker_drain_scan` follows a delayed publication through terminal
retirement, a synchronized scan that wins the matching stale pop, and
immediate installation of a replacement. It restores the prior live
count, physical free vector, extent and all region counts. This slice
assumes no intervening change to owner bookkeeping and a successful
synchronized probe. Other publications can coexist in the FIFO history.

`worker_interference::delayed_activity` removes the fixed bookkeeping
assumption. It permits any finite sequence of admissions, retirements,
and stale returns affecting other seats. These operations may grow
the scan extent. The protected byte stays absent from the free vector
and the live count cannot include that debt. The projection admits
more foreign sequences than real workers can perform. It tracks
occupancy, without deriving foreign poll results or their order from
the FIFO history. Allowing a foreign release to return the protected
seat fails `drain_protected_control`.

The `paused_publication_survives_foreign_admission_and_sparse_drain`
test suspends a publisher after the real gate claim. A 233-seat owner
retires the task and fills then drains all 232 other seats twice,
including self-wakes at retirement. The pending byte remains unavailable
until the publisher continues. The next installation reuses its seat
and ignores the old abort handle.

For releases within the same word, `worker_footprint` and
`worker_owed` derive exclusion of the protected seat. During a pause,
the retiring gate keeps the byte owed through unrelated FIFO changes.
After posting, the exposed stale byte stays resident until the matching
pop. A gap for that seat permits notifications in both intervals.
Another retirement or release cannot originate there. Same-word actions
supply their gap or FIFO event as a witness, and different words have
disjoint global identifiers. The projection allows repeated witnesses
and does not require foreign operations to be globally ordered.
Loom lets a neighboring seat finish and be immediately admitted again
while the delayed sender races that second admission on the same word.

The narrower `worker_batch::drain_word` slice derives the exact
ordered release list by decoding every winning pop between publication
and the target receipt. The interval assumes no new admissions or other retirements.
A suffix invariant identifies the original predecessors even as
publishers append behind them. Each stale receipt names a distinct
predecessor, at most six in total. The pre-append gate state and
starting job roster then establish that each return has a matching
debt. The check preserves every live job except the retiring target.
Allowing another retirement inside this interval breaks the debt
argument in `fresh_debt_control`. The final free stack appends all these identifiers in FIFO order
and then the target. Skipping any stale receipt fails
`omit_drain_control`. Across arbitrary intervals with reuse,
`worker_generation` proves each repeated stale byte has a strictly
larger generation, so two committed stale receipts never have the
same byte and generation. The runtime test exercises all six possible
predecessors for three successive generations and checks the full
free stack after every drain.

### Finite service under racing publishers

After an owner installs a new task into an active word, the worker
checks its own publication or completes an earlier probe. A synchronized
attempt on a word containing the byte cannot answer Empty. The refresh
branch follows the observation from a losing strong CAS. Since this
worker is the sole receiver and closer, only appends can race the
attempt. Between publication and the first pop of this word, the
observed timestamp strictly increases on each failure. At most six
appends can fit after publication.

The shared [probe relation](../crates/verus-async/proofs/shared/probe_progress.rs)
uses the number of predecessors and the observed FIFO depth. Its
remaining rank is twice the predecessor count plus eight minus depth.
A losing CAS observes greater depth. A winning pop either selects the
target or removes one predecessor. Each step lowers the rank, initially
at most 13. A fresh observation between visits cannot increase it.
The [tour theorem](../crates/verus-async/temporal/tour.rs) also counts
the cyclic distance in allocated words. A non-target advance or
empty-region skip shortens that distance even as admission grows the
active extent. This gives at most 13 times the allocated word count
in rank-decreasing steps.

These are bounds on the projection. They require an open word, one
receiver, strong CAS with acquire refresh, synchronized observations,
a valid owner roster and weakly fair service of the scan. The OS
scheduler, completion of user polls, callback execution and wall-clock
latency remain outside the bound.
