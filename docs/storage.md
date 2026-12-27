# Storage, reclamation and generic delivery

These components live in verus-memory. Workers can use either the linked
admission deque or the bounded ticket queue. No normal library dependency was added.

## Contracts and trust boundaries

| Component | Implementation and contract | Evidence and open work |
| --- | --- | --- |
| [Ring](../crates/verus-memory/src/deque.rs) | Fixed-capacity, single-owner FIFO. All positions usable. A full or zero-capacity push returns its element. | [Shared push and pop bodies](../crates/verus-memory/proofs/ring.rs) refine generic FIFO sequences across wrap, full rejection and zero capacity. The initial slice must contain only empty slots. Tests compare wrapped histories to the standard deque. |
| StealDeque | Growable ring. The owner pops oldest first. A thief takes the newest matching job while retaining all other relative order. No mutation until the predicate succeeds. | [Verified shift loop](../crates/verus-memory/proofs/erase.rs) removes any selected position while preserving relative order, including across wrap. Removal shifts the shorter side. [Probe histories](../crates/verus-memory/proofs/support/scan_history.rs) connect the wrapped scan to the first accepting callback ordinal. [Verified growth](../crates/verus-memory/proofs/grow.rs) empties the wrapped source and preserves payload order before appending. Predicate evaluation, vector allocation and external locking remain separate obligations. |
| AdmissionDeque | A single vector contains doubly linked FIFO indices, reusable slots and a backward chain of movable jobs. The runtime owner pops the oldest job. A thief takes the newest movable job in constant time. | [The shared push and unlink proof](../crates/verus-memory/proofs/links.rs) checks the live and reusable chains, movable subsequence and all unaffected payloads. External locking remains trusted. Tests compare 100,000 operations with VecDeque under reuse. |
| [Arena](../crates/verus-memory/src/storage.rs) | Arena ID, index and generation name a value. An exhausted generation retires its index permanently. Process-local arena identifiers never wrap. | [Free-list proof](../crates/verus-memory/proofs/arena.rs) checks shared allocation and retirement bodies. Active counts, retained successor links and permanent stale key rejection hold through arbitrary reuse. [Key dispatch](../crates/verus-memory/proofs/arena_key.rs) checks the arena tag, bounds, generation and occupancy. The ID CAS step uses the SC contract. Loom runs the Relaxed allocation loop near exhaustion. [The Relaxed ID proof](../crates/verus-memory/irc11/arena.rs) checks uniqueness and exhaustion. Vec allocation and the atomic wrapper remain trusted. |
| [ConcurrentSlab](../crates/verus-memory/src/slab.rs) | A mutex serializes insertion, acquisition and retirement. Retirement revokes admission. Existing leases may be cloned. Reclamation needs retirement and the last release. | The logical group count controls index recycling. Strong owns the slab, nodes and lease groups. Slab leases do not expose weak references. The [SC projection](../crates/verus-memory/check-slab.py) checks selected physical releases and callbacks. Mutex implementation, unwinding and destruction of unrelated entries remain outside the projection. |
| [BoxQueue](../crates/verus-memory/src/box_queue.rs) | Seven-cell MPMC handoff for arbitrary owned boxes. No allocation in push or pop. Contended return semantics below. | The [weak machine](../crates/verus-memory/irc11/box_machine.rs) checks both atomic words, historical loads, seven pointer histories and conditional shutdown. [Placement](../crates/verus-memory/irc11/box_push.rs) and [rollback](../crates/verus-memory/irc11/box_rollback.rs) preserve typed ownership. The [address client](../crates/verus-memory/irc11/box_address.rs) executes address RMWs and preserves typed receipts separately. Native AtomicPtr lowering, failed CAS observations and fair scheduling still need external witnesses. Miri and Loom test the production paths. |

### Reading the executable ownership proofs

Start with the generated roots from [reproduction](#reproduction).
The four paths below identify what is checked through to a result
and what a caller or another verifier still supplies.

| Path | Executable result | Remaining boundary |
| --- | --- | --- |
| [Strong histories](../crates/verus-memory/proofs/support/owner_history.rs) | Checked retain attempts and debits over a finite command vector, followed by a drain to the last owner and its destructor callback | SC serialization, valid native pointer layout, allocation and Rust destruction |
| [Counted queue](../crates/verus-memory/proofs/support/owner_queue.rs) | One allocation across a finite history of owner pops, both steal policies, offers, closure and disposal. The sealed owner drain takes exactly the number of queued shares | Exclusive physical access at each operation. A provisional publisher racing close is checked separately from arbitrary overlap |
| [Slab interruption](../crates/verus-memory/irc11/slab_observe.rs) | Weak count operations and physical release return either the original payload or residual rights. Each successful service step spends one pair | One node, supplied key, exclusive entry removal, and service of outstanding rights. Lost attempts have no finite bound |
| [Late publication](../crates/verus-memory/irc11/box_address.rs) | A close observation reaches the producer that reserves a returned cell. Distinct receipts survive reuse and the final mask seal prevents a stale probe from admitting a new item | An address RMW and a typed cell stand in for one AtomicPtr. The model requires an exclusive cell grant and does not justify native failure payloads |

The [P0 ledger](p0.md) tracks performance and adoption separately.
None of these checks makes the queue a default runtime backend.

### Reference counts

An admission holds one reference. Each successful acquisition acquires a
group reference under the arena lock with a checked Relaxed CAS loop.
Lease clones share a group through Strong. Each group drop and retirement
performs a checked AcqRel decrement. A scoped `with` callback owns a
single stack claim, releases the lock before user code, and skips group
allocation. It borrows the arena through the callback while retaining
the node. Escaping leases continue to own both. All fallible physical
clones precede recording a new logical group. Returning or unwinding
releases the scoped claim. Only the
thread observing one previous reference can recycle the index. A lease
keeps its arena alive. Dropping the final arena releases non-retired
values as well. Payload destructors execute outside the mutex. Keeping
one lease may retain unrelated storage. This policy trades retention for
a simple lifetime argument. There is no bound on how long a user keeps a
lease.

[The slab iRC11 client](../crates/verus-memory/irc11/slab.rs) relates
the logical group counter to the separate node count. From retirement,
only successful decrements may enter the group modification order.
The shared decrement and release decisions return the key exactly at
zero. Retries observing the retired suffix are bounded by its starting
debt. The entry's physical release can itself destroy the node or pass
ownership to a delayed final release. In both cases destruction observes
the earlier claim through the logical and physical release sequences.
This uses contiguous histories, correctly paired claims and program
order from the zero transition to the entry release. A control dropping
acquire from the logical zero transition loses this path. Other physical
synchronization paths can exist independently.

### Linear handle permissions

[The handle proof](../crates/verus-memory/proofs/strong_linear.rs) pairs
an authoritative map of live handles with the atomic count and a typed
allocation permission. Retain borrows an existing handle and issues a
fresh token only on successful CAS. A stale failure leaves the map intact.
Release consumes one token and only the final release returns the payload.
The transfer witness retries across an equal-count ABA and drops the
original owner before a later clone. The slab group witness stores a
linear token per clone through arbitrary finite stack histories, then
drains all remaining tokens. The shared decision functions match the Rust
counter guards. These are SC cuts under the allocation invariant. The
proof assumes that Rust borrows preserve handle rights and that the raw
allocation implements the typed pointer contract.

### Physical release and unsafe contract

[Strong](../crates/verus-memory/src/strong.rs) coallocates one atomic
counter and an initialized sized value in a Box. The slab uses Strong
at all three ownership layers. A logical count authorizes index recycling,
while the physical counts protect the bodies until their last use. Other
runtime structures may independently use std Arc.

- The only raw pointer originates at Box::into_raw. No raw constructor,
  weak reference, raw conversion or mutable access is exposed. Borrowing
  a live owner covers every reference returned by dereference. Send and
  Sync both require the payload to support Send and Sync because another
  thread can receive the last owner or borrow the shared value.
- A checked Relaxed CAS mints a credit while the borrowed handle still
  exists. A stale count retries. Zero and overflow fail before mutation.
  The caller supplies synchronization when transferring a handle.
- Every drop releases exactly one credit with an AcqRel fetch_sub and
  makes no further shared access. Only the owner reading one reclaims
  via Box::from_raw. Intervening RMWs preserve the release sequence, so
  earlier uses happen before final destruction. The pointer retains its
  provenance through every handle. Forgotten owners and cycles can leak.
- [Verus](../crates/verus-memory/proofs/strong.rs) checks both production
  decisions, the shared retain branch, a stale CAS retry and a finite sequence of retain and release
  cuts over an allocated pair of PAtomicUsize and typed payload. The
  allocator's tracked PointsTo is borrowed during service and consumed on
  final deallocation. This witness serializes the RMWs and enforces an
  external owner count. It assumes that events represent real owned
  handles. It does not verify the NonNull wrapper, Rust drop glue or the
  mapping from weak orderings to vstd's SC atomics.
  [The ordering table](../crates/verus-memory/src/strong_orders.rs)
  is expanded by Rust and the iRC11 client. The latter checks the
  expected ordering of each operation and uses the same constants
  in its history relation. The fast weak release and normal clone
  also share their checked CAS branches with the linear proofs.
- The memory controls reject a premature deallocator. Loom compiles the
  actual wrapper and tests final visibility and concurrent slab retirement.
  A relaxed final observer on a separate safe harness misses publication.
  Miri runs the production allocation path including remote last drop,
  borrowed payloads, over-alignment, zero-size payloads and unwind.

Run the storage tests under default Miri and additionally with
`MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance"`. The
[Strong rerun](../perf/storage-strong.csv) uses the same release benchmark
as the earlier Arc-backed table below. The medians for 32,768 operations
were 140 microseconds versus Arc 124 for group clone/drop, 2,062 versus
1,592 for unique acquisitions and 1,890 versus 1,613 for scoped accesses.
The checked CAS incurs cost. Keep slab adoption opt-in.

### Box ownership and progress

The reservation word has one bit per slot. Successful CAS claims a free
cell. Ownership moves from Box into a private atomic pointer. Publication
linearizes at the append CAS on the separate [ticket FIFO](queue.md).
The receive CAS removes that index, its owner destructively exchanges the
pointer for null, then releases the bit. The ticket FIFO never contains an
index twice. Its outstanding indices are distinct from reserved, claimed
and free indices. These partition properties are premises of the
single-transfer proof and are proved separately below.

A failed push returns the original box when all seven cells are in use,
including outstanding reservations or pops. A pop reports empty when
there are no published tickets. An outstanding push can complete after an
empty observation. This is a capacity reservation contract. A stalled
publisher retains one credit and cannot insert a FIFO hole. Atomic
operations are lock-free on the supported native 64-bit targets. Every
failed strong CAS implies another field change. Individual callers may
starve. An exhausted pool of credits prevents further admission until a
holder progresses. There is no allocator or destructor progress guarantee.

The only unsafe block reconstructs an owned box after swapping a
non-null pointer out of a private cell. Only Box::into_raw creates stored
non-null values. No borrow or copied pointer is used afterwards. Each
destructive exchange acquires initialization and grants at most one
reconstruction. Queue drop also uses this exchange. Equal addresses for
zero-sized boxes do not act as identities. The slot marker requires
Send payloads to move or share the queue, even though AtomicPtr alone
would not enforce this. Neither Rust pointer provenance nor the memory
ordering of the complete CAS loop is proved by Verus.

### Source checks for allocation and release

The [owner checker](../crates/verus-memory/check-owner.py) builds
temporary Verus roots from the native Strong and weak-owner bodies.
The table distinguishes what the checker verifies from the assumptions
at each call boundary.

| Caller | Executable checks | Remaining assumptions |
| --- | --- | --- |
| Strong and StrongWithWeak | Count observation, retain retry, guarded upgrade during a pending debit, closed observer copies, and final payload and anchor reclamation on normal return | Box conversions, lowering of the shared borrow and panic unwinding |
| [Slab](../crates/verus-memory/check-slab.py) | [Lease history](../crates/verus-memory/proofs/support/owner_history.rs), callback on the last group member, stale-key rejection and [arena retirement](../crates/verus-memory/proofs/support/owner_arena.rs) between node debits | Mutex behavior, destruction of unrelated entries and scheduling |
| [BoxQueue](../crates/verus-memory/check-box.py) | [Counted loan](../crates/verus-memory/proofs/support/owner_queue.rs) across reuse, guarded upgrade cancellation with both owner fields queued, rejected publication and disposal | AtomicPtr event correspondence, fairness and the actual weak CAS failure value |

The checker first compares source fragments and ordering operands.
These textual guards detect drift. Verus checks the generated SC
clients against explicit permissions. Separate iRC11 clients cover
weak histories. The pinned weak verifier lacks NonNull specifications,
so its proof starts at the raw pointer cut. Neither layer proves the
compiler's lowering of the native operations.

## Reproduction

Run from the repository root. The controls remove a claim, reuse a
generation or issue reclamation rights on a nonfinal release. CI must see the specific postconditions fail.

```sh
# Only the generated SC projections and their controls
python3 crates/verus-memory/check-owner.py
# Complete storage suite
bash crates/verus-memory/check-controls.sh
cargo +stable nextest run --locked -p verus-memory
cargo +ohm nextest run --locked -p verus-memory
bash scripts/memory.sh
cargo +nightly miri test --locked -p verus-memory --test box_queue --test storage --test weak
cargo +stable test --locked --manifest-path crates/verus-memory/loom/Cargo.toml --test box_queue --test storage
cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin queue
cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin storage
```

To inspect exactly the source checked in a temporary root, run
`python3 crates/verus-memory/check-owner.py --show slab`. Substitute
`owner` or `queue` to inspect the other roots. This mode runs the
source checks and prints Rust without invoking Verus. The generated
includes point at the current checkout. The normal checker verifies
the full owner root, the slab's `node` module and the queue's `counted`
module before requiring the corresponding mutations to fail.

The storage harness verified eleven items and the queue harness seventeen
including imported FIFO items. Counts are not additive. Tests cover full
returns, undelivered shutdown, cross-thread Send-only values, ZSTs,
concurrent recycling, stale arena keys and delayed destruction. None of
the components has an unconditional machine-checked liveness argument.

## Comparison

[Raw samples](../perf/queue.csv) compare BoxQueue and concurrent-queue
2.5.0 at capacity seven on Linux x86_64, AMD EPYC 9V74, rustc 1.101.0
release. Each producer supplies 4,096 already allocated boxes. Each
consumer retains them until timing stops. The wall clock includes start
and finish barriers. All IDs must be delivered once. Alternate candidate
order, skip round zero for warmup and report median and range of seven
rounds in milliseconds. No CPU isolation.

| Producer/consumer pairs | BoxQueue | concurrent-queue |
| --- | ---: | ---: |
| 1 | 0.355 (0.328–0.726) | 0.308 (0.282–0.949) |
| 2 | 2.202 (1.581–8.710) | 1.566 (0.872–1.725) |
| 4 | 4.621 (3.322–6.233) | 4.418 (2.461–14.593) |

Keep the box transport opt-in. It did not beat the baseline median in
these matched tests. The result is not a comparison of full executors.
## Storage and admission comparisons

[Raw results](../perf/storage.csv) use the same host. Alternate test order,
discard the first pair and report medians and ranges for eleven pairs,
in microseconds. Each trial performs 512 batches of 64 operations per
container in one thread. The lease comparison does 32,768 clone/drop
cycles. The table uses standard library operations as controls. They
do not give identical generation and retirement guarantees.

| Operation | Ritsu | Standard control |
| --- | ---: | ---: |
| Ring enqueue and drain vs VecDeque | 82 (82–100) | 80 (79–80) |
| Newest eligible steals and owner drain vs VecDeque | 181 (181–195) | 207 (205–276) |
| Arena insert/remove vs HashMap | 353 (349–393) | 687 (669–738) |
| Slab insert/acquire/retire vs Mutex<HashMap> with Arc | 2,092 (2,066–2,357) | 1,578 (1,526–1,771) |
| Slab insert/with/retire vs same control | 1,840 (1,824–1,912) | 1,539 (1,524–1,555) |
| Lease clone/drop vs Arc | 125 (123–137) | 124 (115–137) |

The [original predicate-based scan](../perf/storage-before.csv) measured
506 microseconds vs 227 for VecDeque at one movable job in four. The
worker now uses AdmissionDeque. Push records the movable flag at admission.
Each transfer reuses the same index storage and removes a link without
shifting payloads. A backward link at the bottom of the chain can refer
to a reused index. [after_removal](../crates/verus-memory/proofs/admission.rs)
ignores that link when the movable count reaches zero. There are no
sequence numbers to wrap. Extra link fields increase bytes per entry.
These figures exclude the worker mutex, executor dispatch and wake costs.
[Before grouping](../perf/storage-before-group.csv), lease clone/drop cost
451 microseconds versus 136 for Arc. Sharing the group moved this cost
to individual acquisitions. The all-unique acquisition case rose from
1,737 to 2,092 microseconds. Use scoped claims for one-off reads and
keep the slab opt-in. The [count verification](../crates/verus-memory/proofs/storage.rs)
checks the production decision mapping the previous CAS count to an
optional reclamation key. The composed witness covers retirement before
or after the final group. It assumes the returned CAS count is correct,
that each group executes its destructor once and that an authorized
removal names the intended cell. It does not verify allocator internals.

[Scoped borrowing samples](../perf/slab_borrow.csv) compare the previous
arena clone with the borrowed path on CPU 5. Build the library and
`perf/src/bin/storage.rs` with stable rustc, edition 2021 and `-O`. Run
old, new, new, old, discarding sample zero from each process. Across
22 retained samples per version, 32,768 scoped insert/read/retire cycles
moved from a median 1,821 to 1,547 microseconds. The standard control
moved from 1,549 to 1,565. An owned lease still costs more for this
workload (1,919 versus 1,567). The SC witness checks both direct scoped
group release and return from a physical lease group. Rust borrow checking
enforces the scoped arena lifetime. Loom races scoped read with retirement.
Miri exercises nested callbacks retiring the entry before outer unwind.

## Inductive cell partition

The [partition proof](../crates/verus-memory/proofs/partition.rs) checks
the initially empty queue and six kinds of successful atomic transition.
A cell moves from free to reserved, initialized, published, claimed,
returned and back to free. The mask identifies exactly the free cells.
The FIFO contains exactly the published indices with no duplicates.
Consequently each initialized but unpublished cell has room to commit,
even after unrelated operations. A destructive claim removes just the
front index and returning that cell's credit cannot free a peer.

Run `.tools/verus-x86-linux/verus crates/verus-memory/proofs/partition.rs`.
The harness checked 29 items including imported queue proofs. The model
uses the real mask choice, released bit, append and remove bodies. It
projects pointer swaps onto phase changes. Induction requires each actor
to exercise the matching phase permission. Atomic linearization, Rust
pointer ownership, visibility, handling of failed CAS retries and callback
progress are separate obligations. An explicit transfer may be abandoned
between atomic cuts. Its reserved slot stays unavailable in that case.

## Permissioned queue slot transfer

The [slot client](../crates/verus-memory/proofs/cell.rs) connects selection,
publication, dequeue and recycling to vstd PAtomicPtr exchanges. It checks
that the claimed pointer retains the original address and provenance and a
duplicate exchange sees null. An initialized PointsTo permission suffices
for the exchange, including a zero-size payload. For a nonzero-size type a
second client allocates the exact size and alignment, initializes the typed
region, recovers the value through the exchanged pointer and consumes both
the raw region and Dealloc token. The script rejects loading in place of
the destructive exchange. The client uses SC cut points. It does not model
the allocator behind Box, overlapping queue histories or the complete
AcqRel release sequence. Loom additionally races consumption with a second
publication and checks reuse.

A local trial using a plain release store on the producer side showed
inconsistent timings across producer counts. Keep the checked exchange
until a change beats its matched control reproducibly.

## Weak-memory last-owner visibility

The [iRC11 release sequence](../crates/verus-memory/irc11/reclaim.rs)
checks a separate obligation from the SC allocation witness. Run with the
[weak-memory build](memory.md) and its vstd. At one allocation, supply a
finite contiguous modification-order sequence of successful relaxed retain
CAS operations and AcqRel release decrements. The cut relation uses
vstd's update_success. Each adjacent pair names the same intermediate
history and consecutive update timestamps. The proof derives equality of
the counts and release messages at the join. It rules out another valid
successor after the count reaches zero.

For any earlier decrement the final owner's thread view includes the view
before that decrement, including across intervening relaxed RMWs. A
separate lemma shows that a destructor reading an atomic payload observes
a prior owner's relaxed store of 42 with no intervening payload writes.
The five lemmas passed with Verus d2b273e. The relaxed_control mutation
keeps the final release but removes its acquire and fails the last_owner
postcondition. This failure is a missing proof guarantee. The independent
Loom negative control exercises a stale observation.

The input premises include valid credit ownership, adjacency of the
successful RMW history and the mapping of the actual Rust orders to the
iRC11 update relation. Failed CAS attempts leave the modeled modification
order unchanged. Correspondence to arbitrary Rust executions, compiler
lowering, pointer validity and eventual delivery of drops remain open.

## Weak-memory queue handoff

The [iRC11 queue client](../crates/verus-memory/irc11/queue.rs) checks
ten lemmas with the same verifier. For a contiguous sequence of
successful RMWs in modification order, a release at the beginning
propagates its view to an acquire at the end. This applies independently
to the credit mask and the FIFO word. For a single cell, adjacent
pointer exchanges transfer the exact pointer including provenance.
The reuse lemma combines these edges with thread program order even
when the allocator returns the same address. A mutation weakens credit
reservation to Relaxed. The mask edge then fails its visibility check.
This does not imply that every other synchronization path is insufficient.

[The transport client](../crates/verus-memory/irc11/transport.rs)
specializes these edges with the [ordering table](../crates/verus-memory/src/queue_orders.rs)
used by all three queue implementations. Initial acquire observations
and failed CAS refreshes can both settle a rejection before the next
update. A control mutates the production failure ordering to Relaxed.
It loses the acquire-load premise of the visibility proof.

The client assumes valid per-location RMW histories, the pairing of
the corresponding slots and program-order view inclusion. It does not
derive those premises from queue loops or prove starvation freedom.
The SC partition and pointer-permission proofs address separate obligations.

[The retry client](../crates/verus-memory/irc11/retry.rs) proves that
a strong CAS failure after a refresh must observe a strictly later
timestamp, even with repeated ticket words. The bound uses the latest
timestamp at the final observation. A failed acquire CAS also carries a
publication through subsequent retries. The relaxed negative control
loses that view. Set `IRC11_VERUS` when running
`bash crates/verus-memory/check-controls.sh` to check both variants.

The proof uses the iRC11 `update_fail` relation with the actual returned
value and assumes that previously observed history entries persist.
The pinned iRC11 executable wrapper supplies the expected word instead
of the returned word in its failure postcondition. The relation-level
proof therefore does not certify that wrapper.

The generic retry lemmas apply to other atomic value types. For the
[arena ID counter](../crates/verus-memory/irc11/arena.rs), every successful
Relaxed RMW inserts exactly one increasing value into a contiguous
timestamp history. The shared grant decision returns the zero-based
modification index. The first observed maximum is terminal. A caller
that keeps executing its own retries must eventually succeed or exhaust
the counter, since consecutive failures strictly increase the observed
value. This argument uses retained histories, strong CAS, and the
single allocation counter for all issued keys. It does not publish arena
payloads or require an acquire operation for ID uniqueness.

## Bounded affinity and closure

[IndexQueue](../crates/verus-memory/src/box_queue.rs) holds up to seven
tickets in one 64-bit atomic. Each byte contains an ID below 128 and an
owner-only flag. The last byte holds the length and close flag. Publishing,
closing, popping the oldest ticket and stealing the newest movable ticket
all replace the complete word with one successful CAS. Each failed strong
CAS observes a competing change. Closure forbids further publication and
stealing while permitting local drains. A snapshot grants no claim.
IndexQueue and BoxQueue provide `try_steal_oldest` for priority probes.
It skips pinned prefixes, leaves the order of surviving tickets intact
and stops at closure. Ordinary stealing still prefers the newest movable
ticket. Both policies share the packed removal operation. The oldest
[selection](../crates/verus-memory/src/oldest_steps.rs), CAS replacement
and retry checks use the same ownership partition as regular stealing.
Loom races both policies while pinned tickets separate the movable ones.

IndexQueue allows repeated values. Clients using IDs as unique slot keys
must separately reserve and reclaim them. BoxQueue provides that discipline
for boxes, including reclaiming an initialized box on rejected publication.

[Checked transitions](../crates/verus-memory/proofs/index.rs) share the
Rust body for victim selection. For owner pop, thief removal and publication,
[packed arithmetic](../crates/verus-memory/proofs/packed.rs) checks the
production operations against the reference transition on all valid words.
It compares every resulting byte and the returned ticket or status.
The proof allows nonzero unused bytes. The [ownership proof](../crates/verus-memory/proofs/index_owner.rs)
erases affinity and closure to recover the six-phase slot partition.
It checks successful claims at arbitrary positions and rejected publication.
The negative control permits stealing a pinned first ticket and must fail.
[CAS refinement](../crates/verus-memory/proofs/index_atomic.rs) checks one publisher, owner,
thief or closer iteration with arbitrary interference. Closure is assumed monotone,
and an unpublished slot stays reserved by the publisher. Publication, owner pop and steal feed the
production packed replacement and reply directly into the shared CAS
branch. The reference array witnesses the slot partition. This flows into
[the atomic runtime proof](../crates/ritsu/proofs/atomic_pool.rs).
A control that returns the claimed ID but writes back the unchanged word
must fail. The proof uses vstd's SC atomic and byte conversion contracts. A stale
CAS must return the competing word with no ticket. An equal-word ABA claims
the current occupant at the CAS. A mutation that leaks a ticket on failed
CAS must be rejected. [The retry proof](../crates/verus-memory/proofs/index_retry.rs) executes a
finite schedule of arbitrary valid snapshots followed by a quiet attempt.
The production branch refreshes from every failed CAS. Each retry
witnesses a different word, so unchanged words, including equal-word
ABA, must settle using current ownership. A rejected attempt may instead
linearize at the snapshot. Publication retains its initialized slot
through interference. Close is monotone. The environment swap in this
harness summarizes other workers and assumes valid slot partitions.
No bound on interference or per-thread starvation is established.
Full AcqRel refinement and Rust byte conversion contracts remain open.

[Raw data](../perf/affinity.csv) from the [arbitration benchmark](../perf/src/bin/affinity.rs)
measure one thread filling seven slots, stealing odd IDs in reverse,
checking one failed steal and draining even IDs in order. Run
`cargo +stable run --locked --manifest-path perf/Cargo.toml --release --bin affinity`.
After one warmup, 12 alternating rounds of 57,344 jobs on this shared x86-64
host with Rust 1.101.0 measured 10.40 ns/job median (10.09–11.49) for
IndexQueue and 9.83 (9.48–11.65) for Mutex-wrapped AdmissionDeque.
The [earlier array implementation](../perf/affinity_unpacked.csv) measured
15.31 and 9.75 respectively in a separate run.
The latest [packed steal comparison](../perf/affinity_splice.csv) keeps
the same victim selection and uses masks to retain the lower lanes and
slide only the remaining suffix. The old version reconstructs individual
bytes. For each version build the verus-memory rlib and affinity binary
with stable rustc, edition 2021 and `-O`. Run both pinned to logical CPU 5,
alternating which binary runs first in eight pairs, discarding sample zero
of each process. Median IndexQueue costs moved from 10.46 to 9.95 ns/job.
The mutex control moved from 9.90 to 9.88. Unpinned runs varied considerably,
including a reversal of this ordering. This is a single-host observation.
Keep the bounded path optional
pending contention and runtime latency comparisons. Timing includes order
checks and excludes construction, payload transfer and worker parking.

The [contended comparison](../perf/src/bin/affinity_contended.rs) uses one
publisher, one owner and one thief. Both structures are capped at seven
tickets. The publisher alternates pinned and movable IDs for 65,536 jobs.
Each consumer spins when idle until the publisher finishes. The test checks
per-ID counts and rejects any stolen pinned ticket. Run the same command
with `--bin affinity_contended`. The [samples](../perf/affinity_contended.csv)
use the same warmup and alternating order as the single-thread comparison.

| Implementation | Median ns/job | Min–max ns/job | Stolen tickets per round |
| --- | ---: | ---: | ---: |
| IndexQueue | 128.09 | 77.57–161.29 | 8,870–22,256 |
| Locked AdmissionDeque | 653.66 | 536.65–782.87 | 13,325–19,409 |

Scheduler placement and the fraction stolen varied significantly.
Both timings moved since the [earlier run](../perf/affinity_contended_unpacked.csv),
so the contended results do not isolate the effect of packed arithmetic. This
measures active contention with retries and thread joins. It gives no
bound on individual starvation or end-to-end task latency.

### Atomic slot lifecycle

`IndexQueue::reserve_mask` selects the lowest free ID and its successor
mask. `release_mask` supplies the bit for a release after clearing that
ID's payload. BoxQueue consumes both helpers. The reservation CAS grants
ownership only on success. Tests cover all 256 input masks.

[The SC lifecycle witness](../crates/verus-memory/proofs/index_lifetime.rs)
combines typed allocation, initialization, mask reservation, pointer swap,
publication, owner or thief claim, release and typed deallocation. A second
path closes the queue between storage and publication and returns the
original allocation to its producer. The proof checks that both paths leave
an empty queue and restore all seven mask bits. Removing the release fails
the capacity assertion. This witness starts from an empty queue, uses one
nonzero-sized value and permits a single intervening close. It uses vstd
raw allocation and atomics. Later weak-memory clients extend this
witness to interleaved operations. Allocator parity with Box remains open.

### Multi-slot ownership and draining

[Inductive SC histories](../crates/verus-memory/proofs/index_history.rs)
extend the single-slot witness to a pool of seven atomic pointer cells.
At each quiescent boundary the mask, ticket word, pointer permissions
and a linear map of initialized payload permissions agree. Insertion
either extends the ordered ticket sequence or returns the same permission.
Extraction removes exactly the selected permission, clears the cell and
releases its credit. A mutant that loads the pointer without clearing
it violates the cell invariant.

The drain proof closes the pool and uses the remaining length as its
termination measure. It returns every outstanding permission in original
FIFO order, including pinned work, and leaves the ownership map empty.
These contracts compose over arbitrary finite sequences of operations.
They assume exclusive use of the pool permissions for each full operation.
Overlapping operations, Rust Box allocator contracts, panic unwinding and
AcqRel refinement require additional evidence.

### Lease visibility on steal and close

[The iRC11 queue proof](../crates/verus-memory/irc11/queue.rs) composes
the source ticket RMW sequence and two separate mask histories. After
a successful steal, the next source reservation sees the emptied slot.
The worker sees the destination's prior release. Its eventual retirement
carries both task initialization and retirement to the next destination
reservation. This assumes the runtime's per-thread ordering between
claim, clearing, source release and retirement. A separate lemma checks a
producer that discovers close via failed Acquire CAS. Owner drains may
intervene. Adjacent slot exchanges still recover the producer's pointer.

[Lease Loom checks](../crates/verus-memory/loom/tests/lease_visibility.rs)
include the actual runtime lease and queue. The observer samples relaxed
payload and completion flags before either join. A relaxed reservation
mutation exposes a stale retirement. With the weak-memory verifier from
[memory.md](memory.md), the matching negative control is

```bash
"$IRC11_VERUS" --cfg lease_relaxed_control crates/verus-memory/irc11/queue.rs
```

Expect the destination's post-retirement visibility assertion to fail.
The checks assume valid per-location histories and program-order edges.
Establishing those premises for every Rust execution remains open.

### Interleaving ownership at atomic cuts

[Split-step SC contracts](../crates/verus-memory/proofs/index_overlap.rs)
let the caller suspend between reservation, pointer storage, publication,
claim, pointer clearing and mask release. A vstd authoritative map records
all slot phases. The pool holds rights to free or published slots. Each
other slot has an exclusive permission that follows its producer or
consumer. The disjointness proof prevents two outstanding permissions for
one ID. Initialization, claim and release each check that permission
against the current map. A stale publication CAS returns the initialized
permission for retry. A close rejection gives the producer the same claim
needed to clear and retire any other slot.

The proof allows arbitrary valid intervening steps between atomic cuts.
The close bit is monotone. Once every private right returns to the pool,
the quiescent FIFO drain theorem applies. The shared invariant must still
be opened and closed around each atomic cut by the caller. These contracts
leave Rust thread scheduling, eventual return of all private rights,
compiler lowering of atomics and iRC11 composition open.

### Conditional shutdown progress

[Shutdown progress](../crates/verus-memory/proofs/index_progress.rs)
assigns four remaining steps to a reservation, three to a staged or
published payload, two to a claim, one to a cleared cell and zero to a
free slot. The split-step contracts check the change in that sum on
every transition. Once a lane closes and new reservations stop, the
sum never increases. At most 28 productive steps remain in a full lane.
An outstanding pre-close caller can still reserve after close, so the
bound starts after the last such success.

The proof permits unbounded finite delays. A live slot must eventually
become free or receive service. Service means a granted turn that advances
the operation, including any necessary retries. An idle poll or stale CAS
does not count as service. Under these assumptions the lane eventually
stays empty with all credits free and no retained pointer permissions.
The proof does not establish OS fairness, a time bound, or return of a
permanently suspended worker. Allowing dispatch without service breaks
the strict decrease in the negative control.

### Slab group retirement

[The SC slab proof](../crates/verus-memory/proofs/slab.rs) pairs each
successful acquisition with a fresh linear token in an authoritative map.
Token zero represents admission. A failed decrement CAS returns the
borrower's token for retry. Successful retirement consumes admission, and
a held group token rules out a zero count. The last release transfers
authority to remove the exact arena identity.

The composition witness inserts into an arbitrary well-formed arena,
claims one group, carries its token through the checked Strong lifetime
loop, and retires before or after that group's final release. Both paths
return the original payload, restore the active ID set and reject the
expired key. Bypassing the last group release violates the zero-count
precondition. Loom also races two groups with retirement while a cloned
member remains. The proof assumes serialization of admission and
retirement, and does not yet refine the concrete mutex, nested allocator
objects or unwinding behavior.

[The post-retirement progress proof](../crates/verus-memory/proofs/slab_progress.rs)
uses the checked group CAS path to derive the effect of a successful or
failed decrement. Once admission has been removed, group count never
increases. Assume every outstanding group's finalizer eventually attempts
its release, and that a losing CAS eventually retries with the refreshed
count. Either that retry succeeds or some other group has already
released. Induction on the finite remaining count proves eventual zero
and a unique final decrement when the suffix starts nonempty. The caller
still has to service that cleanup right. A forgotten lease, an endless
stream of group clones or starvation can violate the assumptions.

### Intrusive admission order

The admission proof tracks three ordered sequences of vector indices.
The first names live payloads in FIFO order. The second names all
vacancies reachable from the free head. The third contains precisely
the movable indices, in the order they occur in the FIFO. Both forward
and backward FIFO links are checked. In the movable chain only the first
entry may have an obsolete predecessor, which is ignored when the count
falls to zero. The proof covers reuse of that predecessor's slot.

The production push, owner pop, theft and unlink bodies instantiate the
same macro as the verifier. The owner returns the first payload. A theft
returns a movable payload and proves every later payload is pinned.
Other payloads stay in order. Removing the tail repair fails the unlink
contract. These results assume successful vector growth below the
sentinel index and serialized changes by the caller.

### Inline byte tickets

`tickets::Word` stores the seven-byte FIFO directly, so many words can
share one scheduler allocation. The channel constructor wraps a single
word in Arc for independent endpoints. The [packed transition proof](../crates/verus-memory/proofs/words.rs)
checks send, receive and close against the original byte-array transition
for all 256 inputs. Unlike an affinity queue, this FIFO returns the
complete first byte from the successful pre-state. Concurrent consumers
race on the same word and can drain after close.

The [comparison](../perf/src/bin/ticket_word.rs) times 8,192 publish/drain
batches of width one or seven with capacity seven. It validates every
returned byte. Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin ticket_word`.
Each row gives median nanoseconds per ticket across 12 alternating rounds
after a warmup in each run. Construction is excluded.

| Width | [Original](../perf/ticket_word_unpacked.csv) | [Packed](../perf/ticket_word.csv) | concurrent-queue in packed run |
| --- | ---: | ---: | ---: |
| 1 | 15.96 | 8.20 | 5.15 |
| 7 | 15.49 | 7.63 | 6.88 |

The packed word reduced single-thread costs. The preallocated comparison
still completed sooner at both widths. Neither case measures wakeup,
allocator overhead or contention between workers.

[The inline CAS proof](../crates/verus-memory/proofs/word_cas.rs) checks
the same commit branch as the affinity queue. It allows arbitrary valid
interference after observation. A failed compare-exchange yields the new
word for retry. An unchanged candidate reports rejection at the earlier
observation. A successful update extends the current accepted or delivered
sequence, even if the raw word has repeated since observation. The receive
contract identifies the exact next byte from the accepted history. The
reply functions distinguish full, temporarily empty and drained after
close. The negative control checks for a retry after terminal drain.
The retry harness also checks a finite schedule with prefix-preserving
histories supplied at the SC observations. Unused ticket lanes remain
zero. Each failed CAS therefore witnesses an actual acceptance, delivery
or closure between observations. A mutation permitting an arbitrary
first unused byte breaks that argument. An eventual quiet attempt
suffices for termination. A particular worker can still starve under
unbounded interference.

### Optional weak ownership

[StrongWithWeak](../crates/verus-memory/src/weak.rs) adds downgrade and
upgrade without changing the layout of Strong. Ordinary Strong users
still allocate once. A weak-capable owner allocates the payload and a
separate shared anchor. Every owner retains both. A weak handle retains
only the anchor. Its mutex protects the optional payload credit during
upgrade and final detachment. A nonfinal drop can bypass the mutex with
a single CAS if at least two physical credits will remain. On success
the CAS has consumed that owner's credit, so the handle skips its ordinary
destructor. A stale CAS returns the handle to the serialized path.
The last active owner clears the anchor credit
and unlocks before destroying the payload. This allows a payload's own
destructor to try upgrading an embedded weak reference. No new unsafe
code is needed. Weak reference cycles do not retain payloads. Strong
cycles and forgotten owners still can.

[The SC proof](../crates/verus-memory/proofs/weak.rs) checks both credit
counts, the production detachment decision and a typed payload lifetime
through arbitrary finite clone and upgrade counts. It verifies destruction
before the last weak handle, then failed resurrection. The proof assumes
the mutex order, valid owner borrows and non-overflowing counts. It does
not verify the mutex implementation or the entire Rust allocator path.
Loom races upgrade with the last release. Strict Miri tests exercise
borrowed data, reentrant drop and panic during destruction.

[Measurements](../perf/weak.csv) use the [upgrade comparison](../perf/src/bin/weak.rs).
Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin weak`.
Each of 12 alternating samples after warmup measures 16,384 attempts.
A successful attempt drops the temporary owner before continuing.
Median nanoseconds per live upgrade were 14.45 for StrongWithWeak and
4.51 for std Arc. Expired attempts measured 4.39 and 0.54 respectively.
The [earlier serialized release](../perf/weak_serialized.csv) measured
18.06 ns per live upgrade versus 4.52 ns for std Arc.
Keep the weak-capable extension opt-in while evaluating faster designs.

[The iRC11 proof](../crates/verus-memory/irc11/reclaim.rs) permits a count
load to observe any counter entry since the locked decrement, including
stale observations during concurrent clone and fast release. For a complete
modification order starting with the locked debit, each intervening
successful RMW borrows an active owner or leaves two credits. Under those
preconditions, the load observes one exactly when the debit went from two
to one. The subsequent final payload release observes earlier releases
and admits no successor on that allocation. The mutex exclusion, legal
borrow sources and correspondence of Rust atomics to the history remain
assumptions. Lowering the fast release threshold to two invalidates the
history induction.

The physical weak-handle witness additionally allocates separate typed
payload and anchor headers. A cell inside the anchor stores a linear
payload right. Upgrade borrows this right after reserving the anchor.
The original owner drops through the fast CAS. A stale release attempt
by the upgraded owner must return its exact handle for the serialized
path. Detachment empties the cell before returning the payload. A weak
observer checks that empty cell before the final anchor deallocation.
The mutex supplies the cell permission and remains trusted.

### Inline work transfer

[InlineQueue](../crates/verus-memory/src/inline_queue.rs) stores seven
arbitrary values directly in AtomicSlot cells. BoxQueue retains its
pointer exchange backend. Both use one private transport for capacity,
publication rollback and affinity. No operation allocates on behalf of
an inline payload. Queue size grows with payload size. No new unsafe
block is required. The existing slot implementation retains its
UnsafeCell contract.

[The SC proof](../crates/verus-memory/proofs/inline_queue.rs) connects
the exclusive slot permission to the packed queue and free mask for any
valid seven-cell state at operation boundaries. Admission, full and
closed rejection, owner, newest and oldest extraction preserve unaffected
slots. A close rejection must return both the original value and its
reservation. Overlap between those cuts still relies on the separate
ticket and slot protocols. Loom tests competing claims and close during
staging. Strict Miri covers send-only values, reuse and destruction.

Run `cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin queue -- --inline`
for word-sized inline values. Omit the final option for boxed values.
Three trials alternate candidate and concurrent-queue order within each
trial, excluding round zero of each. Median milliseconds for 4,096
transfers per producer follow.

| Producer/consumer pairs | [Inline](../perf/inline_transport.csv) | Control | [Boxed](../perf/box_transport.csv) | Control |
| --- | ---: | ---: | ---: | ---: |
| 1 | 0.576 | 0.317 | 0.637 | 0.298 |
| 2 | 1.084 | 0.659 | 2.086 | 1.466 |
| 4 | 27.379 | 27.068 | 11.981 | 27.644 |

The shared host showed large scheduling outliers for eight spinning
threads. The four-pair numbers cannot rank the algorithms reliably.
Allocation-free storage alone did not close the one-pair throughput gap.
The two transports remain explicit alternatives.

[Overlapping inline transfers](../crates/verus-memory/proofs/inline_overlap.rs)
share the [phase ledger](../crates/verus-memory/proofs/support/slot_ledger.rs)
with the pointer transport. A worker must present the matching exclusive
token to initialize a slot or take its value. Other cuts leave occupancy
unchanged. The two-producer witness delays one staged value while another
is published and claimed, then checks both publication and close rollback
of the delayed item. The final slot values and phase map equal the
initial ones. This composes storage permissions at those cuts. The
correspondence of the whole concurrent Rust loop to these steps remains
a separate obligation.

### Raw strong allocation

[The raw transfer proof](../crates/verus-memory/proofs/strong_raw.rs)
instantiates the [production header](../crates/verus-memory/src/strong_layout.rs)
with a permissioned atomic. The nonempty layout is allocated at its
required size and alignment. A checked retain, a failed stale CAS and a
nonfinal release preserve the initialized pointer, its provenance and
deallocation right. At zero, the finalizer receives the exact payload
before deallocation. It borrows the deallocator permission for the
duration of the call. Moving deallocation before the callback must fail
the linear ownership check. The witness assumes a nonzero header layout
and normal return from the callback. It does not model unwinding in
Rust's Box drop glue or independently prove allocator correctness.

### Sealing capacity during shutdown

BoxQueue and InlineQueue now stop new reservations when close returns.
Previously, a producer arriving after closure could reserve a free slot,
stage a payload and roll it back. A continuous stream of rejected
producers could therefore add shutdown work indefinitely.

Each closer first closes the ticket word, then sets bit seven of the
reservation mask with a release OR, even if another caller already
closed the word. Existing holders still return their low bits. A stale
open mask cannot win CAS against a sealed byte. `is_closed` observes
ticket closure and can become true before the seal completes.

[The SC projection](../crates/verus-memory/proofs/transport_close.rs)
checks that stripping the seal recovers the original partition,
including during low-bit returns. The [iRC11 induction](../crates/verus-memory/irc11/transport.rs)
excludes later successful reservations from the modification order.
This establishes the last-reservation boundary once close returns.
Drain still needs eventual service of outstanding holders and queued items.

[The inline shutdown proof](../crates/verus-memory/proofs/inline_progress.rs)
uses the [same rank](../crates/verus-memory/proofs/support/slot_progress.rs)
as the boxed transport. Given a sealed mask and closed ticket word,
the history must preserve the occupancy invariant, permit stuttering
and eventually service each outstanding slot. Then the mask eventually
stays at 255, all seven cells stay empty, the ticket sequence is empty
and all slot rights have returned to the pool. Fair dispatch is still
a premise. A stalled holder can prevent shutdown.

### Sharded storage

[ShardedSlab](../crates/verus-memory/src/shard.rs) assigns each insertion
to an independently locked slab using a caller-supplied affinity hint.
A key stores the shard index and the original generational key.
No global routing counter is required. A surviving lease keeps its own
shard alive. Other shards are released when the pool drops. Occupancy
sums separate snapshots and can span concurrent changes.

[The proof](../crates/verus-memory/proofs/shard.rs) checks the production
placement and routing decisions plus arena identity and generation checks.
It assumes the chosen shard supplies its own slots. Loom races retirement
and remote lease release on separate shards. Strict Miri exercises stale
keys, parallel slot recycling and destruction of unrelated shards. Locks,
allocator behavior and service of pending claim drops remain trusted.

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin shards`.
[Samples](../perf/shards.csv) compare one shard per worker to a single
shared shard under identical scoped insertion, read and retirement.
Each worker executes 8,192 cycles. Excluding round zero, median elapsed
nanoseconds per aggregate operation were 39.02 versus 39.54 for one
worker, 21.86 versus 185.42 for two, and 20.95 versus 165.91 for four.
This is a balanced placement test. A single hot hint can concentrate
contention, and creating extra shards increases cold allocations.

### B46. Bounded timing wheel

`TimingWheel<T>` accepts the next nonzero-width window of integer ticks.
Callers retain rejected values and choose how to handle overflow. Each tick
owns a doubly linked FIFO of arena keys. Cancellation unlinks in constant
time. Sparse expiry uses one bit per bucket and scans at most one turn,
even when jumping to the last representable tick. No unsafe code or new
dependency. The existing arbitrary-precision timer driver retains its tree.

`proofs/wheel.rs` checks the production admission, bucket, scan range and
word masking arithmetic. Every accepted tick lies in the scanned ranges
exactly when due. Every survivor routes to the same bucket after the
advance. A negative control drops the last valid deadline. The list links,
bitmap consistency and traversal loops still rely on Rust and tests.
The differential test compares ordered drains and cancellation across five
widths including partial words, with a reduced run under strict Miri.

`perf/wheel.csv` records ten alternating samples of 128 batches each.
Register within 1,024 ticks, cancel every fourth timer and drain the rest,
checking the resulting order hash. Median nanoseconds per registration
including cancellation and drain were 19.12 / 32.57 (wheel / BTreeMap) at
8 timers, 15.94 / 54.37 at 1,024 and 19.09 / 97.16 at 4,096. These are
single-owner measurements and exclude wakeup and OS latency.

### B47. Timing wheel link updates

`proofs/wheel_links.rs` checks the production append and detach functions.
For a FIFO of distinct keys and a fresh key, registration preserves both
directions of all links and appends at the tail. Arbitrary cancellation
returns exactly the patches for neighbors of the removed entry, preserving
the order and both links of each survivor. An empty head after cancellation
is equivalent to removing the only item. A mutation that reconnects the
predecessor to itself fails verification. Applying patches via arena lookups
and traversing the occupancy bitmap remain separate obligations.

### B48. Timing wheel bit traversal

`proofs/wheel_bits.rs` verifies the production mark, range extraction and
lowest-bit removal operations. The range extraction partitions each word.
The next bit is the least occupied index, all other set bits survive,
and the numeric mask strictly decreases. The proof uses the standard
Verus trailing-zero contract. Retaining a consumed bit fails the negative
control. Iterating across words, looking up mutable arena entries and
the consistency between each head and its occupancy bit remain outside
this word-local result.

### B49. Strong rights bound to raw storage

`proofs/strong_bound.rs` binds each linear credit to the precise
`*mut Allocation<T>` and its authority. The domain cardinality equals the
permissioned atomic count. Borrowing and cloning require a live right.
Successful CAS creates a fresh token. Stale attempts leave the authority
and original deallocator unchanged. Each release consumes its own token.

A terminating history accepts arbitrary finite sequences of selectors and
observed counts, including stale CAS and equal-count reuse. It may release
any owner while another exists. The final owner is reserved for the
caller-supplied finalizer. The history drains all other rights, preserving
the initialized value and original deallocator through every step. The
last release proves singleton ownership before invoking the callback and
returning storage. Reusing a consumed credit fails a linearity control.
This proves serialized cuts under permissioned atomics. The Rust allocator
bridge, interleaving of raw borrows and unwind behavior remain open.

### B50. Strong borrows across count updates

`proofs/strong_borrow.rs` gives every owner a fractional permission for
the initialized raw header. One credit is exactly 2^-64 of the permission.
Even at the largest supported machine count the pool retains a positive
fraction. This accounting exists only in Verus. A borrow holds the
owner's fraction and leaves the atomic permission available to other
owners. Successful retains split off one share, and releases recombine it.

The overlap history reads through a borrowed handle after an arbitrary
finite series of clone attempts and releases by a different owner.
The zero transition recovers the full typed permission and calls the
same raw finalizer as B49. A negative control moves final release before
the last use and must fail borrow checking. The proof allows outstanding
loans across serialized RMW cuts. The mapping from actual Rust threads
to these permissioned cuts is still conditional.

### B51. Two raw allocations with weak observation

`proofs/weak_raw.rs` applies B50 to both the anchor and payload.
A successful fast release combines the corresponding fraction with
the pool, while a stale CAS returns exactly the original fraction.
The upgrade witness keeps the upgraded payload borrow across a fast
release by the original owner. The stale retry then follows the
locked path and detaches the anchor after observing one payload credit.

The payload finalizer performs its own read of the anchor's PCell and
observes an empty slot before payload deallocation. A weak observer
rechecks the slot after the active anchor credit is returned. Final
anchor release consumes the empty cell inside its own callback.
Substituting the stale pre-decrement count breaks the closure assertion.
The lock granting the cell permission, unwinding in user destructors
and the mapping from Rust Box to these raw allocations remain trusted.

### B52. Retirement inside the raw lease finalizer

`proofs/slab_raw.rs` sends a generational key and its checked group token
through B49's arbitrary finite clone and release history. Retirement has
already closed admission. Only the last physical release runs the callback
that consumes the token, performs the zero-count CAS, removes that exact
generation and restores arena membership. The old key fails lookup after
return. Replacing the generation with zero fails the removal precondition.

The callback owns the protected arena for the duration of this witness.
It models a single retired group in an arbitrary valid arena. It assumes
access granted by the arena mutex and abstracts the arena and node
retention fields in Claim. The proof does not claim a concrete layout
match between its receipt and the entire Rust Claim.

### B53. Raw node inside the raw lease callback

`proofs/slab_node.rs` extends B52 to two allocations. The arena entry
holds a physical share of the node containing the logical group counter
and payload. Acquisition clones this share before incrementing the group
counter. The lease carries the other share through the physical history.
On last release it consumes the logical ticket, removes the retired entry
and releases the arena's share. The original payload remains readable
through the claim after the key becomes stale. Only then can the claim
return the last node share and finish its own allocation callback.

The arena proof now exposes both fresh and reused identities, including
the reused generation. The witness restores the original membership in
an arbitrary valid arena and verifies the returned payload. A mutation
attempting both releases with the same physical node right fails. The
outer slab handle and mutex are still represented by exclusive arena
access. The witness transfers the payload out of the node and assumes
normal return, leaving Rust destructor behavior separate.

### B54. Reservation bit scan

`IndexQueue::reserve_mask` now uses a trailing-zero count and clears
the least set bit by subtraction. The reservation proof checks both
the precise chosen index and the absence of lower eligible bits.
The public API rejects zero and the shutdown bit before selection.

`perf/reservation.csv` compares the previous branch chain with the
production decision. The runner checks all 256 masks, then alternates
measurement order across twelve rounds of 1,048,576 decisions each.
Medians in nanoseconds per decision were 1.406 versus 1.931 during
sequential filling and 1.430 versus 1.879 on varied masks. Always
selecting slot zero in an empty queue cost 1.401 versus 1.265. This
tradeoff concerns the pure decision only. The measurement excludes CAS
contention and does not establish a scheduler throughput improvement.

### B61. Conditional progress to physical reclamation

The [shared retirement suffix](../crates/verus-memory/proofs/support/retirement.rs)
begins after the last successful clone and new borrow. It tracks finite
sets of live owners and loans indexed by owner and loan identity.
A step may stutter, end one loan, release an unborrowed owner, or finish
finalization after the live set empties. Service means outstanding loans
eventually end, enabled owners eventually release and finalization
eventually returns. No deadline or bounded delay is assumed.

The rank counts live owners, outstanding loans and the outstanding
finalization. It decreases at every productive step. An initially
nonempty live set therefore has one last release with no loans
remaining, followed by one finalization and a permanently freed state.
A forgotten credit, a cycle, an unending borrow or a nonreturning
destructor can violate service.

[The raw drain](../crates/verus-memory/proofs/strong_progress.rs)
consumes one typed fractional share per owner in that schedule. It
skips stutters and loan returns when selecting the next release.
The last share recovers the full pointer permission, invokes the
callback and passes the original provenance and deallocator to
`deallocate`. [The iRC11 projection](../crates/verus-memory/irc11/strong_progress.rs)
indexes releases by the remaining count. The resulting last RMW sees
every earlier release, including across a prefix with Relaxed clones.
For an outstanding loan its return precedes the unique release of
its owner. The owner's release view carries that loan's accesses to
the finalizer.

Both proofs use the same schedule. They assume its correspondence to
the Rust borrows and complete RMW history. The raw model retains the
allocator, permission and normal-return boundaries in B42. Controls
reject releasing a borrowed handle and removing the view order from
borrow to release. Loom checks two owners' publications at the final
destructor. Miri keeps a loan across two remote drops before releasing
its last owner.

### B62. Executable weak-atomic destruction

[The iRC11 drop client](../crates/verus-memory/irc11/strong_drop.rs)
combines B61's service schedule, per-owner view tokens and fractional
raw pointer permissions in one executable proof. It uses
`PAtomicWeakUsize::fetch_sub_wrapping` with the production release order.
The contiguous counter history forces the RMW to read the last count.
Every release imports earlier views and adds the current owner's view.
The zero transition alone recovers the full pointer permission. The
callback requires the acquired views and borrows the live deallocator
before the client returns the exact region to the allocator.

The drain takes an initial count from the supplied owners and consumes
their permissions in schedule order. Its final view contains all
supplied views and all prior releases. Removing Acquire or invoking
the callback after deallocation fails a control. The client assumes
a valid initial pool, contiguous history, a per-owner view covering
the corresponding loan returns and normal user callback completion.
It reasons over serialized release cuts under weak atomic semantics.
The Rust thread scheduler, Box conversion and destructor glue remain
outside that client.

### B63. Establishing the weak-atomic pool

[The construction client](../crates/verus-memory/irc11/strong_create.rs)
allocates the exact typed header and initializes a weak atomic with a
singleton history. One share is split off for the original owner. The
checked production retain decision now runs a weak-memory strong CAS.
A success extends the contiguous history and splits one further share.
The failure case uses only the unchanged history. It deliberately
ignores the returned count because of the pinned iRC11 failure
specification described above.

One executable witness constructs the B61 schedule for either retain
outcome, allowing arbitrary finite loan and callback delays, then runs
the B62 drain through deallocation. Another keeps a real reference
through the first share across the clone attempt and a possible peer
release. It reads the original payload and checks that a successful
peer release contributes its view to finalization. Moving that last
read after the release fails borrow checking. The abstract schedule
and typed reference witnesses are separate. No proof of full Rust
retry-loop liveness or allocator equivalence is claimed.

### B64. Bounded strong retry under finite interference

Strong clone now shares the production retry decision already used for
packed queue words. The [retain client](../crates/verus-memory/irc11/strong_retry.rs)
checks both success and failure. A failed CAS preserves ownership and
supplies the exact next expected count. It reads a timestamp strictly
later than the initial Relaxed load. Each subsequent miss advances the
timestamp again. Consequently the number of failures cannot exceed the
distance from the initial read to a finite final timestamp.

This conditional bound needs the actual Err observation, monotone
history and a continuing caller. The proof uses iRC11's update-failure
relation directly because the pinned wrapper supplies a different
argument. Saturation still rejects a retain before any CAS. Resetting
the retry count to zero fails the mutation control.

### B65. A live root borrow across arbitrary peer churn

The [lifecycle client](../crates/verus-memory/irc11/strong_lifetime.rs)
holds a typed reference from allocation through a finite sequence of
Relaxed loads, checked retain attempts and sibling releases. Each issued
sibling receives an attempt index and a fractional share. The ledger
keeps the index outstanding or published until all siblings have been
drained. After a final use of the reference, the root releases its share,
runs the supplied callback and deallocates the original storage. Its
final view contains every issued sibling's supplied release view. Dropping
that input view fails the loop invariant in the negative control.

The witness chooses the newest live sibling for each release. It models
finite, serialized access to the atomic permission and uses an explicit
finite service schedule for the last owner. It assumes the callback
returns. Rust unwinding and real thread scheduling remain outside this
theorem.

### B66. Positive live-count observations

The raw pool now preserves positivity at every timestamp preceding its
latest write. Even a stale Relaxed load through a live share observes
a positive value. The shared production retain check can therefore
reject a loaded value only at saturation. CAS failure still requires
the separate retry argument. The zero transition ends the pool. A
control that retains positivity only at the latest timestamp fails to
verify the actual load.

### B67. Physical credits on the weak-handle fast path

The [anchor client](../crates/verus-memory/irc11/strong_anchor.rs)
uses the same checked release branch as StrongWithWeak. Its Relaxed load
and AcqRel CAS operate on the allocated header. A successful CAS rejoins
exactly one fractional share, preserves the caller's view in the release
history and leaves at least two credits. On refusal or a lost CAS the
slow path receives the original share and the pool is unchanged. The
proof ignores the wrapper's failure value. Reporting a successful debit
without performing the CAS fails the control.

### B68. Physical detachment after the local release

The [slow path](../crates/verus-memory/irc11/strong_detach.rs) tracks
the timestamp written by the active owner's release. With no intervening
write, the following Acquire count load must see that timestamp. The
production detach branch either keeps the anchor and its physical
share or clears the pointer before releasing the last share. Only the
latter case reaches the supplied callback and deallocation. Erasing the
local timestamp bound breaks the load proof.

This client assumes exclusive access to the option and serializes the
count operations. The mutex implementation and possible fast-path
updates between the decrement and load need separate reasoning.

### B69. Interleaved count load through physical destruction

The [interleaved client](../crates/verus-memory/irc11/strong_window.rs)
connects the existing iRC11 count-window theorem to the Acquire load
on the allocated header, the production detach branch and physical
release. The observed count may differ from the latest count after
external clones or fast releases. They still agree on whether only the
anchor remains. A detached payload reaches its callback with both the
local debit view and all previously published views, then releases the
storage. The other branch returns the identical pool and anchor share.

This assumes the latest pool matches the end of the supplied successful
RMW history, and the caller holds the anchor lock throughout the window.
The witness does not derive exclusion from the Rust mutex implementation.

### B70. Secondary allocation lifetime after payload detachment

The [two-pool client](../crates/verus-memory/irc11/strong_collect.rs)
instantiates the raw iRC11 proof for both payload and anchor. A PCell
stores the anchor's payload share. The last active decrement and local
count load transfer that share out of the cell. A callback through the
still-live anchor observes the empty slot before payload storage is freed.
The anchor's active share then publishes the payload destruction view.

For any positive finite number of surviving weak shares and a service
schedule covering them, the last releaser consumes the empty cell and
deallocates the anchor. Its view includes prior payload releases, anchor
releases and every weak holder's supplied view. Resetting the view
between deallocations fails the control. This suffix starts with two
live pools and a supplied exclusive cell permission. Rust mutex guard
acquisition, leaked weak handles and unwinding remain separate concerns.

### B71. Racing owner release with a panicking destructor

The Rust weak suite now races an upgraded owner and the original owner.
Both publish independent Relaxed writes. The destructor checks both,
attempts reentrant upgrade, and deliberately unwinds. Exactly one thread
must receive the expected panic. Field cleanup runs once and the surviving
weak handle stays closed. All four weak tests passed strict-provenance
Tree Borrows Miri. The non-panicking Loom counterpart covers the two
publication edges and exactly-once finalization in the real implementation.
All twelve storage models passed. These tests exercise Rust unwinding
outside the normal-return proof.

### B72. Production slab header and retry branch

Node layout and ordering choices now come from a single header macro.
The Rust logical counter also reuses the same retry branch as physical
ownership. The [slab proof](../crates/verus-memory/irc11/slab.rs)
executes the production debit decision for successful and failed CAS
relations. Success returns the key exactly at zero. On failure the
actual winner becomes the next expected value. Resetting it to zero
fails the control. The earlier finite retry bound still requires a
live group and a suffix after retirement.

### B73. Physical node access and logical CAS

The [weak-atomic node client](../crates/verus-memory/irc11/slab_node.rs)
constructs a logical counter inside the physical Strong allocation.
It accesses the Node through a borrowed fractional share. A successful
group release consumes an authoritative per-key group token, publishes
the releasing view and grants removal only at zero. A failed CAS returns
the exact token and leaves the logical ledger unchanged. Weakening the
production AcqRel debit to Release breaks the iRC11 proof. Initialization
and this release cut still use separate input views for the two atomics.

### B74. Arena retirement to physical node destruction

The [slab suffix](../crates/verus-memory/irc11/slab_retire.rs)
instantiates the verified arena cells with the exact typed Node pointer
and an owned physical share. Given the exhausted group ledger and the
winning release view, retirement expires the generation, drops the
removed share, then drains the other physical owners under the same
service condition used for Strong. This covers the final lease holder
as well as earlier group owners paused after their logical decrement.
The final view includes every group contribution and every outstanding
physical owner's supplied view. Forgetting the remover's view fails the
control. The receipt starts at logical zero and requires at least one
physical owner beyond the arena.

### B75. Last logical claim through arena and physical node retirement

The same slab client now starts one CAS earlier with a live logical
group and a selected physical holder. A miss preserves the group, arena
cells, free list, pool, physical shares and monotone views for retry.
A win passes the exact returned key and acquired view to arena removal.
The physical drain then retires the original node under the service
condition. Substituting the claimant's pre-CAS view fails verification.
The theorem assumes one remaining logical group and a supplied
valid schedule for the physical owners.

### B76. Physical reservation before group acquisition

The [claim client](../crates/verus-memory/irc11/slab_claim.rs)
checks the retirement flag, loads and retains the physical allocation,
then reads and attempts the logical increment through the new share.
Successful acquisition returns both rights. A failed physical attempt
leaves all groups untouched. A failed logical attempt keeps the acquired
physical credit and returns no group. The control that discards this
credit fails verification. The logical count stays bounded by physical
ownership. The proof assumes an open admission token, the protected
retirement flag and a fresh ghost group identifier.

### B77. Immediate retirement without leases

The same arena proof now covers retirement when the entry is the sole
physical and logical owner. The production retirement flag closes
before CAS. A miss returns the admission token and live pool to the
retry loop without changing the arena cells. Success removes the stored
share, proves the key expired and returns the original value through
physical deallocation. The final view includes both logical and physical
release contributions. Omitting the retirement flag update fails the
control.

### B78. Retirement after logical drops with delayed physical owners

Retiring the last admission now accepts any finite number of physical
holders left after their own group CAS. The immediate and delayed cases
use one arena-removal function. Zero peers require no service assumption.
With peers, the drain receives their exact physical shares and views.
Both cases acquire previous physical and logical release contributions.
A failed CAS preserves the delayed holders for retry. The slab controls
cover both pre-CAS and post-CAS view loss.

### B79. Conditional progress for retired groups

The [logical service client](../crates/verus-memory/irc11/slab_progress.rs)
reuses the ownership schedule from Strong. Starting at admission debit,
each scheduled group release must have a corresponding successful CAS.
For finite initial groups under the service condition, the final count
is derived to be zero. Exactly one release returns the key. Every
outstanding group loan ends before its release and its supplied read
view reaches the last CAS. A failure chain already observing retirement
is bounded by the initial group count when its history ends at that CAS.
Removing the release correspondence fails the control. This proof
assumes fair release service and does not guarantee mutex fairness.

### B80. Zero-sized and allocated BoxQueue payloads

The [raw box permission](../crates/verus-memory/proofs/support/raw_box.rs)
now handles every sized payload. Nonempty values carry a typed region
and exact deallocation permission. Zero-sized values receive independent
initialized permissions at an aligned non-null address and never free
allocator bytes. The SC pointer exchange consumes the permission once
and proves that a second destructive claim sees null. The new strict
Miri test uses two equal-address 4096-aligned zero-sized objects and
checks independent drop counts after stealing, reuse and queue teardown.
The Rust Box allocator and conversion functions remain trusted.

### B81. BoxQueue pointer cuts and typed reclamation

The [weak-memory box client](../crates/verus-memory/irc11/box_raw.rs)
combines free-mask reuse, ticket publication and a destructive pointer
exchange with the shared raw box permission. A tracked publication
contains the exact put event and its initialized region. The adjacent
take acquires that event and moves out the exact value. Only nonempty
regions are deallocated. A following exchange reads null. Trying to
consume the same publication twice fails the ownership control.

The pinned iRC11 vstd lacks an executable AtomicPtr wrapper. The client
therefore assumes valid RMW events and the pointer returned by the
exchange. The SC client exercises the permissioned pointer swap directly.

### B82. Reused cell with outstanding returned boxes

The [reuse proof](../crates/verus-memory/irc11/box_reuse.rs)
allows arbitrary exchanges between two publication and take pairs on
the same cell. Each consumer has its own receipt. Both may retain their
owned boxes and consume the later value first. The observed address
can coincide only for zero-sized values while both permissions remain
live. Even then, distinct modification-order timestamps prevent either
receipt from being paired with the other's take. The control weakens
the strict timestamp separation and loses this distinction. This model
delays consuming the returned allocation, not releasing the queue slot.

### B83. Deriving pointer adjacency from ticket and mask histories

The [routing client](../crates/verus-memory/irc11/box_route.rs)
uses the latest rising edge of a ticket or free bit. The shared
[grant lemma](../crates/verus-memory/proofs/support/latest_grant.rs)
proves this edge is the unique source of the later successful claim.
For the same pointer cell before and after the interval, the acquired
view forces the next swap to read the latest timestamp. This derives
pointer adjacency and ties both reservation and consumption to raw
permissions. The mutation that removes the maximum timestamp bound
fails. The input still identifies a latest rising edge, supplies the
slot history and assumes that the reservation protects it from unrelated
writes.

### B84. Shared slot ledger with raw pointer ownership

The [box ledger](../crates/verus-memory/irc11/box_ledger.rs) ties the
same seven-slot authority used by the SC proof to the typed iRC11
publication. Reuse requires a free lease and its mask history. Ticket
publication surrenders the initialized lease. A successful pop acquires
the claimed lease, consumes the raw receipt and restores the free phase.
A failed publication can instead roll back with the still-private lease.
Both paths return the exact value and preserve the maximum timestamp
for the next generation. Skipping the returned phase fails verification.
The client models the ledger at operation boundaries and assumes the
matching RMW histories.

### B85. Initial placement and exclusive queue teardown

The [initial client](../crates/verus-memory/irc11/box_initial.rs)
handles a singleton null pointer history without assuming a previous
generation. Exclusive destruction now covers untouched, previously
emptied and still-published cells. The published branch consumes the
typed receipt and returns the precise value for destruction. Inverting
the null test fails verification. The shared ledger explicitly includes
all seven slot keys in its authority domain. This also rules out
unconstrained lookup of an absent slot in the empty teardown branch.
The SC index and inline overlap and progress clients passed again with
the stronger invariant.

### B86. Reservation CAS and post-close retries

The Rust transport now uses the same retry branch as tickets. Both
proof clients share the executable seven-bit selection logic. The
[mask history](../crates/verus-memory/irc11/box_mask.rs) proves that
a successful reservation removes the selected bit. A failed CAS that
reads the seal or any subsequent credit return must stop before another
attempt, including a stale read of an earlier post-seal word. Reusing
the failed open snapshot instead of the winner fails the control.
Earlier pre-seal observations still depend on interference and freshness.
The two queue suites passed 11 Loom models and nine strict Miri tests.

### B87. No unbounded failed reservation chain after seal

The [retry rank](../crates/verus-memory/irc11/mask_progress.rs)
counts the open timestamps still reachable from an unsuccessful
reservation. A retry observing another open value must advance its
timestamp. The last pre-seal observation permits one final retry.
Subsequent returned-credit writes only expose closed words, even when
the mask history keeps growing. Every finite retry chain obeys the
bound and an infinite chain of these failures is impossible. The proof
requires preserved observations in the same sealed history and the
production winner-to-expected update. It does not schedule suspended
producers or guarantee success before close.

### B88. Executable victim selection and wrapped stealing

The production reverse scan now has a [shared proof](../crates/verus-memory/proofs/steal.rs).
For a total predicate with stable answers it terminates after at most
the initial length in probes, selects the newest eligible value and
preserves survivor order through either a front pop or gap closure.
An unsuccessful scan leaves the ring unchanged. Inverting the predicate
fails the control. Rust still accepts stateful predicates. A new strict
Miri test checks descending callback order and an intact wrapped deque
when a callback unwinds. The predicate's own termination is a premise.

### B89. FIFO and worker progress with continuing arrivals

The [shared service theorem](../crates/verus-memory/proofs/support/queue_service.rs)
follows one queue occurrence by position. A later append cannot move it
backward. Any removal ahead shortens its wait. The theorem requires that
from every nonempty state a future step removes the head or the queue
becomes empty. Under this condition each occurrence has a finite, unique
removal event even with duplicate jobs, recycled slots, missed probes,
thieves and continuing arrivals. Keeping a position fixed when a job
ahead leaves fails the control.

The [ring and steal](../crates/verus-memory/proofs/steal_progress.rs)
client checks append, rejection, front pop and predicate-selected
removal against these steps. The [worker admission](../crates/verus-memory/proofs/admission_progress.rs)
client connects indexed append and dispatch and frames the values of
surviving links. The caller supplies serialized access and head service.
This does not guarantee OS scheduling or fairness of a thief alone.

### B90. Worker payload projection

The admission service client now interprets each ordered link as its
actual payload. Submission appends the exact value. Dispatch removes
the selected occurrence and returns its payload. Remaining payloads
appear in their original order even when slot indices are recycled.
The shared progress theorem therefore applies directly to a sequence
of job values rather than relying on stable physical slot identities.

### B91. Worker steal and destination accounting

The [gated dispatch client](../crates/ritsu/proofs/steal_dispatch.rs)
composes indexed removal with the production apply_returns and
transfer_live bodies. It proves that a successful steal selects a
movable payload, preserves surviving owners, subtracts one source
reservation and adds one destination reservation after reconciling
pending returns. Source-side pending returns remain covered. Omitting
the change of reservation owner fails the control. This proof models
owner identity as a worker index. It assumes both inbox locks and
the runtime's capacity checks. Arc downgrade, bitmap notification and
polling are outside this step.

### B92. Move the shorter side when stealing

StealDeque now moves at most the shorter of the two surviving ranges
when removing a non-head job. The [prefix proof](../crates/verus-memory/proofs/support/erase_prefix.rs)
checks every production move, wraparound, the final head advance and
survivor order. Omitting the head advance fails verification. Fourteen
strict Miri storage tests passed, including wrapped positions and
stateful predicate unwinding.

The [fixed-distance comparison](../perf/src/bin/steal_distance.rs)
repeatedly removes and requeues an eight-word payload in a 128-job
deque. Eight alternating runs of both builds used stable rustc -O,
12 rounds per position and 4,096 operations per round. Each binary
also times VecDeque and checks final payload order. Local medians in
nanoseconds per operation follow. Shared-host variation also affected
the reference, so small differences near the tail are inconclusive.

| Offset from head | [Suffix only](../perf/steal_suffix.csv) | [Shorter side](../perf/steal_distance.csv) | VecDeque alongside shorter side |
| ---: | ---: | ---: | ---: |
| 1 | 352.23 | 119.10 | 59.74 |
| 31 | 274.31 | 142.92 | 62.40 |
| 63 | 187.14 | 175.83 | 66.02 |
| 120 | 24.75 | 23.01 | 21.68 |
| 127 | 11.24 | 9.88 | 7.47 |

The generic deque still trails VecDeque. This change affects predicate
steals. Indexed worker admission already uses direct links.

### B93. Split the wrapped scan at the physical boundary

Two decreasing loops now scan the wrapped tail and the original front
range in reverse logical order. Each loop uses a contiguous physical
offset. The shared proof checks both ranges under the same predicate
contract and the earlier unwinding test covers a stateful callback.
The [updated comparison](../perf/steal_split.csv) used the B92 settings.
Local medians at offsets 1, 31, 63, 120 and 127 were 96.62, 123.96,
159.79, 20.60 and 9.88 ns per operation. VecDeque remained faster on
the longer scans. No claim is made for other element sizes or machines.

### B94. Seven-cell ownership and physical queue identity

The [board proof](../crates/verus-memory/irc11/box_board.rs) binds
each tracked cell to the queue ledger identity and the pointer location
assigned to its index. The supplied layout separates seven pointer
locations, the FIFO and the free mask. Untouched slots start free.
First placement, ticket publication and destructive consumption preserve
the layout and every unrelated cell. Consumption requires the return
RMW on this queue's mask and carries the initialization view into that
return. Removing one physical cell twice fails the control.

These checks assume the actual layout has distinct atomic locations
and the input cuts describe their modification orders. The projection
still models the ledger across whole operations.

### B95. Per-cell publication and recycle records

The board now records each initialized cell as private, visible through
one exact FIFO update or free through one exact mask update. Reuse
must consume that recorded mask update as the source of its reservation.
The next pointer event advances the cell timestamp by one. A successful
claim must refer to the recorded FIFO event. A rejected publication
uses its private lease, returns the exact payload and records the actual
mask return. Retaining a private marker after rollback fails verification.

### B96. Whole-queue exclusive destruction

The [seven-cell teardown](../crates/verus-memory/irc11/box_drain.rs)
consumes a board with no in-flight leases. Each supplied final exchange
must target the assigned location. Exactly the published cells yield
their original payloads and acquire their initialization views. The
client collects these values to identify the destructor inputs. It
does not model Rust's drop glue. Skipping the seventh cell fails the
control. A strict Miri test independently injects one destructor panic
at each of the seven queue positions and checks that every payload
still drops once. All seven BoxQueue tests passed.

### B97. Packed ticket publication and raw cell lease

The [packed board client](../crates/verus-memory/irc11/box_packed.rs)
uses the SC phase projection and executable packed-word append to
compute the candidate FIFO update. A matching successful CAS publishes
the exact initialized cell. The ticket rises in the actual encoded
word, including pinned tickets. Closed queues and failed CAS attempts
preserve the entire board and return the original lease for rollback
or retry. Dropping the failure guard breaks the publication proof.
The caller supplies the successful RMW relation at the computed word.

### B98. Owner pop to typed payload and mask return

The packed client now verifies a successful owner pop on an open or
closed FIFO. The shared packed shift selects the first index and strips
the affinity tag. Its ticket must fall at that CAS. The tracked board
then supplies the initialized payload to the destructive pointer take.
The returned mask bit restores the concrete FIFO and ownership
partition, preserving a pre-existing seal. Omitting that bit fails
verification. This composition assumes no unrelated mask updates
between the word snapshot and the return RMW.

### B99. Delayed owner after the FIFO claim

The [split client](../crates/verus-memory/irc11/box_split.rs) now
returns a linear claim lease at the successful FIFO shift. A sequence
of unrelated board updates preserves the exact cell, winning event
and lease. Resuming uses a fresh mask and FIFO snapshot. The pointer
exchange and mask return still share that snapshot. Substituting a
reservation lease for the claim fails verification.

### B100. Holding a detached allocation across mask recycle

The [detachment proof](../crates/verus-memory/irc11/box_hold.rs)
splits the pointer swap from the mask OR. Between them an arbitrary
number of unrelated updates preserve the drained slot and exclusive
return lease. The OR publishes the empty slot while retaining the
allocation in the caller. If a fresh occupant arrives before payload
consumption, the original typed permission still authorizes deallocation.
For nonzero-sized values the simultaneous live allocations have distinct
addresses. Removing the disjointness argument breaks this result.
The pinned iRC11 library still requires pointer RMW witnesses.

### B101. Reservation to first or repeated placement

The [reservation client](../crates/verus-memory/irc11/box_reserve.rs)
uses the production bit selection and a matching mask CAS. A successful
reservation owns the exact slot while leaving the pointer untouched.
After unrelated updates, the caller places the allocation using a fresh
projected partition. A virgin slot requires the initial null history.
Reuse derives the immediate null predecessor through the latest mask
return, even when the free mask has since been sealed. Bypassing this
pointer predecessor proof fails verification.

### B102. Closing between placement and publication

The [rejection client](../crates/verus-memory/irc11/box_reject.rs)
runs the same packed publication decision on a sealed FIFO. The
submitter gets back the exclusive lease. There is no matching FIFO
ticket. The rollback claim uses the shared detachment path, yielding
the original allocation and a return lease for the delayed mask OR.
Leaving the cell private after transitioning the ledger fails verification.

### B103. Shared destructive swap branch

[Cell::take](../crates/verus-memory/src/box_queue.rs), the SC
pointer client and iRC11 teardown now share the same
[conditional extraction](../crates/verus-memory/src/box_extract.rs).
Only a non-null swap result evaluates the ownership recovery expression.
Reversing the condition breaks the duplicate-take proof. The production
allocator boundary remains Box::from_raw. Verification substitutes
typed raw read and deallocation. SC and iRC11 teardown verified,
47 memory tests, 11 Loom cases and 10 strict-provenance Tree Borrows
Miri cases passed, as did Clippy and Ohm.

### B104. Work stealing to raw payload detachment

The [thief client](../crates/verus-memory/irc11/box_peer.rs) checks
both production victim policies against packed phase ownership and the
shared CAS response branch. A winning reply identifies a movable entry
in an open FIFO. The matching iRC11 history gives the current grant,
which authorizes the same destructive exchange as the owner. Skipping
the CAS result check fails verification. As for owner claims, the
successful event and corresponding current snapshot are inputs.

### B105. Eventual physical emptiness after both seals

The [weak-memory drain client](../crates/verus-memory/irc11/box_progress.rs)
uses the same seven-slot progress argument and free-mask lemma as the
SC inline queue. First or repeated placement, rejection, FIFO checkout,
pointer extraction and mask return each prove the required single-phase
transition. After both seals, every serviced slot consumes one of at
most 28 remaining steps. Idle and failed CAS steps can stutter. Eventual
service for every occupied slot implies a permanent closed empty FIFO,
all mask bits returned, every lease pooled, and null last pointers in
all touched cells. An indefinitely suspended owner violates the service
premise. A returned box can live past queue shutdown. Permitting new
reservations after sealing breaks the progress proof.

### B106. Executing the weak mask return

The [mask word client](../crates/verus-memory/irc11/box_word.rs)
executes PAtomicWeakU8::fetch_or with the production release ordering.
The shared [history lemma](../crates/verus-memory/proofs/support/history_dense.rs)
forces an RMW to read the current value when modification timestamps
are contiguous. This derives the returned mask event that the board
previously received as an input. The ownership check consumes the
detached lease while retaining the typed allocation. Weakening the OR
to Relaxed fails verification. The mask permission and board must still
be supplied together at the linearization point.

### B107. Executing the weak reservation CAS

The [reservation loop iteration](../crates/verus-memory/irc11/box_issue.rs)
uses the shared candidate and retry code with PAtomicWeakU8::compare_exchange.
A winning Acquire imports the previous empty-cell view from the current
mask message and issues one reservation lease. The release OR now
re-establishes visibility for every free slot. On a CAS miss the
permissions and ledger remain unchanged. The pinned library models the
failed load with the expected value, so the proof uses only inequality
and unchanged permissions on that path. The Relaxed success mutation
fails verification.

### B108. Executing the weak FIFO publication CAS

The [FIFO client](../crates/verus-memory/irc11/box_fifo.rs)
executes PAtomicWeakU64::compare_exchange with production orderings.
It computes a candidate from an open non-full snapshot. A CAS miss
leaves the private lease and physical ledger unchanged. Success proves
the snapshot matches the current history before transferring the lease.
The new FIFO message covers the placement view of every published slot.
Removing release semantics breaks the history proof. The failure path
uses the same restricted facts as B107.

### B109. Executing weak owner and thief claims

The [claim client](../crates/verus-memory/irc11/box_take.rs)
computes owner, oldest-thief or newest-thief candidates on a possibly
stale packed word. No selection or a failed CAS leaves all permissions
intact. A successful weak-atomic client CAS validates the candidate
against the current board, imports the placement view of the current
occupant and returns its unique lease. An identical prior FIFO image
grants no rights. Substituting a reservation for the claim fails.

### B110. Single invariant for two atomic words and seven pointer histories

The [machine client](../crates/verus-memory/irc11/box_machine.rs)
owns the mask and FIFO permissions together with the board. Singleton
histories for the initial mask and zero FIFO establish both visibility
invariants. Reservation and first or repeated pointer placement preserve
them. Deleting the successful reservation timestamp advance fails
verification. The caller still supplies distinct physical locations
and matching pointer exchange events.

### B111 and B112. Preserving both histories through transfer

[Dispatch](../crates/verus-memory/irc11/box_dispatch.rs) verifies
publication, owner claim and both thief policies with the same machine
invariant. A matching byte snapshot implies a matching current word,
and the lease confirms the current phase. Failed attempts preserve
both histories. [Completion](../crates/verus-memory/irc11/box_cycle.rs)
checks the pointer exchange and executes the release OR, returning a
typed allocation to the consumer. Each change to one word preserves
the other permission and its visibility invariant. Mask operations use
a ghost FIFO projection without a second runtime observation. Omitting
either history advance or the mask update fails verification.

### B113. Closing the two physical words

The [close client](../crates/verus-memory/irc11/box_close.rs)
executes the FIFO CAS and mask OR separately. A stale CAS loss leaves
the machine unchanged. Successful closure preserves every outstanding
slot and both message invariants. A competing closer can complete the
mask OR again after a delayed first closer. Omitting the physical seal
bit contradicts the authoritative history.

### B114. Conditional progress over the combined weak machine

Each machine cut now proves the same transition contract. From the
first state after both seals, that contract preserves both seals and
the physical layout. The [progress proof](../crates/verus-memory/irc11/box_progress.rs)
projects this run to the shared seven-slot rank. Under eventual service
it derives permanent physical emptiness and current values of both
atomic histories, including the all-free mask. The runtime must still
supply a run of these cuts, pointer-exchange witnesses and fairness.
Removing seal persistence fails verification.

### B115. Executing weak FIFO observation

All successful FIFO updates preserve the set of valid historical
images. [The observation client](../crates/verus-memory/irc11/box_observe.rs)
runs PAtomicWeakU64::load with the production Acquire ordering and
decodes the result into eight bytes with the proven little-endian
projection. Every observed word is structurally valid. A stale seal
implies a current seal, while a stale open word alone grants no rights.
Removing the historical image invariant breaks the observation proof.

### B116. Close observation through both seal operations

The [shutdown client](../crates/verus-memory/irc11/box_shutdown.rs)
uses the production close macro. It executes a weak Acquire FIFO load,
attempts the AcqRel seal when needed, and runs the release OR even on
the already-closed path. The first flag agrees with the winning FIFO
transition. CAS failure leaves the machine intact for retry. Making
the OR exclusive to the first closer fails verification.

### B117. Executing weak mask observation

The [admission client](../crates/verus-memory/irc11/box_admit.rs)
executes a Relaxed mask load and the production candidate check.
An observed empty or sealed mask returns without changing ownership.
A successful CAS repairs the connection to the current mask even after
an older observation. A sealed observation implies a current seal.
Removing the historical open-mask property breaks this last proof.

### B118. Avoiding repeated verification in the control suite

The control suite checks the exact include chain from the admission
client through the raw pointer client. One 220-obligation positive run
covers the 22 entries on that chain. Independent branches retain their
own positive runs. All targeted mutations still run independently.
Disconnecting a proof now fails the include guard before verification.

### B119. Weak FIFO observation through owner and thief decisions

The [poll client](../crates/verus-memory/irc11/box_poll.rs)
connects the actual Acquire observation to the candidate and winning
CAS. A no-work result means that the observed word was empty for the
owner, or blocked for that thief. It says nothing about a concurrent
later enqueue. Strengthening the assertion to the current word fails.
Successful claims still require the current board and return its lease.

### B120. Excluding stale full observations

[The capacity client](../crates/verus-memory/irc11/box_vacant.rs)
checks the historical condition needed for a producer to observe
a writable or closed FIFO. The current projection excludes a full
word whenever any tracked slot is absent. The claim RMW creates
a lower bound on observable timestamps, and later views carry the
bound across unrelated history updates. Removing the historical
condition permits a stale full observation and fails verification.

### B121. Vacancy survives all machine operations

The [shared vacancy lemmas](../crates/verus-memory/proofs/support/box_room.rs)
now cover every unpublished slot. A successful ticket removal resets
that slot's observation bound. Pointer exchanges, aborts, mask returns,
new reservations and unrelated FIFO updates preserve it. The machine
starts with capacity and every client preserves it. A submitter with
a private placement lease can therefore run the Acquire load and CAS
without an independent no-full assumption. Only observing a closed
FIFO returns the private lease for rollback. A CAS loss returns it
for retry. Turning six observed tickets into rejection fails verification.

### B122. Submission after a failed FIFO CAS

The [retry client](../crates/verus-memory/irc11/box_retry.rs)
validates the actual failure value against the same history archive.
The shared retry branch carries it into the next iteration. The
producer keeps its private lease, observes the placement and still
cannot see an open full FIFO. Substituting the expected word for the
returned one fails. The actual failed observation uses the iRC11
relation directly because of the pinned wrapper limitation in B107.

### B123. Seven-cell pointer correspondence

The [pointer client](../crates/verus-memory/irc11/box_physical.rs)
pairs the ownership machine with seven initialized pointer cells. Every
exclusive placement and removal replaces the pointer and agrees with
the preceding and next values of the supplied iRC11 event, including
provenance. Unrelated cells retain their identities. Replacing a taken
pointer with a non-null sentinel fails. The pinned weak build disables
SC atomics and lacks a weak AtomicPtr wrapper. This client uses PCell
for exclusive replacement and retains the external exchange event.
The standalone SC pointer client still executes PAtomicPtr::swap.

### B124. Reclaiming the checked pointer after mask return

The production installation check now runs in both pointer clients.
The [reclamation client](../crates/verus-memory/irc11/box_reclaim.rs)
takes the pointer, applies the production conditional ownership branch,
executes the release OR, then reads and deallocates the detached value.
The mask and seven pointer cells remain consistent. The SC client checks
the same placement decision against an AtomicPtr swap. Reversing either
null check and consuming the returned permission twice are rejected.
Clippy, Ohm, 47 memory tests, 10 strict-provenance Tree Borrows Miri
cases and 11 Loom cases passed.

### B125. Producer allocation to publication

The [producer client](../crates/verus-memory/irc11/box_push.rs)
allocates typed storage and attempts reservation. Failed admission
returns the original allocation to the caller. Following a successful
reservation, placement transfers that allocation into the mirrored
cell before the weak FIFO observation and CAS. A publication failure
leaves a private lease for retry or rollback. The allocation cannot be
read by the producer after placement. The executable packing routine
models the caller's allocation before handing a box to the queue.

### B126. Private rollback to reclamation

The [rollback path](../crates/verus-memory/irc11/box_rollback.rs)
checks the private lease after observing closure. Other consumers
may remove tickets before rollback. The current closed word is ghost
state and does not require a second runtime load. The pointer removal
must see the placement. The caller receives the exact payload, the FIFO
does not change, and the free mask regains the slot.

### B127. Delivery after unrelated operations

The [delivery client](../crates/verus-memory/irc11/box_deliver.rs)
pairs the FIFO observation and winning CAS with a linear receipt for
the exact selected cell. It covers the owner and both thief policies.
Unrelated board actions preserve the cell and its event. The consumer
then obtains the payload recorded at the CAS, even if the FIFO has
changed since. Omitting the acquire edge from the winner fails.

### B128. Exclusive disposal after fair drain

[Empty disposal](../crates/verus-memory/irc11/box_destroy.rs)
consumes both weak atomic permissions. Each into_inner returns the
frontier value proved by the combined machine. The mask is fully free
and sealed. The FIFO is closed and logically empty, even if unused
bytes contain prior indices. The proof then consumes each of the seven
pointer permissions and observes null. Leaving one behind fails. This
path requires exclusive access after drain. B96 covers dropping a
nonempty queue separately.

### B129. Executable creation and permission separation

[Creation](../crates/verus-memory/irc11/box_build.rs) initializes both
weak histories and the seven null pointer mirrors. Mutual exclusion
of the seven cell permissions proves their identities pairwise
distinct. Assembly then establishes the machine invariant and its
initial capacity, with the constructor's actual timestamps and views.
Disjoint locations across unlike permission types remain a layout
premise. Starting one credit short fails verification.

### B130. Fair drainage reaches the physical retirement contract

[Retirement](../crates/verus-memory/irc11/box_retire.rs) proves a
persistent disposal condition on a fixed physical layout from a fair
closed history. Given that condition and exclusive access to the
machine and all seven pointer permissions, the executable client
returns the exact terminal words after consuming the permissions.
Removing the service assumption fails. The proof does not infer
return of exclusive access from the progress of the service loop.

### B131. Exclusive destruction with pending work

[Owned destruction](../crates/verus-memory/irc11/box_owned.rs)
takes both atomic words and all seven pointer mirrors. It obtains the
pointer array from the cell permissions and proves agreement with the
previous values of the supplied weak swaps, including never-used
cells. The linked teardown client consumes one raw allocation per
published slot and returns each destructor input in physical order.
Replacing the recovered pointers with null fails. This verifies
the ownership projection. Actual user destructors and unwinding
remain outside it.

### B132. Visibility at exclusive queue destruction

[Joined destruction](../crates/verus-memory/irc11/box_join.rs)
derives the visibility of each prior cell event from a common owner
view over both atomic frontiers and the return of all seven lease
rights. Free slots use the mask message. Published slots use the
FIFO message. Omitting the FIFO frontier fails. Individual pointer
RMWs still come from the weak exchange relation.

### B133. Actual terminal atomic views

[Final consumption](../crates/verus-memory/irc11/box_final.rs)
calls into_inner on the weak mask and FIFO permissions. It extracts
each frontier view and joins them before consuming the pointer
permissions. The owner no longer has to provide a separate proof of
that view. The supplied pointer exchanges must start after this
boundary. This is a verification client, not a change to the
instructions emitted for Rust drop glue. Dropping the FIFO permission's
view fails the join check.

### B134. Relating terminal words to destructor inputs

[Balance](../crates/verus-memory/irc11/box_balance.rs) projects
the executable terminal mask and packed FIFO to the slot ledger.
Coverage of every index by a free bit or ticket implies return of
all external leases. Every recovered payload corresponds to a live
ticket and each empty slot to a free bit, including on sealed queues.
The argument needs exclusive ownership. Independent concurrent
snapshots cannot establish this condition. Omitting coverage fails.

### B135. Sparse destruction on the runtime implementation

The [Rust test](../crates/verus-memory/tests/box_queue.rs)
exercises all 128 physical subsets twice. It leaves selected cells
pinned, steals the others, and either drops the open queue or reuses
the lowest hole when available before closing. It checks the full
destructor order including the caller's retained boxes. The
[Loom test](../crates/verus-memory/loom/tests/box_queue.rs) races
publication with stealing, closure and dropping the last queue
reference. A claimed or rejected box must remain live outside the
queue. Nextest, strict-provenance Tree Borrows Miri on the sparse
test, and all nine BoxQueue Loom tests passed.

### B136. One destructor input per live FIFO position

[Position correspondence](../crates/verus-memory/irc11/box_bijection.rs)
proves a bijection between occupied destructor inputs and live positions
in the terminal packed word. It projects each active byte to its cell
index and uses the partition's uniqueness invariant, including for
pinned entries. It never compares the payload values or their addresses.
The executable disposal contract now exposes both directions. A
one-way implication allowing missing inputs fails verification.

### B137. Eventual disposal without running every job

[Settlement](../crates/verus-memory/irc11/box_settle.rs)
proves that after both seals, every sufficiently late machine state
meets the paired-word balance test. The shutdown rank bounds the number
of successful phase changes. Stutters can be unbounded. Only checked-out
rights need service, so published jobs can stay in the queue until
destruction. Removing that service assumption fails. This proof gives
no deadline for obtaining exclusive ownership.

### B138. Allocation preservation over shutdown history

The machine now requires every cut to retain its cells or prove
isolation at the one changed slot. All checked machine operations
satisfy this stronger condition. [Preservation](../crates/verus-memory/irc11/box_preserve.rs)
then traces any remaining publication back to its exact cell at
shutdown, including the typed allocation receipt and pointer event.
Removing the frame condition fails verification.

### B139. Exact unclaimed payloads at final destruction

[The terminal client](../crates/verus-memory/irc11/box_survivors.rs)
consumes a balanced snapshot from a sealed run. It returns one
destructor input precisely for each initially published slot not
claimed during the run. For each of these slots it retains the
original typed payload, cell identity and initialization visibility.
Ignoring a dispatch fails. The check uses the terminal permissions
and the supplied weak pointer events.

### B140. Owner claim within a shutdown history

The [drain client](../crates/verus-memory/irc11/box_drain_claim.rs)
propagates the published predecessor through the executed FIFO CAS,
poll and delivery selection. A successful owner claim yields a linear
lease tied to the same cell and payload recorded at the seal. Once
recorded as a dispatch, this claim excludes the slot from all later
destructor inputs. Removing the correspondence between the machine
and its history fails.

### B141. Shutdown progress of physical payload return

The [return client](../crates/verus-memory/irc11/box_release_progress.rs)
uses the intermediate machine from pointer detachment and the
executed mask release. Delivery decreases shutdown debt by two.
Rollback of an installed private pointer decreases it by three,
including its transition to a claim. These are successful internal
transitions, not scheduler time bounds. Omitting the mask step fails.

### B142. Delivering the initial publication exactly once

[The delivery endpoint](../crates/verus-memory/irc11/box_drain_return.rs)
takes the assigned claim, removes its physical pointer and returns
the value from the original publication. The transition removes two
units of debt, leaves a null pointer, and excludes this index from
subsequent destructor inputs. This requires a receipt identifying the
original cell and a recorded dispatch. Dropping that identity fails.

### B143. Reservation overtaken by closure

[Late placement](../crates/verus-memory/irc11/box_late_push.rs)
uses the executable enqueue client with a reservation obtained before
both seals. The pointer is installed, yet publication cannot succeed.
The returned private lease retains the original allocation, and
installation decreases shutdown debt by one. The result can still
carry a stale failure reply that needs refresh. Removing closure
breaks the shutdown argument.

### B144. Bounded FIFO retries after seal

The [closed frontier](../crates/verus-memory/irc11/box_retry_bound.rs)
is derived from the executed packed removal and verified across every
machine cut. After sealing, each FIFO timestamp advance consumes one
remaining ticket. A sequence of failed strong CAS refreshes must
therefore fit between its first observed timestamp and the sealed
timestamp plus the initial backlog, even if unrelated mask writes
continue. The bound includes a possible observation of the terminal
word. It depends on the age of the first observation.

### B145. End of a FIFO failure chain

[Retry termination](../crates/verus-memory/irc11/box_retry_end.rs)
uses the moving frontier to construct the last consecutive failed
refresh even when each observation comes from a different machine
state. It preserves the first attempt's view and bounds the number
of further failures by the remaining timestamp budget. Omitting the
expected-value refresh breaks the proof. This rules out infinite
strong-CAS losses after sealing, conditional on actual reply events.
It does not force a stalled thread to run.

### B146. Executable weak inline slot and typed ownership

[The inline client](../crates/verus-memory/irc11/inline_exec.rs)
projects the production CAS, replacement and release store from the
same macro. It creates the initial weak tag and typed PCell permission,
executes the weak CAS and store, and proves the transferred value,
advancing timestamps and visibility. A failed CAS retains both the
input and the original permissions. The separate actual-reply relation
excludes failure with a matching tag and the latest handoff view.
The pinned weak wrapper still describes Err using the expected value.

### B147. Executed inline API without occupancy assumptions

[Push and pop](../crates/verus-memory/irc11/inline_api.rs)
use the public API macro. Success now proves the prior occupancy
from the acquired tag. A failed push returns the exact input and
the original permission. An empty pop cannot have changed ownership.
The last handoff view remains required. Replacing a successful pop
with an empty result fails.

### B148. Creation through final inline consumption

[The executable round trip](../crates/verus-memory/irc11/inline_finish.rs)
creates a fresh slot and follows its typed permission through a push,
a pop and exclusive destruction. It handles each branch admitted by
the pinned weak wrapper. Exactly one path returns the input via
rejection, consumption or final drain. The final tag agrees with the
physical option and retains its publication view. Discarding that
option fails.

### B149. Initial inline board

[The board constructor](../crates/verus-memory/irc11/inline_board.rs)
allocates seven slot permissions and joins their initial views. Each
slot has its own weak state history and typed cell. The same six-phase
ledger as BoxQueue starts with every slot free. Constructing six cells
fails. The proof vector represents the fixed Rust array.

### B150. Slot lease and physical replacement

[Transfer](../crates/verus-memory/irc11/inline_transfer.rs)
checks the reservation or claim lease before calling the executed
exchange. A successful CAS advances exactly that lease and decreases
the rank by one. All other payloads and phases are unchanged. A failed
CAS returns the input and preserves the ledger, cell permissions and
lease. Removing the lease advance fails.

### B151. Shared packed representation for both transports

[Inline creation](../crates/verus-memory/irc11/inline_words.rs)
builds the mask and FIFO on the seven executable slot histories.
The initial mask joins their tag views, and every pooled slot must
remain covered by its respective word. BoxQueue and InlineQueue
now consume a [single packed proof](../crates/verus-memory/proofs/support/packed_transport.rs).
Both roots and both existing packed mutations pass. Removing initial
view propagation fails.

### B152. Inline reservation executes the weak mask CAS

[Reservation](../crates/verus-memory/irc11/inline_reserve.rs)
executes the production candidate and CAS orderings. A win checks
out the exclusive lease and imports the selected slot view from
the mask. Other free and published slots retain their coverage.
BoxQueue and InlineQueue now share the executable mask OR and FIFO
CAS helpers. Both order mutations still fail, as does a relaxed
inline reservation.

### B153. Inline payload access and private abort

[Payload access](../crates/verus-memory/irc11/inline_payload.rs)
executes the selected slot exchange while checking both transport
words. No mask or FIFO permission changes. An abort after the FIFO
seal converts the initialized lease to a claim without publishing
a ticket. This preserves every physical permission for the subsequent
destructive read. Omitting the acquired slot view fails.

### B154. Inline publication

[The publication client](../crates/verus-memory/irc11/inline_publish.rs)
executes a FIFO CAS on a writable candidate. Only a winning comparison
converts the private lease into a published slot and exports the new
slot view. A loss returns the lease. Suppressing the acquired slot
view fails.

### B155. Inline owner and thief claims

[Selection](../crates/verus-memory/irc11/inline_claim.rs) checks the
owner, newest thief and oldest thief on the same packed decision.
Every winning CAS removes a published position and acquires the view
for the selected typed cell. Idle and lost attempts leave both words
and all rights intact. Substituting a producer lease fails.

### B156. Returning a slot after physical extraction

[Recycling](../crates/verus-memory/irc11/inline_release.rs)
checks the Returned lease and executes the shared release OR.
The mask carries the new empty view. The FIFO, all payloads and
the mask seal are unchanged. Removing the handoff view fails.

### B157. Consumer completion

[Consumption](../crates/verus-memory/irc11/inline_consume.rs)
executes the physical exchange and release in order. Success returns
the prior payload, exposes an empty slot and reduces debt by two.
A failed exchange retains the claim and leaves storage untouched.
Skipping release fails.

### B158. Shared history invariants and inline observations

[Inline observation](../crates/verus-memory/irc11/inline_observe.rs)
executes the Acquire ticket load and Relaxed mask load. All inline
operations preserve the same [history invariants](../crates/verus-memory/proofs/support/word_archive.rs)
as BoxQueue. Every historical ticket word is a valid packed image.
A historical seal implies a sealed frontier for that word. Assuming
that a load must see the current FIFO fails.

### B159. Inline closure under competing closers

[Closure](../crates/verus-memory/irc11/inline_close.rs)
executes the observed FIFO seal and the mask OR using the same
close macro. A closer observing a sealed ticket word still seals
admission. Views and payloads are preserved. Returning immediately
on the second close fails.

### B160. Inline owner and thief dispatch

[Dispatch](../crates/verus-memory/irc11/inline_dispatch.rs) joins
the historical observation, selector, ticket CAS, typed transfer and
mask return. A completed claim returns the selected payload and a
free cell. An idle observation does not prove current emptiness.
The conservative CAS branch retains a lease rather than granting a
free bit. Treating a lost comparison as an idle result fails.

### B161. Inline admission and typed placement

[Producer staging](../crates/verus-memory/irc11/inline_stage.rs)
connects the Relaxed observation to a successful reservation and
the typed slot write. The initialized lease carries both the exact
payload and its view. Failed attempts retain either the input or
an explicit reservation with the input. A CAS loss cannot be
classified as a full or sealed observation.

### B162. Inline publication and rollback

[The offer client](../crates/verus-memory/irc11/inline_offer.rs)
executes the producer's packed decision on a historical observation.
A successful CAS publishes the original payload. Losing the CAS
retains the initialized lease and its view. A rejected decision
converts that private lease into a claim before extracting the value
and returning the slot. This covers a conservative full observation
as well as closure. Omitting the private transition fails.

### B163. Physical inline destruction

[Exclusive extraction](../crates/verus-memory/irc11/inline_destroy.rs)
consumes each weak state and payload permission. Its result preserves
physical array order and each exact previous option. Replacing one
input with None fails.

### B164. Exact correspondence at inline disposal

[Inline disposal](../crates/verus-memory/irc11/inline_terminal.rs)
also consumes both queue words and obtains their actual frontier
values. Once all leases have returned, the occupied cells correspond
bijectively to live ticket positions. Both transports now use the
[same final position theorem](../crates/verus-memory/proofs/support/terminal_slots.rs).
This checks the inputs to destruction, leaving execution of arbitrary
user destructors outside the proof.

### B165. Excluding stale full observations on an inline retry

[The shared capacity argument](../crates/verus-memory/proofs/support/history_room.rs)
now covers both transports. The [inline state](../crates/verus-memory/proofs/support/inline_room.rs)
records the acquiring removal view during the interval between FIFO
claim and slot exchange. EMPTY publication and subsequent reservation
carry this view forward. An initialized producer cannot observe an
open full queue, even if a previous generation filled all seven
positions. This resolves the conservative full branch in B162.
Losing the removal view breaks verification.

### B166. Admission immediately after close

[The close and admission client](../crates/verus-memory/irc11/inline_refuse.rs)
carries the closer's actual thread view into the next Relaxed mask
load. With no intervening action it must read the sealed frontier.
The caller recovers the exact input, with no new slot claim. Erasing
the handoff view fails.

### B167. Conditional recovery after closing both inline words

[Shutdown progress](../crates/verus-memory/irc11/inline_progress.rs)
uses the same tracked state as the iRC11 operations. Every productive
change to the closed slot table removes at least one unit of work.
Successful dispatch and rejected offers that return the input remove
three. Repeated closes can still advance the mask history. The table
eventually stops changing even without fairness. If every outstanding
private lease eventually advances, all seven rights return to the queue.
Published tickets can remain for destruction. The proof does not
guarantee service to a stalled private owner.

### B168. Exclusive teardown of a stable suffix

[The retirement client](../crates/verus-memory/irc11/inline_retire.rs)
proves eventual stability of the exact FIFO history, free bits, payload
permissions and phase ledger. It consumes the matching tracked state
at such a cut, deriving all required central rights from private-owner
service and preserving the pairing between occupied lanes and returned
destructor inputs. This requires exclusive ownership of the queue.
A quiet interval alone cannot certify that the suffix has stabilized.

### B169. Publication followed by owner dispatch

[Owner readback](../crates/verus-memory/irc11/inline_echo.rs)
executes the offer and dispatch clients back to back on one thread.
The successful producer CAS advances the view to the FIFO frontier.
The owner cannot report idle and a successful take returns the exact
input if there were no older tickets. Lost comparisons and retained
leases remain explicit outcomes under the weak CAS contract.

### B170. Fresh queue through exclusive teardown

[The complete single-item client](../crates/verus-memory/irc11/inline_roundtrip.rs)
creates the two words and seven typed slots, stages an arbitrary
value, publishes a local or movable ticket, dispatches it and consumes
the storage. A successful run returns the same generic value, with all
seven destructor inputs empty. Verus checks that the successful path
pays the full recycling cost. Interrupted paths preserve the queue and
the corresponding result, including conservative CAS failure branches.

### B171. Interrupted ownership and retry

[Interruption accounting](../crates/verus-memory/irc11/inline_cycle.rs)
locates the exact input on every error path, either in a returned
result, a private cell or a published ticket. Private results retain
their slot leases. A [retry](../crates/verus-memory/irc11/inline_recover.rs)
after a claim or rollback keeps the removal frontier as well as the
tag view, so it can extract the same value and recycle the slot or
return both views intact after another miss.

### B172. Recovery of the single published value

[Per-result debt](../crates/verus-memory/irc11/inline_cycle.rs) now
counts every interrupted operation. A failed dispatch comparison leaves
exactly three units on the published ticket. [Exclusive extraction](../crates/verus-memory/irc11/inline_reclaim.rs)
uses that equality to rule out any hidden leases, consumes both words
and the seven cells, and returns the original input without another CAS.
The proof rejects dropping the total debt requirement.

### B173. Complete interruption recovery

[The repair client](../crates/verus-memory/irc11/inline_repair.rs)
accepts every interrupted result of the fresh queue client. It consumes
all storage and returns the exact input, or preserves a retryable
private reservation or extraction lease with its views. An unfinished
repair cannot increase outstanding work. This client exercises the
verified operations under exclusive access. It does not prescribe the
production retry policy.

### B174. Budgeted recovery

The original finite client composed creation, dispatch, disposal and interrupted repair. Its positive retry budget bounded continuations independently of service.
Exhaustion could leave only a private reservation or extraction. B176
supersedes this fallback for the private swap path.

### B175. Private leased swaps

InlineQueue now stores private LeasedSlot cells. The public AtomicSlot
API still uses compare-exchange. Both expand the same cell replacement
and Release publication. A leased transfer swaps to BUSY with Acquire.
A mismatched occupancy restores the previous tag before returning the
input. An observed BUSY belongs to another caller and is never released
by the loser. No assertion runs with an outstanding claim.

[The SC proof](../crates/verus-memory/proofs/leased_slot.rs) checks
exclusive access and restoration even with competing claims. The
[iRC11 client](../crates/verus-memory/irc11/inline_lease.rs) uses the
actual swap result, prior tag view and slot permission to prove that
a legitimate lease cannot hit the mismatch branch. This avoids using
the pinned weak compare-exchange failure specification for private
transfers. The raw replacement has one source site and two expansions.
Loom checks queue races and lease handoff, including a rejected duplicate
write. Miri exercises non-Copy restoration and reuse. An earlier
prototype exposed the private operation directly on the public slot.
Loom observed a stale BUSY when these two APIs raced on the same cell.
The private wrapper prevents that combination by construction.

Four alternating release runs on a shared host used the existing
`slot_roundtrip` and `queue --inline` workloads. Median nanoseconds
per transfer for CAS, swap and the concurrent-queue control in the swap
runs were 672/510/334 with one producer-consumer pair, 2840/3017/4726
with two and 2846/2298/1699 with four (32 samples each). Same-owner
round trips were 15.0/15.5 ns (48 samples). Control times varied
substantially across builds. These results do not establish a speedup
or justify switching the default scheduler.

### B176. Single repair suffices

[The strengthened end-to-end client](../crates/verus-memory/irc11/inline_budget.rs)
passes an arbitrary value through a fresh queue and recovers that same
value, with storage consumed, in at most one exclusive repair. Successful
ticket claims and private rollbacks necessarily complete their payload
transfer. The proof carries the successful leased swap through every
private result, including retry after failed word comparisons. Removing
the final extraction guarantee fails verification. Word CAS loss remains
possible and this exclusive proof gives no bound on concurrent retries.

### B177. Capacity bound from FIFO closure

[The sealed FIFO proof](../crates/verus-memory/irc11/inline_ceiling.rs)
starts before the mask need be sealed. Each subsequent FIFO write
removes one ticket, so its timestamp plus the encoded count stays
constant. This bounds the length of consecutive failed comparisons
that refresh from actual returned values. Mask activity and repeated
close calls do not increase that bound. As for the boxed queue, actual
failure values use the separate iRC11 failure relation.

### B178. Shared terminal retry proof

[Both queue transports](../crates/verus-memory/proofs/support/retry_suffix.rs)
now reuse the same decreasing rank for consecutive failed comparisons.
[The inline client](../crates/verus-memory/irc11/inline_retry_end.rs)
attaches each observation to an actual FIFO history cut. A later
failure may see a longer history, but its timestamp must strictly
advance and cannot exceed the sealed ceiling. Removing either the
observed history or refresh link fails verification.

### B179. Persistent inline mask closure

[The mask suffix proof](../crates/verus-memory/irc11/inline_mask_bound.rs)
uses the same states as the executing inline client. Once a seal is
present, later mask writes preserve its prefix and cannot publish an
open byte. Even with arbitrarily many later releases and repeated
closures, each open failed comparison must observe a timestamp before
the selected seal. A closed reply has no such bound.

### B180. Finite reservation retries after closure

[The mask client](../crates/verus-memory/irc11/inline_mask_end.rs)
uses the generic terminal retry proof for the open replies and accounts
for at most one later comparison. A zero or sealed result cannot start
a new reservation. Losing the final observed-byte link breaks the
bound. This excludes infinite refreshed failure chains, without
assuming the entire mask history has a final timestamp.

### B181. Weak upgrade and provisional credit rollback

[The upgrade client](../crates/verus-memory/irc11/strong_upgrade.rs)
borrows the protected cell via a live weak share, reserves a secondary
anchor share first, and only then attempts a payload clone. Success
returns both newly owned credits. A failed payload retain uses the
physical release path for its reservation, preserving both original
counts and the observer's share. An empty protected cell denies upgrade
without accessing payload storage. The proof takes a cell permit from
the caller and covers one attempt, including saturation refusal. Rust
mutex acquisition and panic cleanup remain separate obligations.

### B182. Anchor exclusion and publication contract

[The anchor gate](../crates/verus-memory/irc11/strong_guard.rs)
provides a concrete weak-memory witness for exclusive acquisition and
release. A free gate stores the protected PCell permission. An Acquire
swap moves that permission to exactly one winner and imports the
last publication. A busy observation gets no permission. A Release
swap returns the matching permission and publishes its holder's view.
The gate models the required mutex contract. The standard library
mutex implementation, poisoning and admission fairness remain trusted.

### B183. Locked physical upgrade

[The guarded client](../crates/verus-memory/irc11/strong_locked.rs)
derives the cell permit from a successful exclusive acquisition and
returns it on every path. Success, loss of either provisional retain,
and rejection after detachment all preserve the publication seen by
the next lock holder. Omitting unlock fails verification. The proof
starts at an available gate and makes no lock fairness assumption.

### B184. Reentrant destruction after unlock

[The final active release](../crates/verus-memory/irc11/strong_clear.rs)
acquires the protected cell, debits its physical owner, confirms the
remaining anchor credit and clears the slot before unlocking. The
[destructor callback](../crates/verus-memory/irc11/strong_reenter.rs)
then reacquires the gate via a live weak observer and confirms denial
before payload storage is freed. Even starting with an empty callback
view, the acquire imports the detachment. This covers normal return
under the modeled lock and leaves panic cleanup to the Rust tests.

### B185. Reclamation after the reentrant check

[The retirement suffix](../crates/verus-memory/irc11/strong_retire.rs)
selects an actual weak share for reentry. After payload destruction,
the active root releases its physical anchor share. A finite service
schedule accounts for every outstanding weak observer. The final
releaser consumes the gate at its latest timestamp, recovers the
empty protected cell and frees the anchor allocation. Its view
contains both pools' contributions and the weak holders' views.
This assumes eventual service for all surviving observers.

### B186. Nested callback visibility

[The reentrant client](../crates/verus-memory/irc11/strong_reenter.rs)
now returns the observer's actual view from the callback and joins it
with the releasing owner's view. The last weak release consequently
imports the callback's publication as well as the detachment itself.
Deleting the join fails verification.

### B187. Creating the protected anchor

[The initializer](../crates/verus-memory/irc11/strong_initialize.rs)
allocates the payload and retains its saved share before creating the
protected cell, anchor allocation and publication gate. A conservative
failure of the initial retain returns the original input through
deallocation in this client. Production retries a lost comparison.
Successful construction establishes the exact one-root and two-payload
credits needed by the guarded lifetime proof.

### B188. Construction through weak teardown

[The two-allocation cycle](../crates/verus-memory/irc11/strong_cycle.rs)
starts with an arbitrary input and creates both pools and the protected
cell. A successful downgrade supplies the exact weak observer used in
the callback. After arbitrary finite loan and callback delays the
client returns the original input and retires both allocations. A lost
initial retain or downgrade also takes a physical cleanup path. The
[no-observer case](../crates/verus-memory/irc11/strong_owner.rs)
consumes the protected slot directly at the final anchor release.

### B189. Dropping a temporary upgraded owner

[The peer release client](../crates/verus-memory/irc11/strong_peer.rs)
handles both a successful shared debit and a failed comparison followed
by the guarded slow path. With one external owner still live, the
Acquire count must keep the anchor's saved share attached. Forcing
detachment at this point fails the proof.

### B190. Guarded upgrade through both physical releases

[The upgrade cycle](../crates/verus-memory/irc11/strong_excursion.rs)
checks the actual payload reference after a successful upgrade. It
then releases the temporary payload credit before the anchor credit.
Both successful and failed attempts preserve allocation identity,
counts, previous visibility contributions and the saved share.
Omitting the second physical release fails verification.

### B191. Repeated upgrades in the full lifetime

[The finite upgrade loop](../crates/verus-memory/irc11/strong_churn.rs)
now runs inside the constructor-to-teardown client. Each iteration
preserves the original active root and weak observer, both pool
identities, release contributions and the stored share. The count
of successful upgrades is bounded by the supplied attempts. This
covers arbitrary finite repetition of serialized physical paths.
Interference inside a retain or release still uses separate history
lemmas. The loop terminates independently of whether attempts succeed.

### B192. Shared production upgrade order

[Weak::upgrade](../crates/verus-memory/src/weak.rs) and its iRC11
client now expand the [same branch and evaluation order](../crates/verus-memory/src/upgrade_steps.rs).
The closed case skips both clones. The open case reserves the anchor
first. A mutation that evaluates the payload retain first fails at
the credit check. Rust Clippy, Ohm, all four weak tests under nextest
and strict-provenance Tree Borrows Miri, and all twelve storage
Loom tests passed.

### B193. Detachment before unlock

The slow destructor and both iRC11 clients now share the sequence
that reads the count, conditionally detaches and releases the guard.
The detached payload remains owned until after unlock, so reentrant
destructors see a closed anchor. Substituting either constant count
in the shared branch breaks a client, as does skipping unlock.
All 73 cycle obligations, Clippy, Ohm, four weak nextest and strict
Miri cases and twelve storage Loom cases passed. The gate still
models the standard mutex contract.

### B194. Contended upgrade handoff

Each upgrade in the physical cycle can now encounter any finite
number of competing acquisitions before unlock. The [busy path](../crates/verus-memory/irc11/strong_busy.rs)
executes the gate witness on a fresh contender view for each loss,
showing that no second permission escapes and every prior publication
survives. The history length check rejects skipping contention.
All 75 cycle obligations passed. Fair admission is still a premise.

### B195. Final owner fast path

The constructor now returns the physical owner pointer alongside
the anchor. Both teardown paths use it to try the production unlocked
decrement before taking the gate. With two credits even a stale higher
snapshot cannot authorize a fast release. The losing credit supplies
the locked debit. Allowing another owner breaks that guarantee.
The 75 cycle obligations and the corresponding negative control passed.

### B196. Observer creation through retirement

Repeated downgrades now populate the actual retirement map in the
physical cycle. Each successful CAS adds one share and its view.
A finite service witness releases peers before the borrowed observer
and permits arbitrary finite delays for its loan and final callback.
Dropping a share from the map or selecting a missing callback share
fails verification. The cycle passed 80 obligations. The witness
does not establish scheduler fairness.

### Capacity notification cost

A diagnostic A/B compared the current per-worker notification swap with
a disposable build whose `Capacity::signal` body was empty. That control
cannot serve waiting submitters. Only the nonwaiting `atomic_workers`
benchmark is valid for this comparison. Both builds used the same sources,
Rust toolchain, optimization profile and benchmark settings. An older
binary produced inconsistent differences and was excluded because it also
predated unrelated runtime changes.

Use two disposable source copies with the same lockfiles. In the control
copy only, replace the body of `signal` in
`crates/ritsu/src/runtime/admission/capacity.rs` with an empty block.
Set `CURRENT` and `CONTROL` to the corresponding absolute directories.

```sh
for tree in "$CURRENT" "$CONTROL"; do
    cargo +stable build --locked --release --manifest-path "$tree/perf/Cargo.toml" --bin atomic_workers
done
for tree in "$CURRENT" "$CONTROL" "$CONTROL" "$CURRENT" "$CONTROL" "$CURRENT" "$CURRENT" "$CONTROL"; do
    taskset -c 5-8 "$tree/perf/target/release/atomic_workers" >> "$tree/rotations.csv"
done
```

Exclude round zero from each run. Compare median ns/task over 36 rounds
for each worker count, backend and placement. Across 15 cases, the
geometric mean of current/control ratios was 1.014. Individual differences
ranged from −30% to +80% on this loaded host. For a sensitivity check,
restrict the benchmark to one worker, replace ROUNDS = 64 with 512,
reverse the order and use `taskset -c 5`. Median control/current ns per
task were 271/258 (atomic), 306/293 (inline) and 280/266 (slots). These
samples do not establish a speedup or a regression bound. The benchmark
never registers a waiter and does not measure broadcast contention.

### B197. Direct owner rollback

A direct clone now uses the same anchor-first evaluation as upgrade.
The [physical fork](../crates/verus-memory/irc11/strong_fork.rs) in the
full cycle tests both retain cuts, returns the provisional anchor on a
failed payload retain and debits a successful peer before releasing the
anchor. Omitting that release violates the restored count. The cycle
passed 81 obligations. Rust nextest and strict Miri passed eight cases,
including an injected second-retain panic that checks both physical counts.
All thirteen storage Loom cases passed. The proof treats failure as an
explicit branch. Rust unwinding and mutex poisoning remain trust boundaries.

### B198. Cancellation and late observers

After the payload and initial anchor owner are gone, the [late denial
loop](../crates/verus-memory/irc11/strong_denials.rs) uses each surviving
share once to attempt an upgrade. Every check acquires and releases the
empty anchor, then its view enters the existing retirement service.
Skipping the check fails the timestamp assertion. The cycle passed
83 obligations. A Rust test cancels both unpolled and parked owner
futures with a reentrant final destructor and seventeen surviving weak
handles. Nine nextest and strict Miri cases plus thirteen Loom cases
passed. The proof covers the physical release path once cancellation
drops the owner. Future scheduling is external to that proof.

### B200. Upgrade rollback under unwind

The locked upgrade now supports the same internal fault injection used
for direct cloning. A native test injects a panic after the anchor
retain, verifies the returned count and exercises upgrade and final
release through the poisoned guard. The iRC11 client records either
an unchanged count history or a rollback carrying the acquired gate
view. Its negative control discards that view. All 84 cycle obligations,
ten Rust and strict Miri cases and thirteen storage Loom cases passed.
Loom unwraps poisoning internally, so the guarded injection runs only
under the standard mutex and Miri.

### B201. Last-owner probe overtaken by upgrade

The [takeover client](../crates/verus-memory/irc11/strong_takeover.rs)
pauses the owner after its unlocked debit fails at two credits. A weak
observer with a separate view attempts an upgrade. On success the old
owner finishes the locked debit and releases its anchor. The successor
dereferences the payload after both debits, then begins the final release.
On failure the original debit resumes. The physical final view contains
the original caller's view in both cases. Losing that release observation
fails a mutation. The cycle passed 87 obligations, and the deterministic
Rust replay uses the production locked-release helper. Eleven nextest
and strict Miri cases and fourteen Loom cases passed. This checks a specific
interleaving and does not yet compose arbitrary mid-CAS interference.

### B202. A direct clone during the locked release

The [concurrent client](../crates/verus-memory/irc11/strong_concurrent.rs)
lets the successor retain its anchor and payload while the predecessor
holds the gate after its debit. The production Acquire load can see
either two or three owners. Neither observation permits detachment. The
client returns the gate, retires both additional credits or rolls back a
partial retain, then resumes the physical takeover and teardown. Removing
the timestamp bound on the load fails the new control. The cycle passed
89 obligations. The Rust test replays each observation at the private
count callback. Production calls `Strong::strong_count` there.

### B203. Repeated releases during one locked interval

[Pulse](../crates/verus-memory/irc11/strong_pulse.rs) composes a finite
number of successive clone and fast-release attempts during the same
locked debit. Each step extends the physical count history, preserving
every older timestamp. The load can select any entry since the debit.
A missed fast release returns both credits and resumes on the locked
path after unlock. A failed payload retain rolls back its anchor before
the load. Removing that rollback or the lower timestamp bound fails a
control. The cycle passed 91 obligations. Four fast releases per replay
passed in 11 native and strict Miri cases and 14 Loom cases. This client
allows one extra active peer at a time and models retain attempts, with
CAS retry decisions checked separately.

### B204. A failed clone retry through physical retirement

[Resume](../crates/verus-memory/irc11/strong_resume.rs) replays a nonempty
sequence of failed CAS results through the production refresh decision.
The last observation supplies the checked retain on the same typed pool.
A successful retry yields a credit that must be retired before physical
destruction by the sole original owner. The final view covers the first
attempt and prior published releases. All 64 obligations and an omitted
debit mutation passed. The input still supplies the failed iRC11 events
with their actual observed values. The pinned executable wrapper passes
the expected operand to the failure relation.

### B205. Worker rescan publication

The [rescan client](../crates/verus-memory/irc11/worker_rescan.rs)
executes both shared swaps against typed weak atomics. The notification
point carries the post-swap permission. Moving notification before
publication fails the control. A take after a contiguous burst sees
every publishing thread's view. All 14 obligations and the shared-token
Loom case passed. OS unpark and eventual thread service remain external.

### B206. Worker capacity and return publication

The [returns client](../crates/verus-memory/irc11/worker_returns.rs)
executes the shared publish, drain and scan bodies. Its pending frontier
is a dense count history. A live reservation bounds the increment, and
a drain subtracts the exchange result rather than the possibly stale
load. A saturated worker either observes new capacity or the publisher
owes a wake. The proof covers both serial orders and a full scan between
the producer's increment and exchange, from a dense gate frontier.
It does not establish arbitrary gate history density after the reset
store, or service of the waiter. The client passed 50 obligations and
the disarmed-gate mutation. The original arithmetic and dispatch proofs
passed 33 and 73 obligations. Seven remote and ticket pool Loom cases,
Clippy and Ohm passed with both worker changes.

### B207. Reusable return gate and conditional progress

The saturated worker first drains already visible returns. A stale zero
still takes the armed path. Only a successful second drain needs a
reset, now a Release exchange. This preserves the contiguous RMW
history through reset. A plain store could leave timestamp gaps in the
pinned model. The earlier version could also strand a
credit. With two publishers and two scans, Loom finds an execution where
the second publisher reads false just before the store and asks for no
wake, while the next scan misses its increment. That model now guards the
exchange. No production path was known to reach it, since a reservation is
normally dropped by its own worker. The pending increment requires an outstanding
reservation. The client does not yet own that reservation's unique token.

The executable client initializes both locations and reuses them over
any finite sequence of the three B206 schedules with capacity one.
A blocked scan leaves a posted return. One more scanner turn then
recovers capacity. Omitting that turn fails the new control. All 52
obligations, both controls and seven remote Loom cases passed. The
caller must still arrange the next turn and the proof does not cover
all instruction-level interleavings.

[Matched measurements](../perf/returns.csv) use Rust 1.101.0, alternating
execution order, four warmups and 26 measured pairs. Each serial sample
runs 700,000 saturated attempts. The two-thread handoff sample includes
50,000 spin handoffs and thread startup. The benchmark excludes the
inbox mutex, actual waker and task scheduling.

| Return interval | Prior median ns | Current median ns |
| --- | ---: | ---: |
| Every attempt | 8.89 | 6.65 |
| Every 8 | 3.03 | 2.75 |
| Every 64 | 2.30 | 2.25 |
| Two-thread handoff | 584.05 | 569.27 |

Handoff times varied widely on the shared runner. The small differences
there and at interval 64 do not establish a speedup. A preliminary
exchange-only version cost 12.27 vs 9.38 ns on the always-ready case,
which motivated the first drain.

```sh
rustc +stable --edition 2021 -O perf/src/bin/returns.rs -o target/returns
taskset -c 7 target/returns
taskset -c 7,8 target/returns handoff
```

### B208. Reservation identity and worker transfer

The [credit client](../crates/verus-memory/irc11/worker_credits.rs)
uses one nonduplicable map point per outstanding job. The cardinality
of that map plus the pending count equals the locked live count.
Consuming the point bounds the publication increment without a separate
overflow premise. After the destination drain, saturation returns the
unspent source point. A successful transfer consumes it, issues the
destination point, applies the shared live-count transfer and returns the
job's credit only to the destination. All 58 obligations and three
controls passed, including the missing-consumption mutation. Eight
remote Loom cases passed. Matching a Rust job to its point and locking
both inboxes remain caller obligations.

### B209. Accepted and immediately cancelled reservations

The live increment in `Spawner::submit` now uses `admit_live`, also
expanded in Loom and the arithmetic and iRC11 clients. An open locked
shard drains first. A full result mints no point. Acceptance increments
the live count and issues one point. Immediate cancellation consumes
that point and preserves the number of unreturned jobs even after
a stale drain. The proof covers this section of submission, excluding
inbox selection, allocation, insertion and waiter callbacks. The iRC11
client passed 61 obligations and four mutations, the arithmetic and
dispatch clients passed 34 and 74, and all eight remote Loom cases passed.

### B210. Finite reservation lifecycle

The executable lifecycle starts with two empty atomics and a new
authoritative map. It accepts a finite request and completion schedule
at arbitrary capacity, stores each accepted job's unique right and
retires the remaining jobs in reverse acceptance order. Joining the
publisher views permits a final drain to reconcile every live credit.
All 63 obligations and five controls passed. The final drain is a test
client operation. Runtime shutdown may instead discard a closed inbox,
and this proof does not cover joining the current worker or justify
that thread progress is guaranteed.

### B211. One owner for the decrement and the final raw pointer

The prior physical proof duplicated the destructor's RMW. The feasible
boundary is the code selecting the owner, pointer, count, decrement and
finalizer branch. Rust's NonNull and Box contracts still supply pointer
conversion, allocation and compiler drop glue. [The shared body](../crates/verus-memory/src/strong_layout.rs)
now binds the pointer before the last possible access to the header.
The Rust, SC and iRC11 projections use that same owner. The weak proof
checks that the permission authorizing the borrow covers this pointer.
Changing the debit to two fails, as does freeing before the callback.

The SC raw client passed 15 obligations and the weak drop and full cycle
passed 32 and 93. The 25 native tests and 14 Loom cases passed. Strict
provenance Miri passed the three strong storage cases with both borrow
models, plus six unit and five weak cases with Tree Borrows. There is no
new unsafe site. The safety inventory records the new name of the raw
operand at the existing reconstruction.

### B212. Shared checked retain and fast debit

The executable CAS adapter now shares the proposed increment and both
orderings with Rust. The fast debit also uses it. The weak retain uses
the production result refresh branch but does not claim that the pinned
wrapper returns the correct failed value. Replacing the proposed retain
with its original count fails the new control. The SC raw, weak cycle
and failed-observation replay clients passed 15, 93 and 66 obligations.
The B211 native, Miri and Loom suites passed again.

### B213. Shared destructive BoxQueue exchange

The pinned weak library lacks an executable AtomicPtr. The feasible
step here is to share the actual new pointer and null sentinel with
both the SC atomic and weak exclusive-cell projections. [The exchange
adapter](../crates/verus-memory/src/box_extract.rs) now supplies both.
The SC cell and progress clients passed 24 and 104 obligations and
the weak physical client passed 248. Six controls reject faults in
destructive reads, publication, vacancy and recovery. Eight native
BoxQueue tests passed under both strict Miri borrow modes, and nine
Loom cases passed. Relating the PCell exchange to the weak pointer
event and converting the raw pointer back to Box remain assumptions.

### B214. Queue reservation, publication and recycle atomics

[The queue adapter](../crates/verus-memory/src/queue_orders.rs) shares
the FIFO and mask loads, both CAS operations and the release OR with
the executable weak clients of both queue types. Weakening any winning
order fails its corresponding control. The boxed and inline full roots
passed 298 and 246 obligations. Eleven native tests passed in both
strict Miri modes and 12 Loom cases passed. A real failed CAS observation
still enters the separate failure relation. The adapter does not extend
the executable weak wrapper's postcondition for the returned word.

### B215. Physical SC clone interference

[The SC client](../crates/verus-memory/proofs/strong_interference.rs)
generates failed clone attempts from real increments and decrements on
the same typed allocation. A fractional loan survives every attempt.
Each failed CAS supplies its actual winning count, and the quiet attempt
yields a new right. All remaining rights are consumed before physical
finalization. The trace is finite and bounded below counter exhaustion.
This closes the failed-result premise for this SC client only. The
weak wrapper discrepancy remains. All 23 obligations and a lost-refresh
mutation passed, as did the outstanding-borrow control and the bound,
progress, weak and slab clients.

### B216. Public slot acquisition from an unrelated view

Every historical EMPTY or FULL tag other than the current one has an
immediate successor. The progress of a release store may leave gaps
after BUSY. Those gaps cannot admit a successful public CAS on a stale
available byte. The [executable client](../crates/verus-memory/irc11/inline_exec.rs)
now proves this invariant from construction, checks the successful
acquire before accessing the cell, and no longer requires a public
caller to possess the previous view. The round trip starts producer
and consumer with separate empty views. Four mutations, 247 weak
obligations, two native tests under both strict Miri modes and four
Loom cases passed. Proving a CAS cannot fail, and using the leased
unconditional swap, still require the appropriate incoming view.

### B217. Exclusive movement during BUSY

Both slot clients now require an exclusion proof at the executable
PCell replacement. No successful public claim can read an available
byte in the post-claim history, even with a stale view and gaps after
older BUSY stores. The move also requires the acquired view, the matching
tag and cell locations, and complementary occupancy. The inline root
passed 249 obligations. Removing the BUSY value breaks exclusion.
The UnsafeCell projection and the unique lease protecting unconditional
swaps remain separate obligations.

### B218. Repeated public slot operations and destruction

[The executable weak client](../crates/verus-memory/irc11/inline_finish.rs)
consumes any finite stack of push and pop requests leaving room for
one final response. Each call starts with a fresh view. The multiset
of responses including the final drain equals the inputs plus the
initial empty slot. The proof covers duplicate values, rejected pushes
and failed pops without copying payloads. It checks sequential cuts
of the public projection and does not require eventual success. The
inline root passed 252 obligations. Discarding the residual value breaks
the postcondition.

### B219. Executing defensive lease restoration

[The leased projection](../crates/verus-memory/irc11/inline_lease.rs)
now handles the wrong occupancy instead of assuming a matching request.
It restores the observed byte, proves the same payload right is retained
and returns the caller's entire input. A correctly reserved queue still
proves success. The inline root passed 252 obligations. Restoring the
expected byte instead of the observed one fails the ownership contract.
The current view premise excludes stale BUSY observations.

### B220. Lease safety without a handoff view

The [swap projection](../crates/verus-memory/irc11/inline_lease.rs)
now proves safety from any incoming view of a quiescent slot. A swap
that reads an older BUSY inserts BUSY into a timestamp gap and rejects
without moving the payload. It preserves the most recent tag, the
guard on older available tags and the original payload permission.
A current handoff view is still required for guaranteed success with
matching occupancy. The inline root passed 253 obligations and eight
mutations. A second swap during active replacement remains outside this
quiescent client.

### B221. Batch interference on the physical Strong counter

[The SC clone client](../crates/verus-memory/proofs/strong_interference.rs)
now permits arbitrarily grouped peer retains and debits within the
finite schedule bound. The next caller CAS succeeds exactly when the
count matches again. A separate executable 1 → 2 → 1 witness holds a
borrow across the batch, obtains a fresh credit, releases the root and
consumes that credit at physical teardown. All 24 obligations passed.
Rejecting the successful ABA or losing the refreshed count fails.
The weak failed-observation wrapper still needs separate treatment.

### B222. Overlapping leased swaps before publication

The executable lease client permits a finite batch of rival weak swaps
after a successful move or before restoration on mismatch. Rivals
receive only the atomic permission. Each observes BUSY and can fill
an old gap or extend the contiguous run starting at the winning claim.
The owner's release must fall beyond that run. This proves the final
publication remains current under those cuts. The queue projection
still supplies zero rivals because a valid lease is exclusive. All
258 inline obligations passed. Dropping contiguity, restoring the
wrong tag or changing the stale swap value breaks verification.

### B223. Physical clone prefix without a failure trace

[The weak executable client](../crates/verus-memory/irc11/strong_resume.rs)
can now run the initial Relaxed load and each CAS through a finite
attempt budget. It retries with the returned word without assuming the
word identifies any previous count. Only success mints a share. Even an
invalid word or a stopped prefix preserves the original owner's loan.
The close client discharges any new share before physical deallocation.
The resume root passed 70 obligations and five controls. This proves
prefix ownership under the wrapper's unchanged-state and view guarantees.
The pinned failure contract still cannot justify progress or rule out
a spurious checked-count rejection. The production clone has no budget.

### B224. Two-counter upgrade retries

The [shared prefix](../crates/verus-memory/proofs/support/clone_prefix.rs)
now runs with independent finite attempt limits for the anchor and
payload throughout locked upgrade, observer churn and takeover. If the
second credit is absent, cleanup returns the provisional first credit
and propagates the observer's view through release and unlock. Stopping
a prefix tests ownership cleanup. It does not predict a runtime failure
on a transient miss. The 96-obligation cycle and 70-obligation resume
roots passed with three upgrade mutations.

### B225. Finite clone prefixes throughout the weak cycle

The constructor, downgrade, fanout, direct clone and concurrent locked
retirement clients now use the same executable retries as upgrade. The
prefix preserves every older count timestamp. A successful clone adds
one timestamp, while interrupted and exhausted attempts leave the
physical count history unchanged. This keeps the lower bound used by
the concurrent final owner valid through repeated clones. Both weak
roots passed with 96 and 70 obligations, plus 15 controls.

### B226. Shared production clone control flow

[Strong](../crates/verus-memory/src/strong.rs) and both physical
projections now expand the same checked CAS, retry refresh and
successful handle branch. Returning a share on failure or skipping the
increment fails verification. The Rust panic and handle construction
map to checked rejection and fractional permission creation. The SC
borrow, progress and interference roots passed 22, 34 and 24 obligations
and the weak cycle passed 96. Format, Clippy, Ohm, the safety ledger,
19 native tests, eight tests in each strict Miri mode and 14 Loom tests
passed. No unsafe operation changed.

### B227. Shared fast-release ownership transfer

The [shared release](../crates/verus-memory/src/anchor_steps.rs)
now consumes the original handle only after the successful debit.
A threshold rejection or failed CAS returns it intact. The SC and weak
clients consume the corresponding fractional permission, while Rust
suppresses Drop on the spent handle. Explicit fraction arithmetic
stabilizes the retain proof when imported by the anchor client.
SC raw, weak anchor, resume and cycle roots passed 27, 50, 71 and 97
obligations. Skipping the CAS or returning the spent credit fails.
Format, Clippy, Ohm, the unchanged safety ledger, 19 native tests,
eight tests per strict Miri mode and 14 Loom tests passed.

### B228. Shared allocation and read paths

The Rust, SC and weak constructors share the initial count and placement
of the value alongside its counter. Dereference uses the same field
selection on a borrowed owner. The locked detach, interference and
takeover clients use the production count read with additional view
and count permissions. A two-credit initializer fails verification.
The SC borrow, weak window and weak cycle roots passed 22, 54 and 97
obligations. Format, Clippy, Ohm, the unchanged safety ledger, 19 native
tests, eight tests per strict Miri mode and 14 Loom tests passed.
Box allocation and NonNull access still rely on Rust contracts.

### B229. Borrowed handles and actual sibling storage

The [weak lifetime client](../crates/verus-memory/irc11/strong_lifetime.rs)
binds the pointer and fractional right in one handle. A borrow of the
handle stays live across a vector of sibling handles created by the
production clone constructor and executable retry prefix. Each sibling
release uses its own stored pointer, credit and originating thread view.
All 52 obligations passed. Substituting a null pointer, surrendering the
borrowed handle early or discarding a sibling view fails. Format,
Clippy, Ohm, 19 native tests, eight tests in each strict Miri mode, 14
Loom tests and the unchanged safety ledger passed.

### B230. Retiring the original owner first

A [second lifetime client](../crates/verus-memory/irc11/strong_lifetime.rs)
repeatedly moves a successful clone into its predecessor's place. The
successor's loan crosses the predecessor release. The eventual last
owner observes every retired predecessor's supplied view and consumes
the same allocation. A rejected or interrupted retain ends the sequence
without losing the current handle. The 54-obligation root passed and
discarding a predecessor view fails. A native regression checks eight
successive remote releases. Format, Clippy, Ohm, 20 native tests, nine
tests per strict Miri mode and 14 Loom tests passed.

### B231–B232. Dispatch and reentrant destruction

Rust and the weak projection now share the choice between a completed
fast release and a returned handle that still needs the lock. The shared
detachment body also executes the terminal operation after unlock. Rust
drops the detached option there. The proof checks the returned gate
permission before handing the exact credit to the reentrant callback.
The 97-obligation cycle passed with six controls, including a premature
destructor and an abandoned slow release. Format, Clippy, Ohm, 20 native
tests, nine tests per strict Miri mode and 14 Loom tests passed.

### B233. SC pointer ownership through physical reclamation

SC can carry a typed raw permission and its matching deallocator
receipt together across the pointer swaps, including a receipt-free
case for zero-sized values. This removes the nonzero premise in the
single-cell client and the need to track the deallocator separately
from each queue cell. Box conversion and weak pointer histories remain
outside the SC claim.

The [SC history](../crates/verus-memory/proofs/index_history.rs)
now packs an input, returns the original value on rejection and drains
the accepted boxes in FIFO order. The reclamation client consumes that
vector from its tail and recovers the reverse sequence of original
payloads. Overlapping reservations carry the same typed receipts.
The progress root passed 109 obligations and five controls. The retry,
inline queue, transport close and worker pool roots passed 81, 88,
84 and 344 obligations.

### B234. Slot reuse before caller deallocation

[The SC overlap client](../crates/verus-memory/proofs/index_overlap.rs)
claims a box while all other seats are occupied, returns the mask bit,
reserves that exact cell again, installs a new allocation and only then
consumes the old one. Both receipts remain distinct even at the same
zero-sized address. Reusing the successor receipt fails the move check.
The progress root passed 111 obligations. The regression covers
4096-aligned boxes of zero and nonzero size with remote predecessor
destruction. Format, Clippy, Ohm, nine native tests, nine Loom cases
and the new test in both strict Miri modes passed.

### B235. Physical drop without prior shutdown

[The SC destructor](../crates/verus-memory/proofs/index_history.rs)
now visits all seven atomic pointers in array order in a quiescent
queue. Each exchange leaves null. The non-null branch consumes that
cell's own typed receipt and returns its exact payload for destruction.
There is no incoming event map, closure requirement or prior FIFO drain.
The progress root passed 113 obligations and replacing the destructive
exchange with a load fails. User destructor unwinding remains covered
by tests rather than this proof.

### B236. Replaying a stale claim after physical reuse

[The overlap client](../crates/verus-memory/proofs/index_overlap.rs)
allocates a first box, saves the queue word, removes that box, then
publishes a second box in the same cell. Exact mask selection and packed
FIFO updates prove the original word is restored bit for bit. The stale
owner or thief CAS succeeds but receives the second allocation's receipt.
The client separately consumes both receipts, including for zero-sized
payloads. Changing affinity breaks the word equality check. The SC
progress, retry and runtime pool roots passed 122, 81 and 344 obligations.
This finite execution does not establish arbitrary weak-memory histories.

### B237. Affinity change during physical reuse

The same SC client now handles both kinds of replacement. Changing a
movable entry into a pinned one forces the stale CAS to fail. The shared
refresh operation passes the winning word to a second claim. A thief must
return empty, and the owner can recover the exact replacement box. The
122 progress and 344 runtime pool obligations passed. Both affinity
mutations failed as expected. The production Loom suite passed ten cases
including the new thief race.

### B238. Rollback while the closer is suspended

The SC overlap client starts in an arbitrary open pool with a free
cell. After reservation and pointer installation, another caller closes
the FIFO. The stale producer loses the CAS, retries with its observed
winner, withdraws the original box and returns its credit. Every prior
slot phase, typed allocation receipt, FIFO entry and affinity survives.
Skipping the credit return breaks phase restoration. Progress, retry and
runtime pool roots passed 123, 81 and 344 obligations. This execution
stops the closer before its separate free-mask seal.

### B239. Returning a credit after the high-bit seal

The rollback client can now interleave a helper between pointer removal
and credit return. The helper repeats close on a closed FIFO and seals
the physical mask through the production transport macro. A low-bit
atomic return restores exactly the original seven bits, proved from the
phase map. The original free snapshot still loses its reservation CAS.
The SC progress root passed 133 obligations. Omitting either kind of
credit return fails. The progression of other outstanding workers
remains a scheduling premise.

### B240. Sealed rollback to exclusive destruction

The physical destructor now requires the seven cell permissions and
their matching receipts independently of the free mask or FIFO word.
An executable SC client starts with arbitrary prior publications, loses
the next publish to closure, recovers its payload, and consumes all
preexisting boxes by physical index after the helper seals admission.
Every returned slot matches the initial allocation ledger. The progress
root passed 134 obligations. The model returns payloads for caller-side
destruction and excludes arbitrary destructor behavior.

### B241. Physical convergence of a sealed suffix

The SC progress root also covers states after admission is sealed. Under
the existing dispatch and shutdown assumptions every later state after
a finite point has an empty closed FIFO, mask 255, seven null pointers,
no pool-owned allocation receipts and the physical permissions required
for disposal. The theorem does not claim external handles or user
destructors have completed. Removing the high-bit premise fails. All 138
obligations passed.

### B242. Executable owner removal after sealing

The owner claim and pointer exchange accept both physical mask forms.
With the seal present the SC client takes the oldest published entry,
consumes exactly that receipt, preserves all remaining affinities and
returns the low credit. The shutdown rank falls by three. Skipping
the return fails even though the raw receipt is already out of the
pool. The progress root passed 140 obligations.

### B243. Sealed FIFO drain without an external scheduler

The sealed drain client takes exclusive access to the queue rights when
no lease is outstanding. It uses the closed FIFO length as its loop
bound and the physical owner operation for each entry. Its obligations
cover delivery in original FIFO order, no remaining receipt in the pool,
no shutdown debt and an intact admission seal. A suspended claimant
still needs the separate progress argument. This client does not
execute user destructors.

### B244. From a quiescent queue to sealed FIFO delivery

The production close macro already has an SC projection for the two
physical words. Its postcondition preserves the ID sequence, so the
owner can use it before the sealed drain with no supplied close witness.
The combined client takes an arbitrary quiescent pool, including one
whose FIFO was already closed by a suspended closer. It must report
which caller closed the FIFO and recover the original values in order.
The caller holds the pool permissions throughout. Interleavings while
other workers hold leases remain subject to the separate service proof.

### B245. Shared vacancy assertion throughout physical insertion

The production cell checks the address returned by its destructive
exchange. The isolated cell proof already checks this shared branch.
Using the same expression in the SC lifetime, history and suspended
producer clients also makes the assertion a consequence of the actual
reservation and the corresponding pointer permission. Reversing the
vacancy test should now fail at the suspended producer itself. Allocation
and native pointer provenance boundaries are unchanged.

### B246. Empty pointer teardown through the shared extraction branch

Exclusive teardown after a fair drain has enough permissions to execute
the same null exchange and guard as the production cell destructor. The
weak client uses a PCell replacement, checks that no recovery branch
runs, then consumes the cell and verifies that it still contains null.
Its reverse traversal makes no callbacks because every cell is empty.
This checks the terminal physical projection. Native AtomicPtr event
correspondence during concurrent operations remains separate.

### B247. Reservation retry after a sealed credit return

The losing producer must use the mask from the failed CAS. This is
checkable directly with the shared refresh and selection expressions.
The rollback client now checks that the loss grants no index, that the
retry sees the exact physical mask, and that selection stops before an
installation. The high bit is decisive even though all seven credits
match the earlier snapshot.

### B248. A helper racing physical rollback under Loom

The production test enters the private transport to suspend a producer
after storage and a closer after the FIFO seal. A second closer races
the original producer's rollback. The test checks the returned box
address, exact free mask, failed post-seal admission and FIFO delivery
of both earlier entries. It uses the actual reserve, store, close and
release methods without adding instrumentation to shipped code.

### B249. Checking ordered drain by allocation identity

The native test covers all 255 combinations of initial length and pin
bits. Equal payloads force the check to distinguish allocation addresses.
Repeated close, both thief policies, owner delivery and post-drain
rejection are exercised together. Miri uses all-pinned, all-movable and
alternating patterns at each length to limit interpreter cost.

### B250. Moving equal-address strong handles through a recycled slot

The SC queue stores generic payloads and the strong-owner proof already
separates the address from its linear release right. Composing those
clients needs no model of a new allocator. The combined client creates
one allocation, retains it, then sends its two equal-address owners
through successive publications in one physical cell. Both stale claim
outcomes are covered. After releasing the earlier right, the successor
must still authorize a borrow of the original payload. Only its release
can invoke the supplied finalizer. This is a finite SC composition with
an explicit size premise and a returning callback. It does not establish
concurrent weak-memory pointer provenance.

### B251. Native sibling release after slot reuse

The production regression publishes two owners of the same allocation
successively. A remote thread drops the first returned box only after
the second publication. Both a thief and a pinned owner path check
the same payload address, one remaining credit and exactly one terminal
destructor. The test is in the native and Miri box queue suite.

### B252. Rejected weak-capable owner and anchor reclamation

The SC rollback proof is generic over payloads, including paired
fractional receipts. A client can therefore give a producer its actual
payload and anchor shares and keep a weak observer outside the queue.
After physical rollback it must get both shares back, dispose of an
empty queue and take the slow release path. The payload callback checks
that the observer already sees a detached anchor. The final weak
release consumes the anchor allocation. This models exclusive access to
the slot using a PCell. Native mutex exclusion remains a premise.

### B253. Weak upgrade during cancellation under Loom

The storage model forces closure after the producer stores its owner's
box. It rolls back the physical cell, disposes of the queue and races
an external upgrade with the returned owner's release. A successful
upgrade must defer payload destruction. Destruction itself attempts
another upgrade and must observe a detached anchor. The model checks
the production queue and counted owner with instrumented atomics.

### B254. Reentrant cancellation when one queued destructor unwinds

The SC clients require returning callbacks. A native regression covers
the unwind boundary with seven weak-capable payloads and an outstanding
upgrade. One destructor panics before later slots are visited. All other
cancelled owners must detach exactly once. Only the upgraded survivor
may remain live, and its release must close the final observer.

### B255. Combined checks and duplicated credit control

At `eb2e756f8` all 52 memory proof entry points passed. The SC progress
entry point checked 194 obligations including the two composition clients.
The storage controls passed, and the memory suites passed 52 Loom cases
and 37 strict-provenance Tree Borrows Miri tests. These counts are
per suite. Included proofs overlap across entry points. They do not
establish general weak-memory refinement or unwinding callback proofs.

A further negative control queues the first release right twice while
leaving the pointer and payload unchanged. The second move must fail
before the queue can own two copies of that credit.

### B256. Winning an upgrade after rollback

The observer can acquire its two real shares before the rejected owner
is released. The cancellation client now checks both outcomes. In the
winning branch a reference obtained from the upgraded owner crosses
the rejected owner's fast debit and anchor release. A later stale
three-credit comparison must preserve the successor for the locked
decrement. The earlier closed-anchor and reclamation checks apply to
either path. The proof chooses one of the two schedules. Loom exercises
their interleavings with instrumented production code.

### B257. Concurrent release of a successful upgrade

A second Loom schedule drops the upgraded owner on its own thread
before join. This allows both owners to
attempt the fast debit before either drop finishes. A successful
observer reads through the payload reference and checks that no
destructor has run. Both terminal paths still require exactly one
destructor and permanent upgrade rejection.

### B259. Exact leased exchange for inline queue ownership

The SC inline clients previously used the public CAS slot API. The
private transport uses the leased swap. Its shared production macro
already exposes every step needed to project the swap, defensive tag
restoration and payload replacement onto one exclusively owned PCell.
The quiescent and overlapping clients now use that projection for
placement, rejection and consumption. They check the previous value
and the published tag together. The independent public CAS proof and
concurrent leased proof remain in place. The exclusive argument cannot
by itself justify the absence of an overlapping BUSY caller in Rust.

### B260. Inline owner claims after physical mask closure

The existing two-word close proof is independent of payload storage.
The inline client applies it to the packed FIFO and physical free mask,
preserving all cell values and ticket order. It can start after a
suspended closer has changed only the FIFO. The same leased extraction
now accepts either mask form. Credit return uses one unconditional
fetch-or and preserves the high bit without an extra worker load.

### B261. Returning the complete inline backlog

The packed FIFO projection already records the original slot IDs.
Both transports can use the same head and tail argument. The inline
client closes a quiescent queue and moves each payload through the
leased exchange. It checks the returned vector against the initial
slot values in ticket order, including pinned work. The terminal state
has seven empty cells, no tickets and mask 255. Service of outstanding
leases belongs to the separate conditional progress theorem.

### B262. Inline helper closure under Loom

The test pauses the first closer immediately after the FIFO seal. A
helper then races the high-bit update against a rejected inline push
and the return of a pinned owner's credit. It checks both low-bit
patterns, excludes both thief policies and ends at mask 255. All
observations of private fields are confined to the Loom fixture.

### B263. Sparse physical reuse with equal payloads

The native inline test covers all 128 initial pin layouts. It steals
each movable value in order, then returns another credit of the same
allocation to the resulting hole as pinned work. Sealed owner delivery
is compared with a reference deque by allocation identity. Each release
must leave a single external credit. Miri runs five boundary patterns.

### B264. Inline admission after close

The quiescent insert contract can distinguish an exhausted mask, a
closed FIFO with a reusable slot and a physically sealed mask. Only an
open FIFO with a free credit can accept a value. With the seal present
the shared selector yields no index, the entire cell vector and mask
are unchanged, and the original value is returned. The earlier closed
FIFO case still performs physical placement and rollback.

### B265. Final producer and owner drain

The SC client `last_offer` passes an arbitrary value through inline
admission before closing and emptying an arbitrary quiescent backlog.
The preexisting payload prefix survives at the same FIFO positions. A
successful producer contributes exactly one last item, including when
pinned. Rejection returns the input separately and adds no ticket. Both
paths recover all seven cells. This sequential composition assumes no
in-flight private reservation at entry.

### B266. Boxed oldest thief through deallocation

The SC extraction client now also runs the oldest movable CAS.
Both thief policies transfer the selected cell's raw pointer and
exclusive receipt, restore its low mask bit, and can immediately
reconstruct the payload and release the allocation in `thief_reclaim`.
The remaining ownership map is exactly the old map minus the selected
ID. A blocked thief leaves both the FIFO and receipts unchanged.
Allocator correspondence and overlapping calls retain their existing
separate obligations.

### B267. Competing oldest and newest boxed thieves

The overlapping SC client `competing_thieves` starts with any movable
ticket and two identical snapshots. It suspends either winning policy
after checkout. The other thief must return the shorter FIFO word from
its failed CAS, with the phase map and ownership unchanged. The winner
can then exchange the pointer, restore the credit and consume its own
receipt. There is no intervening publication here. The separate ABA
client covers a full cycle back to an identical word.

### B268. Rejection and competing-snapshot controls

Two storage mutations target the ownership clients. One discards the
rejected inline input while retaining all drained items. The other
refreshes the second thief's observation after the first checkout.
The controls require failures at the input-return and stale-CAS
assertions respectively.

### B269. Sharing the final release sequence

The order of removal and mask publication can be checked directly.
Use the same expansion in both transports and in SC clients. The
boxed client must advance a live lease to Returned before releasing
its credit. The inline client must finish the leased exchange and
recover a value before its bit becomes available. The expansion
checks sequencing, with separate arguments for the concrete atomic
instructions, compiler lowering and allocator provenance. A reversed
order should fail the boxed release precondition.

### B270. A claimed ticket still occupies capacity

The same Loom fixture fills each transport with six pins and one
movable box. A thief pauses after removing the only movable ticket
from the FIFO. A producer has to recover its input while the slot is
still occupied. A second attempt races the actual release. Whether
rejected or stolen back, the replacement box and the original must
retain distinct allocation identities despite equal values. Closing
and draining the six pins must restore all credits.

### B271. Inline removal and release with weak visibility

The shared release sequence is also checkable in the weak client.
`consume_slot` must execute the payload exchange with the current
claim before `free_slot` can publish its view in the mask. Preserve
the early error branch and the existing missing-return mutation.
The view and seat history premises of the lower-level operations
remain necessary.

### B272. Detached pointer and weak credit release

The boxed client can use the same expression because its detached
slot token is produced by the exchange. Keep the pointer private
across the release, carry the token through the mask OR and consume
the resulting allocation receipt only after the bit is returned.
This checks the order for both failed publication and a normal
claim, conditional on the pointer exchange witness.

### B273. Pointer representation through Strong release

The pinned Verus standard library at 7c69201 supplies specifications
for `NonNull::new` and `NonNull::as_ptr`. This allows checking the
actual wrapping and projection in the SC owner. Typed allocation
supplies non-nullness. The projected pointer must equal the original
with its provenance. The standard library specifications, allocator,
Box conversions and the correspondence of `as_ref` to a permissioned
borrow remain trusted. The weak client still uses its raw projection.

### B274. Cloning the wrapped owner across a live borrow

The SC clone client can store each fractional credit in the proof
counterpart of the production marker. The shared clone expression
copies the wrapped allocation pointer and pairs it with the newly
split credit only on a successful retain. The long-borrow client
uses that projected clone for subsequent speculative retains and
releases it before the first borrow's final use. Failed CAS attempts
still return only the observed count.

### B275. Unwinding the final cloned owner

The destructor of an over-aligned outer value observes a second
physical credit on its nested allocation, then panics on another
thread. The test checks the panic identity, nested field cleanup,
a loan held across that cleanup and exactly one final nested drop.
This exercises unwind behavior in native and Miri storage tests.
The Verus finalizer contract covers normal return.

### B276. Pointer identity across the weak fast path

A successful payload upgrade and the saved anchor share can use the
same counted clone as a normal Strong loan. The SC fast-release
branch now carries the pointer and share together. Both a stale CAS
and a refused last-owner debit return the untouched share of that
same pointer. A successful debit spends the handle before the slower
path can use it. The existing duplicate-use mutation targets this
paired handle.

### B277. Weak cancellation through boxed queue rollback

The queued cancellation client can transport the same pair of
counted owners as the upgrade client. The saved anchor payload also
uses a counted owner. A lost publication must restore both original
handles before either a successful weak upgrade or an observed stale
release can proceed. The closure hook still runs after detachment
and the final observer consumes the empty anchor.

### B278. Shared upgrade and release branches in SC clients

The two counted retains can run inside the production `upgrade_pair!`
expansion in both SC clients. After detachment a second expansion
guards both arms with unreachable assertions, so neither retain
may occur. The production `release_or_lock!` dispatch also selects
whether the paired handle can be used in the slower release. The
anchor is exclusively borrowed at the relevant cuts. The proof does
not establish progress of the native mutex.

### B279. Observing the anchor's own payload credit

The final observation before detachment can use the anchor's retained
fraction to borrow the initialized header. Only the count permission
is supplied by the pool. Both the standalone weak client and boxed
cancellation client use the same owner and field projection as
`Strong::strong_count`. The SC read supplies its permission in place
of the ordering argument. The existing iRC11 projection still checks
the ordering. A forced count of two must prevent final detachment.

### B280. Handing back the anchor permission before reentry

Use `detach_then_unlock!` to transfer the exclusive anchor permission
to an unlocked binding and inspect the same cell through that binding
before returning the detached credit. The reentrant payload callback
borrows the transferred permission. Both SC cancellation and standalone
release now depend on this ordering. The permission handoff represents
successful guard release. Mutex internals and OS wakeup are separate
obligations.

### B281. Count ABA through wrapped clone and release

The existing finite interference and count-ABA clients can keep the
original wrapped handle throughout the loan. Every successful retain
mints a handle with the cloned pointer. The caller consumes that
handle on the actual success branch. Peers store their detached share
only after checking that its pointer equals the original. The count-ABA
client drops the first owner and finalizes through the surviving clone.
The failure-refresh and stale-success controls remain in place.

### B283. Interrupted upgrade with a pending last release

After the last active owner loses its fast probe, a native test
interrupts an upgrade between the anchor and payload retains. Two
rendezvous points expose the extra anchor credit and the untouched
physical count. The poisoned lock must still allow final detachment.
The Loom counterpart races a final drop against a guarded early
return at the same cut. Loom unwraps mutex poisoning internally,
so this counterpart covers credit ordering without an unwind.

### B284. Reentrant unwind across both physical transports

The same native and Miri cancellation harness now seals seven
over-aligned jobs in each transport. A destructor reenters a closed
weak anchor before panicking. All undispatched jobs except the one
with a surviving upgrade must retire during unwinding, including
the cells after the fault. The surviving allocation retires once
its upgraded owner drops.

### B285. AtomicSlot reentry after rejection

The native test drops a rejected item whose destructor pops a prior
owner. That owner's destructor refills the slot and unwinds. The caller
must still retrieve the replacement. Loom races the rejected item's
destructor with another claimant, allowing a temporary BUSY rejection
of the refill, and checks one destruction for each of the three
owners. Both cases use public slot methods.

### B286. Shared admission, publication and rollback

The admission branch can be checked directly for both storage
backends. `push_transport!` dispatches on the reservation, places
the value once, and reports success only when publication succeeds.
Failure before placement returns the input. Failure after placement
must extract the unpublished payload and restore its credit. SC
clients run this dispatch with the physical slot and ticket steps,
returning the selected ID on success as evidence for their callers.
The atomic retry histories and the already-sealed mask check remain
separate cuts.

### B287. Closing inside the production push call

A test transfer pauses after the real boxed pointer swap, keeping
the full production `Transport::push` on the producer's stack.
Loom closes both words before resuming that call. The failed
publication must return the original allocation, empty the pointer,
leave no ticket and restore mask 255. Only the test transfer adds
synchronization.

### B288. Exact capacity across physical offers

The successful reservation CAS can expose its remaining word
directly from the shared selector. For both quiescent transports
the selected low bit is the only one removed on acceptance. A
rejection must leave the entire original mask, including its seal
when present. This relies on the exact release OR after rollback.
Concurrent returns from other holders belong to the separate
overlapping proof.

### B289. Identical interrupted push in both backends

The forced close fixture now wraps each real transfer implementation.
The inline case moves a boxed sentinel into the leased cell to retain
an allocation identity that is independent of the queue. The test
pauses after placement, closes, resumes, and checks the original
handle, no pending ticket, empty slot and complete sealed mask.

### B290. Saturated queue retry with one returned credit

The quiescent extraction clients can expose the bit added by the
actual release OR. A failed claim changes no bit. In the inline
client, reject an offer against a full queue, pop the owner's oldest
item and retry the very same value. Only the retired seat can be
reused. The other six occupants survive in order with unchanged
affinity and the mask returns to zero.

### B291. Keeping the old receipt live across boxed retry

The full-queue client can retry the identical input pointer and
linear receipt. It delays consuming the removed head's receipt
until after the new allocation has been published into that same
physical cell. The other six receipts are unchanged. This argument
does not assume distinct pointer addresses for zero-sized values.

### B292. Executing the shared release body on rollback

Both SC push clients now nest the production release macro in the
publication failure branch. Inline rollback and delivery call the
same exclusive slot removal. Boxed rollback and delivery execute
the destructive pointer swap and the lazy non-null branch before
the mask OR, carrying the allocation receipt out of the macro.
A rollback-only mutation replaces the swap with a load and must
fail the empty-cell invariant even though it reads the right address.
The SC client owns the mask across the call. Concurrent publication
ordering still depends on the separate release and acquisition proofs.

### B293. Saturation and physical ownership differential

The two native queues run identical retry histories for all 256
combinations of seven initial affinity bits and one retry bit.
Every value compares equal. Allocation identity distinguishes the
rejected item and all survivors. The removed head remains live
until the new occupant and all six survivors have been taken.
The Miri configuration samples five affinity patterns.

### B294. Shared free-mask reservation dispatch

The SC clients can check the actual grant decision by sharing the
candidate selection and CAS result match with the production loop.
This is independent of the compiler lowering of compare-exchange.
A zero or sealed observation returns no ticket. A winning exchange
returns the selected index. A loss returns the observed word to
the existing retry handler. The stale-open client tests the same
dispatch against a sealed mask, with a negative control that grants
the stale candidate. Native orderings and matching memory histories
remain separate weak-memory obligations.

### B295. Weak histories and grant dispatch

Both mask-history clients feed the shared CAS decision directly
into the retry handler. The success client must return the index
whose bit disappeared in the RMW. The miss client must discard
the candidate and preserve the competing value, including a seal
observed after an open snapshot. These clients receive their CAS
results from the success and failure histories. Native execution
producing the supplied history is still assumed.

### B296. A bounded terminal reservation loop

The production CAS dispatch and refresh operations can run in a
terminating SC loop once the physical mask is sealed. Its only
possible back edge follows a failed exchange from a stale open
snapshot. The refreshed word disables a second CAS. This client
now handles sealed inline offers and late boxed reservations
after an interrupted close and a credit return. A negative control
requires the actual competing mask even though replacing it with
zero would also reject the offer. The bound applies after sealing.
It gives no bound under sustained open contention.

### B297. Free-mask retry until a quiet iteration

The claim and publication proofs already admit finite interference.
The free-mask loop can use the same swap projection with ownership
partitions for every cut. A failed CAS advances over a changed word
and must refresh with that word. A grant applies to the latest slot
partition, even if the numeric mask repeated. Zero may reject at the
original load while a concurrent return restores capacity. A seal
cannot disappear. The final quiet iteration supplies termination,
so this is conditional progress. Interference swaps summarize writes
and do not occur in the production loop.

### B298. Leased transfer result handling

The private inline adapter can share its result handling with the
SC clients without exposing a cell reference. Both quiescent and
overlapping placements check the production vacancy predicate.
Rollback and delivery unwrap the same extraction result under an
exclusive lease. The vacancy mutation rejects an empty prior cell
and must fail the insertion proof. The raw move inside UnsafeCell
still depends on the exclusive-access argument and Miri checks.

### B299. Weak leased transfer adapter

The weak clients already establish that a valid reservation or
claim cannot fail a slot exchange. After the real exchange they
can execute the shared placement predicate and extraction match.
The producer must establish vacancy before staging a ticket. The
consumer must obtain Some before it can return a credit. Other
callers without an exclusive lease still need the defensive
mismatch branch.

### B300. Public transport method projection

The shared public definitions can feed their capacity and both push
flags directly to an SC client. It checks original-value rejection,
slot identity and the exact pinned or movable tail byte after
publication. The removal projection hides the released index and
retains a witness relating the returned payload to the prior cell,
affinity policy and returned credit. A syntax guard pins the public
method names, FIFO calls, index forwarding, release and snapshot
queries. The guard catches routing changes but does not execute
Option::map or Rust method dispatch in Verus. The physical client
uses inline cells. Boxed raw conversion remains a separate boundary.

### B301. Arena identity retry and exhaustion

The arena CAS proof already establishes a strict increase on loss.
The production loop can therefore be projected with a decreasing
rank equal to the remaining ID space. The SC client uses a finite
sequence of intervening allocation frontiers. It only advances the
counter and shares the production retry assignment and return value.
The bound does not depend on the number of supplied frontiers. At
MAX the caller gets no ID, and a successful caller receives exactly
the old counter value. The projection checks the relaxed ordering
tokens. The separate weak history supplies the monotone counter
assumption. No eventual CPU service is inferred.

### B302. Physical inline adapter arguments

The native and Loom wrappers pass their inline module items through
unchanged. The proof projection matches the transfer implementation,
the leased cell type and public API invocation. Its place and remove
clients execute the actual exchange arguments over exclusive slot
permissions, alongside the previous result checks. The same two
operations serve both the quiescent and overlapping clients. The
public method projection itself still runs in inline_progress.
The private wrapper field and Rust trait resolution remain trusted.

### B303. Slab admission after physical holds

Under the lookup lock the production claim can share its retirement
gate and acquisition order with both physical clients. The SC path
runs the node clone before acquiring a group credit. The weak path
rejects retired admissions and retains the physical owner on logical
contention. A mutation drops that owner on failed admission. The key
lookup, mutex exclusion and the lifetime of the scoped or owned
arena hold remain premises. No user callback runs under the lock.

### B304. Last-release removal outside the slab lock

Both retirement paths now share the decision to remove only on
a final release, with a statement boundary for ending a temporary
mutex guard before payload destruction. SC and weak clients use
the key from that decision for arena removal. Mutex guard destruction
and unwind behavior remain native assumptions. A regression test
uses a destructor that reenters the same slab, inserts and retires a
new entry, then panics. The table must still serve another insertion
and reject the old key after both direct and lease-driven retirement.

### B305. Initial admission before slab publication

The shared construction sequence supplies the initial count and
retirement flag to both native storage and the physical proof clients.
The SC client checks one logical admission. The weak client creates
the physical node before returning its initial views. The keyed arena
insert is checked separately. This composition assumes mutex exclusion
and leaves the construction of native Strong handles to the existing
pointer boundary.

### B306. Competing last releases with a reentrant destructor

Loom races direct retirement against the final lease drop using the
production slab and Strong implementations. The payload's destructor
reenters the same table, requires the prior key to be gone and inserts
and retires a nested value. After the join there must be exactly one
outer destructor call and no occupied slots. This covers lock scope
in the race that complements the native unwind test.

### B307. Initial retained payload inside the weak anchor

The native weak-capable constructor and the physical clients now
share the initialization sequence. The saved share must be present
when wrapped, before allocation of the anchor. The SC queued rollback
and standalone detachment clients run the counted clone through this
path. The weak client joins the initialization views before creating
the guard. Its mutation clears the saved payload before protection.
The Mutex to PCell correspondence remains a premise.

### B308. Upgrade overtaking the queued owner's pending release

The boxed rollback client can now insert a weak upgrade after the
failed shared decrement, independently of an earlier upgrade. The
releasing owner must observe the saved share and its new peer,
preserve the protected slot, and return its own root. Only the
successor may detach the saved share after the next decrement.
A mutation forces the premature final count. This SC interleaving
does not establish lock fairness or arbitrary native histories.

### B309. Stateful wrapped scan with equal values

The physical scan can be projected with a callback indexed by
invocation number. Two equal elements may now receive different
answers. The client verifies the exact argument at each probe on
both sides of the wrap and stops on the first accepting response
or an explicit interruption. An interrupted or exhausted scan
returns the deque unchanged. Success uses the existing head, prefix
and suffix removal bodies. Callback termination, the mapping from
FnMut state to the supplied reply sequence and actual panic unwinding
remain assumptions. Native tests distinguish equal-valued boxes by
address over every offset, stop ordinal and width through seven.

### B310. Physical removal and shorter-side selection

Selection and removal now use the same production branch for both
the stable-predicate client and the per-probe history client. The
front branch pops directly. If the prefix is shifted then it must
have at most as many survivors as the suffix, and conversely for
the suffix branch. Selecting the longer side fails a control even
when FIFO order would still be correct. This bounds the number of
positions to shift. It does not bound callback or wall-clock time.

### B311. Checked append through wrapped growth

The native fallback and SC append client now share capacity selection
and the decision to grow only on rejection. Capacity doubles with a
floor of four and reports overflow before multiplication. The client
passes the rejected item into the existing transfer loop and checks
the final sequence after both direct and growing appends. The proof
generates an empty destination with a loop. Native Vec allocation,
resize_with and allocation failure remain trusted.

### B312. A checked lower-level observation for strong retries

The pinned Verus [compare-exchange wrappers](https://github.com/verus-lang/verus/blob/d2b273e8d5831a607c144597d57e885f8050d34a/source/vstd/atomic_weak.rs#L864-L920)
pass `current` (the expected word) to [update_fail](https://github.com/verus-lang/verus/blob/d2b273e8d5831a607c144597d57e885f8050d34a/source/vstd/atomic_weak.rs#L612-L643)
on `Err(v)`. That relation uses its value argument as the history value at
the read timestamp. For a mismatch, `excludes_expected` in
`proofs/support/failed_load.rs` shows that the expected and actual
relations cannot both hold for one receipt.

`irc11/strong_retry.rs::retry_from_load` uses the unmodified lower-level
load contract to construct the read-only projection. The points-to
permission is borrowed throughout. The timestamp, message and thread
views come from that load. The two unused store fields have no effect
on failure. A mismatch runs the shared retain and retry decisions on
the returned word. Equality is inconclusive. The control substitutes
the expected word and requires the mismatch assertion to fail.

No extra runtime read is introduced. This checks the failure relation
on a physical load, leaving correspondence of a native CAS error with
that observation conditional. No verifier fork or new trusted premise
is used.

### B313. Physical mask observation through a new reservation

`irc11/box_admit.rs::after_loss` applies the B312 read projection to
the production mask load with the machine's real points-to permission.
Equality gives no failed receipt. A different zero or closed mask stops
without changing the ledger. A different open nonempty mask drives
`reserve_slot` and either returns a tracked lease at the new mask or
preserves the entire machine on another failure. The control retries
with the stale expected word. The first observation models a mismatch
only. It does not equate the read and the subsequent CAS or assert a
failure value contract for the latter.

### B314. Failed publication through the physical lease decision

`irc11/box_retry.rs::publication_loss` projects a FIFO acquire load
onto the observed-word mismatch relation and runs the shared refresh
decision using the producer's outstanding lease. The returned image
cannot be full and open. An open image preserves the initialized cell
and a closed one transfers its unique lease to rollback, even across
an older sealed FIFO image. Matching reads give no CAS evidence and
preserve ownership. The mutation passes the expected FIFO word into
the actual-value argument. The projection has the B312 limitation.

### B315. Publication retry and physical rollback continuation

`irc11/box_push.rs::retry_push` connects the B314 decision to a new
FIFO attempt. A second loss returns the same initialized lease with a
different reply. Success publishes a ticket on the observed predecessor.
The sealed branch carries its abort lease and the read view through an
unchanged physical pointer projection. Its `finish_rollback` continuation
checks a supplied exchange after that view, executes the pointer removal
and release, and returns the original payload with a null slot and the
credit restored. The mutation conflates repeated contention and equality.

This is a pair of cuts at a caller-supplied exchange. The exclusive
PCell projection still requires agreement with native AtomicPtr, and
the first mismatch remains a read projection as in B312. The continuation uses
the same FIFO location and the view acquired at rejection.

### B316. Rejection after unrelated board changes

`retry_push` now establishes agreement between the private rollback
lease and the authoritative phase. `box_rollback.rs::delayed_reclaim`
accepts a sequence of isolated board changes on other cells. It recovers
the original edge, physical exchange predecessor and payload, even if
the FIFO or free mask has since advanced. The execution still requires
a live sealed machine with matching physical pointers when it resumes,
and a supplied pointer exchange after the rejection view. The control
allows the protected slot itself to change during suspension.

### B317. Executing finite strong failure prefixes

`irc11/strong_retry.rs::read_until_match` holds a single history
permission and executes repeated relaxed observations. Each mismatch
runs the retain retry decision, advances the timestamp strictly and
charges one step. The loop stops at zero, saturation or a matching
observation, with a bound from the first read to the returned timestamp.
The control charges two steps per mismatch. This checks termination
of the read projection over a fixed history. A matching observation
may still be stale, and growing histories still need a progress
assumption for an individual caller.

### B318. Physical count read through clone and release

The measured retain client in `irc11/strong_resume.rs` borrows the actual
header from a live share. It runs B317 against that count, proves the
returned word is positive from dense history, and uses it in the
production clone attempt. No supplied sequence of observations is
needed. At a single surviving owner, `retire_measured` keeps a loan
through the discharge of a possible peer, checks the borrowed value
and calls the physical final release. The control omits the peer
release. Only the observation prefix is a read projection. The final
attempt uses the checked CAS and makes no inference from a failed
CAS about the actual history value.

### B319. Allocation and peer visibility through measured retirement

The first observation in B317 now respects the initial count timestamp.
A creator starting at the newest timestamp has a zero mismatch budget.
`measured_cycle` starts from allocation, attempts a peer share, releases
an acquired share using a distinct supplied worker view, and executes
the second probe and final release on the creator. On a grant the
creator's final view contains the worker's initial view. The mutation
substitutes the creator for the worker when releasing. Transport of a
new share to the worker is not modeled by this sequential client.

### B320. Native and Loom checks for the read boundary

The Loom storage test pauses between the physical count load and
`clone_attempt!`. A joined peer forces either 2 to 1 or 2 to 1 to 2
before the attempt. Only the changed count requires a retry. Both
paths must leave a single usable successor and exactly one destructor.
The native storage test instead races repeated public clones and
releases. The final destructor checks both relaxed writes before the
scope joins. Its iteration count is reduced under Miri. These tests
exercise native decisions where the B312 proof remains conditional.

### B321. Physical inline read after the first mask seal

`inline_mask_end.rs::after_mask_seal` uses the shared relaxed mask
load at any coherent point in the sealed suffix. If the observer's
view already reaches the sealing timestamp, the observation is
closed even after unrelated releases. Every earlier open candidate
therefore differs, and the B312 read projection has zero remaining
open retries. A mutation removes the observer's lower bound. Threads
that have yet to observe the seal are still covered only by the
conditional suffix bound.

### B322. Physical mark retirement and the queue recheck

The `marks` client of `irc11/ticket_gate.rs` executes the Release OR and
AcqRel AND with permissioned weak atomics. Across arbitrary intervening
RMWs, a clear after publication acquires the producer's prior queue
update. The owner's second Acquire read cannot precede that update. At
an unchanged queue frontier it returns the published word. Later queue
removals can legitimately yield an empty queue. A later OR instead
persists through unrelated clears and idempotent sets until the next
clear of the selected bit. Controls independently weaken each side.

`scripts/driver-token.py` checks the corresponding source decisions
and orderings. The weak proof assumes the supplied histories belong to
the selected queue and mark word, and that publication and callback
views follow program order. It does not prove an atomic multiword scan
or delivery by the operating system.

### B323. Physical rearming after the packed queue check

The mark client now follows the acquired queue word through the
little-endian occupancy test and the Release OR. At an unchanged
frontier the result equals the low three bits of the last byte being
nonzero, independently of the close flag. Empty returns leave the mark
permission unchanged. A positive result leaves the selected bit set
and the repair event carries the publication view. The operation may
start with other bits changed since retirement.

### B324. Scanning older mark words

`marks::inspect_mark` checks an Acquire read against every intermediate
image since a producer OR. If no operation has cleared its selected
bit, observing the mark at or after that write imports the producer's
view, even when the snapshot is older than the frontier. A missing bit
must come from a timestamp before publication. The proof bounds stale
observations per word. A scan that starts behind the publication still
needs a separate notification mechanism.

### B325. Driver notification before a marked scan

`marks::after_token` composes two modification orders. The producer
sets its queue bit before an AcqRel driver notification. A later
AcqRel token consumption on that byte transfers the mark view to
the scanner. With no intervening clear of this queue, the physical
scan can no longer report a word missing the bit. This assumes a
completed consumer RMW and the matching physical locations. It does
not prove thread unpark, driver delivery or scheduling fairness.

### B326. Real marked words and a racing producer under Loom

The memory Loom ticket-gate test now includes `Marks` and
`tickets::Word` together. A producer publishes between a stale
empty check and a possible clear. Either a positive recheck or a
consumed AcqRel notification requires the mark and ticket before
joining. The owner drains and closes the word, clears the stale bit,
checks the neighboring bit through wraparound and finally observes
an empty scan. The byte models the token handoff only.

### B327. Two snapshots at the scan boundary

`marks::split_scan` checks the paired reads of the starting word
when `Marks::next` wraps. The second timestamp cannot precede the
first, even with unrelated word updates and a delay between reads.
Once the first snapshot reaches a still-pending publication, either
the first upper mask or the second lower mask must be nonempty. The
two snapshots may differ. This addresses the split word only and
assumes both reads are reached if the intervening scan found nothing.

### B328. NonNull round trips are SC only

The SC client checks the native pointer wrapping and extraction
expressions. An attempted reuse in weak release histories failed in
job 160936134192. The pinned weak vstd lacks specifications for
NonNull, its constructor and its raw accessor. The weak client checks
the raw pointer identity and initialization after that boundary.
Neither proof establishes the native Box conversion or lowering of
NonNull::as_ref to a permissioned ptr_ref.

### B329. One checked header borrow in weak ownership clients

The counted clone, fast release, upgrade, detachment, slab admission,
slab debit and measured retry clients now route their payload or count
access through B328's wrapped owner. Payload accesses compile the
production `owner_value!` expression. The shared loan requires a
matching initialized fractional resource and returns a reference
bounded by the life of that share. This leaves the conversion to
`ptr_ref` at one point in the weak owner implementation. The B328
mutation checks the common raw extraction. No new unsafe operation
or trusted primitive is introduced.

### B330. Source projection for the native Strong methods

The SC permissions support a quiescent first attempt. The available
pointer contracts do not cover native Box conversion or an arbitrary
unsafe borrow. `crates/verus-memory/check-owner.py` checks the exact
constructor, destructor, fast-release, allocation and trait bounds
before extracting the pointer, dereference, count and clone bodies.
It emits a client of `strong_borrow.rs`, replacing the native
`as_ref` boundary with a permissioned borrow and injecting the count
permission. It projects one loop iteration, maps rejection and retry
to explicit exits, and transfers a fresh fractional credit only on
successful CAS. Under exclusive SC access only saturation can prevent
the clone. The iRC11 clients separately check interference.

Run `python3 crates/verus-memory/check-owner.py` with the same `VERUS`
as the storage suite. Five source mutations cover cross-thread bounds,
mutable aliasing, raw reconstruction, retry and dropping a spent
credit. The extractor compares tokens after removing whitespace and
line comments. This guards against source drift, with expansion,
unsafe borrow semantics, Box conversion and unwinding still in the
trusted boundary.

### B331. Locked release from the native weak owner

The same source check now includes weak construction, cloning,
downgrading, upgrade, dereference and drop. It projects the locked
decrement and observation into a client of `weak_raw.rs`, representing
the lock by exclusive access to the protected option and handing the
detached share back only after an unlock marker. The source must debit
the active credit first. Starting with two credits detaches the saved
one. Starting with more leaves the option untouched. The guard adds
three mutations for the debit, unlock and count callback.

The sequential projection does not model poisoning, OS mutex delivery
or a panic in Drop. The locked-interference and reentrant clients check
the complementary cases with their own stated premises.

### B332. Negative controls inside the SC projection

The owner checker also mutates the generated verifier input after
successful source extraction. Discarding a minted share and observing
a constant zero at locked release must each fail a postcondition in
the generated client. Compiler errors and mutations that do not target
exactly one occurrence are rejected.

### B333. Upgrading from a physical anchor permission

The owner checker now extracts the native `upgrade_pair!` call.
A client holding the physical slot permission borrows the protected
option through the projected weak anchor. Both retains use the B330
clone body. Closing rejects the operation without a count change.
Success returns a pair of distinct credits on the original allocations.
When the second retain exhausts its count, the client explicitly
returns the provisional anchor through `nonfinal`.

The proof requires headroom for the first retain. Its absent pair
represents either a closed slot or completion of cleanup after a
second-retain failure. Native exhaustion still panics. The match
between actual panic unwinding and that cleanup remains trusted.

### B334. Both exhaustion paths at weak upgrade

The guarded upgrade projection removes B333's first-retain headroom
condition. Its result now distinguishes closure, anchor exhaustion,
payload exhaustion and a live pair. Anchor exhaustion returns before
the payload can be touched. Exhaustion of the payload discharges the
extra anchor. Only the live pair increases either count. The two
exhaustion tags model exceptional exits, not public return values.

### B335. Cancelling an upgraded owner with a live predecessor

`cancel_upgrade` runs the guarded source projection with at least one
other active share besides the protected one. A successful upgrade
reads the successor's count, executes the SC fast debit and releases
the provisional anchor. Both counts, allocation receipts, the weak
observer and the protected credit survive the round trip. The new
negative control skips the provisional release after payload exhaustion.
This is the quiescent cancellation path. Concurrent last releases still
need the interleaving clients and their mutex assumptions.

### B336. Native source projections over both allocation lifetimes

`checked_cycle` extracts the constructor's `anchor_start!` and creates
both typed allocation permissions. It downgrades, upgrades and cancels
a successor, then invokes the projected locked release on the original
owner. The detached payload is reclaimed with the weak observer still
alive. A callback must see an empty anchor, a later upgrade must skip
both retain operations, and the final weak release must recover an
empty cell. This is a quiescent SC execution. Unwinding, actual mutex
scheduling and the Box boundary retain the limitations above.

### B337. Project fast release and the fallback from the two native bodies

The owner checker extracts `Strong::release_if_shared` and the dispatch
in `StrongWithWeak::drop`. The count read before CAS is arbitrary, so
the check covers a stale observation as well as a live one. The
projection replaces forgetting a spent handle with recombining its
permission. A missed attempt must return the original handle to the
locked branch. The lifecycle client cancels a successfully upgraded
owner on the fast path, then observes a stale three at count two on
the last active release. A control discards a returned handle instead
of debiting under the lock. The exclusive permission spans the modeled
CAS and fallback, so interference during lock acquisition remains a
separate obligation.

### B338. Follow the Drop pointer to physical reclamation

The verifier can follow the handle pointer and its typed receipt
through the last debit. It cannot prove the conversion of a native
Box from its raw pointer. The source projection now takes the raw
identifier from the actual `Box::from_raw` call and passes it to
`finalize_raw`. Both the final payload release and the final weak
anchor release in `checked_cycle` use this projection. The intervening
anchor release must return a live pool with the same address, allocation
receipt and count reduced by one. This checks a normal callback return.
The behavior of a panicking destructor still depends on native drop glue.

### B339. Project both native retain-pair callers

Both source sites have the same pair expression after renaming their
borrowed Option. The checker extracts and compares them. The direct
call receives the active owner's Option and takes no guard. A separate
guarded entry requires the cell permission to match the anchor's
identity before borrowing the protected Option. The constructor client
now cancels both a direct clone and a guarded upgrade before the final
release. A new source mutation substitutes an absent direct owner.
These checks cover caller identity and both retain orders under the
same SC permissions. They leave overlapping native scheduling to the
existing interleaving and Loom checks.

### B340. Return the winning count from the native clone iteration

The projection now separates the initial load from one extracted
`clone_attempt!` iteration. The iteration accepts an arbitrary count.
A failed CAS must return the actual distinct count to the loop and
preserve the live allocation, source credit and debit permission.
A rejected zero or exhausted count does not attempt the CAS. Only
success can return a new credit. A control feeds the stale count back
into the retry. With an exclusive permission over both load and CAS,
the caller proves that retry is unreachable. This is an SC argument.
The pinned iRC11 failed-CAS specification still has the mismatch
documented above.

### B341. Use the projected destructor for every nonfinal Drop

The locked debit, failed payload retain and cancellation now all
invoke the same projected destructor as final payload and anchor
release. Each of these three nonfinal calls must recover a live pool
through the error branch. An early callback cannot satisfy that
branch's precondition. The rollback control now deletes the projected
anchor destructor call.

### B342. Check the native BoxQueue cell sites against index_history

The SC root already proves placement, rollback, pop and quiescent
destruction with typed receipts. A source projection can check that
those expressions still correspond to their native callers. It cannot
verify the Box conversions, auto-trait lowering or arbitrary executions
of AtomicPtr under weak memory. `check-box.py` extracts the two Cell
methods and compares each exchange with its permissioned SC site,
including the selected index. Both rollback and pop must reconstruct
ownership before returning the mask bit. The guard also checks the
native destructive Drop, transfer adapter, auto-trait marker and
exchange ordering. It rejects seven source mutations. The check is
textual and runs from the existing owner checker. The Verus run on
`proofs/index_history.rs` still establishes the SC claims.

### B343. Keep the weak raw pointer cut explicit

The weak release client preserves the allocation pointer including
provenance through the wrapper, borrow and deallocation. The weak
control substitutes null in this accessor. The SC control still
mutates the production NonNull conversion. No specification was
added to the pinned verifier.

### B344. Check both weak cell replacement sites

The same source projection checks placement and removal in
`irc11/box_physical.rs`. The exchange order must constrain both
supplied events, and replacement must use the selected cell and its
permission. Two additional mutations bypass the take ordering and
substitute a different placement permission. The substitutions are
checked textually. The relationship between PCell replacement and
the actual weak AtomicPtr event remains a premise.

### B345. Link both native retry exits and ordering tables

The source check now maps `apply_word` and `reserve` to the same
refresh and return branch in all three `index_retry` loops. It checks
the public claim policies and publication path, then compares each
ordering emitter's positional arguments with the weak transport
specification. This covers both failed CAS orders, the mask OR and
the two initial loads. Six new mutations change the winner, exchange
arguments, emitted orders or return. The loop proof still assumes
a finite interference prefix. The source guard does not prove
eventual CAS success under unbounded contention.

### B346. Match Strong orders across all three weak clients

The checking script compares the ordered macro parameters, native
constants and use sites for retain, observation, release and count
read with the bindings in `strong_create`, `strong_drop` and
`strong_detach`. Six mutations target the native emitter, shared
table, CAS failure operand and each weak client. These checks address
source drift. They cannot establish the correctness of the compiler's
lowering or repair the failed-CAS specification.

### B347. Transport the measured peer before its physical release

The existing gate witness can model publication of a counted share
to a different view. It does not verify a platform mutex or a thread
scheduler. `strong_resume::physical::measured_cycle` now puts the
pointer and fresh share into one PCell. The gate publishes its permit.
An acquiring worker must recover the same pointer and credit before
borrowing the payload. Its release records the post-acquire view.
The creator's final release imports that view and therefore the
worker's initial view. The existing substitution control still sends
the debit through the wrong view and must fail at the receipt check.

### B348. Native and Loom peer handoff

The shared storage test holds an empty mailbox lock and starts the
worker before creating the counted allocation. Releasing the lock
publishes one peer. Both owners then perform distinct relaxed writes
after leaving the critical section and race their final debits. The
destructor must see both writes before the join and execute once.
The test exercises both possible final owners under Loom and uses the
native mutex and Strong implementation in the storage Miri target.

### B349. Either side may perform the final release

The worker can now keep its borrowed reference across the creator's
physical release. The creator debit must appear in the remaining
pool. The worker reads the still-live payload before spending its
credit and acquires the creator view at final reclamation. A control
substitutes the worker view for the recorded creator debit. Together
with B347 this covers both release orders following a successful
handoff, including later measured clone attempts by the survivor.

### B350. Carry counted handles through slab retirement

The existing SC node proof can be replayed with the checked Strong
projection. The slab checker substitutes one Counted handle for each
pointer and share pair, then runs the projected dereference, retain
and release bodies. The claim's borrow remains live after removal
has invalidated the key and the arena has dropped its owner. Exactly
one physical node credit must remain. A control omits the arena's
debit. The original proof continues to check the logical group,
allocation and generation protocol. The claim, debit, retirement and
callback sites are guarded textually. The projection does not model
a platform mutex, the arena allocation's own reference count or panic
unwinding through the callback.

### B351. Executable owner histories for the lease group

The generated slab root now uses a vector of actual counted handles
for its group allocation. A finite trace can borrow from any live
handle, attempt a clone with a supplied observation, or retire a
nonfinal owner. A rejected observation cannot add a credit. Removing
a handle moves the tail into the gap. Once commands end, the loop
spends every remaining nonfinal credit before invoking the callback
that retires the node. A missing debit must violate the exact vector
length invariant. The vector is a proof harness for client-held
handles. It does not change native storage or promise a bound on
the length of client histories.

### B352. A borrowed counted owner survives boxed reuse and rollback

The SC queue client uses the native Strong projections for both
owners of one allocation. The same-word reuse proof delivers them
through a cell that has been recycled. The second can then pass
through a stale publication, rollback and disposal of a separate
empty queue. Its borrow must remain live across release of the first
owner. The second owner alone recovers the payload. A control omits
the first debit. This composes existing quiescent queue guarantees,
including the pinned and thief policies. The exact weak AtomicPtr
correspondence is still conditional.

### B353. Counted ABA and publication loss in native and Loom tests

The native boxed reuse test races another publication with close.
The returned Box and borrowed allocation addresses must match whether
the queue accepted or returned ownership. The Loom case forces the
second publication to stop after placing the counted pointer into the
reused cell. It seals that queue and rolls back while the old owner
can retire on another thread. The loan must survive queue destruction
and the other release. Only the returned owner can destroy the value.

### B354. Public claim and affinity forwarding

The cell checker now follows the BoxQueue API macro to each policy
and its selected slot. Public pinned publication must pass the local
flag, a successful claim must release exactly its returned index and
oldest-steal cannot dispatch to newest-steal. Three mutations exercise
these forwarding points. The close adapter must pair FIFO closure
with the mask release.

### B355. Keep the arena alive until the last claim releases it

The last-group suffix can track the outer allocation as well as the
group and node. `hold_table` starts at a table with an admitted lease
and retired key. It clones the counted table for the group and spends
the public slab handle. The group's last callback borrows the slots
through an exclusive PCell permission, reclaims the retired key and
releases the removed node credit. It then spends the arena handle
before the claim's node credit, matching the guarded Claim field
order. The node loan must still work. The third mutation omits the
external slab debit.

This suffix starts with two table owners and no other concurrent
arena user. It models the table slots as the cell contents and keeps
the free-list metadata in the existing arena refinement. The
destructor callback returns the remaining slot state for inspection.
Destruction of unrelated entries, concurrent mutex behavior, actual
layout and panic unwinding remain outside this proof.

### B356. Check destruction of an unrelated entry

A shared native and Loom test leaves a second entry in the arena,
retires the leased entry and drops the public slab handle. Two group
members race to release the final claim. Neither value can be
destroyed while a lease remains. The arena's unrelated value must
then drop first and the retired node second, each exactly once.
This exercises the native field order and the unrelated destructor
that the B355 proof leaves outside its returned table state.

### B357. Finish the native retain retry after interference stops

A stale count in a group history now triggers another projected
iteration using the winning count. Since the atomic permission remains
exclusive after the supplied observation, a mismatched candidate can
lose only once. The loop variant is one for a stale word and zero for
the actual count. Only an invalid zero or saturation can return no
handle. A control returns immediately after a lost CAS. This proves
the quiet suffix, without assuming the native caller will eventually
get such an interval.

### B359. Execute the address part of both weak swaps

The pinned iRC11 library supports an executable atomic word but not
AtomicPtr. The [address client](../crates/verus-memory/irc11/box_address.rs)
uses a weak usize swap with the BoxQueue exchange order and the
production PCell pointer projection. Each returned address must agree
with the pointer from the corresponding destructive exchange. The
client derives visibility from the two executable RMW receipts and
checks recovery with the typed allocation permission. A control
publishes zero instead of the initialized address.

No integer becomes a pointer. The typed cell retains provenance even
when distinct zero-sized values have equal addresses. Treating the
address RMW and exclusive cell change as the same native AtomicPtr
operation remains a refinement premise. This checks a single cell
under exclusive access, without modeling concurrent queue placement.

### B360. Keep the first allocation live through an empty retry

The address client now compares both the returned word and the
replacement word with the typed cell at all three swaps. A second
take before the first receipt is consumed must import the first
remover's view, return null and leave the cell empty. Only then
does the client consume the original typed receipt. A control makes
the last RMW republish the old address.

### B361. Bound the work to drain a finite group history

The executable lease-history client counts loop visits. Every
client command can add at most one handle. Every cleanup visit
removes one. For N commands, the client proves at most 2N visits
before the last debit and the callback checks that bound. This is
a bound on the modeled command and cleanup loop. It excludes
time spent acquiring a lock, retries under continuing interference,
and the callback itself.

### B362. Retire inside a borrowed callback while an owned lease survives

The generated slab replay now acquires a scoped group while the
original owned group is live. The callback retires admission and
then reads through its node loan. The scoped group's final logical
release cannot remove the key because the owned lease remains.
Its physical node release must leave exactly the arena and owned
group credits. A control skips that debit. The shared native and
Loom field-order test now invokes retirement within `with`, checks
that reacquisition fails and observes both occupied slots until
the last owned lease disappears.

### B363. Inductive weak address and receipt invariant

A reusable step now carries the address history, exclusive typed
pointer and optional allocation receipt together. The invariant
allows any empty take. A nonempty placement requires an empty cell.
Every exchange advances the address frontier by one, transfers the
old receipt out and installs exactly the incoming receipt. It never
creates a pointer from a number. A mutation omits the receipt swap.
The caller still supplies exclusive cell access and the assumption
that this paired operation corresponds to a native AtomicPtr swap.

### B364. Delayed retirement through two weak exchanges

The recycling client executes two put/take pairs on the same cell.
The consumer holds the first allocation until after the second put.
It recovers the two original values in order and carries the first
sender view through the four-event chain. The two typed receipts
remain distinct resources even for equal zero-sized addresses.
A mutation attempts to consume the first receipt twice. The native
AtomicPtr lowering premise from B363 remains open.

### B365. Check both halves of the weak exchange against production

The source guard derives the put and take expressions in move_address
from the native Cell methods, changing the target and adding the weak
permission. It checks the complete address and receipt steps, the
shared ordering table position and the integer swap arguments.
Five additional mutations cover the order, two pointer-address
substitutions and the two typed cell operations. All 23 BoxQueue
source mutations are rejected locally. This is a token comparison.
It does not establish that the two-step model is indivisible on
native hardware or eliminate the exclusive access premise.

### B366. Admission rejection while a callback holds a loan

The executable group_claim macro can be replayed under the slab
lock projection after the callback retires its own key. The closed
branch is provable without making a second node clone or acquiring
a logical group. Preserve the original callback loan across that
failed claim and still debit the scoped owner. A control reopens
just the second attempt. The production macro arm must test the
retired flag before holding the arena, cloning the node or retaining
a group. Source checks reject removing the flag or the hold. The
native lock and callback termination remain assumptions.

### B367. Lost fast debit followed by a successful upgrade

The SC projection can connect the native failed probe, pair retain,
locked debit and field release in one executable trace. The original
owner loses its probe with two credits. A weak observer upgrades before
the lock is acquired. Its payload reference crosses the original
owner's locked debit and the old anchor's field release. Both counts
return to two and the anchor slot must remain populated. Only the
upgraded owner can now initiate the final detach in this trace. The
test-only takeover interleaving in weak.rs also exercises this order.
Concurrent orderings are still handled separately by the weak clients.

### B368. Keep the upgraded payload borrowed through takeover

Both executions of check_interleaving now take the payload reference
before the original locked release. They use that same reference
after dropping the old anchor field and a competing owner. This keeps
the loan alive in the native and Loom fixture for both the stale and
the refreshed count observation. Only test code changes.

### B369. Closed upgrade before physical payload destruction

A post-detach upgrade can still encounter the unconsumed payload
receipt. The projected retain_pair operation must reject the empty
anchor without spending either count or borrowing that receipt.
The checked cycle runs this operation after detachment and before
the payload callback. The callback and the later observer still
see the closed anchor. A negative control confuses closure with
anchor exhaustion. This covers the selected order under exclusive
slot access. It assumes the lock gives the corresponding order.

### B370. Outstanding group loan at each physical debit

The lease projection can borrow a surviving group before every
nonfinal debit in the finite handle loop. It selects the new head
after a swap removal, establishes that this handle still has its
original credit and reads the same group through the loan after
the other handle is released. The guard also checks the public
Lease clone and dereference selectors. This is a group loan. The
separate callback and final_drop proofs cover node loans.

### B371. Address-backed selection across the seven payload cells

The single-slot weak invariant can be lifted to a vector with one
typed receipt state per cell. The executable operation removes the
chosen permission from its map, updates the selected pair and puts
the permission back. Its postcondition preserves every other cell
and its history, including equal addresses in two live zero-sized
slots. The caller must supply the correct exclusive ticket and
may only install into an empty cell. This does not merge the weak
integer history with the distinct AtomicPtr history of box_physical.

### B372. Construct all seven address pairs

The weak index invariant has a constructor. Each iteration allocates
an empty typed cell and a zero-initialized weak word and carries its
creation view into the next iteration. The returned map covers all
seven indices and contains no payload receipts. This exercises the
entire initial representation without a supplied initial history.

### B373. Withdraw two selected payloads in reverse order

The constructed seven-slot representation can now receive two
publications at distinct authorized indices. Two readers reclaim
the values in reverse order. Each reader independently acquires
the matching publisher view. A claim must preserve the neighboring
history even if the two pointers have equal numerical addresses.
The selected indices and the scheduler decisions are inputs. This
trace tests slot isolation and does not establish a FIFO policy.

### B374. Race a pinned zero-sized owner against a thief

Both the Loom and native fixtures keep the oldest aligned zero-sized
payload local while another thread steals a separate movable payload.
The addresses coincide. The stolen value is reinserted before the
older box drops. The native fixture fills all seven slots. The Loom
fixture checks that both mask bits return before inserting again. Its
standard-library drop counter is observational and never participates
in synchronization. The queue and threads use Loom instrumentation.

### B375. Return the actual mask bit after the address exchange

The executable address projection can use the native release_transport
sequence and set_bits weak OR. The destructive take clears the pointer
and moves its typed receipt to the caller before release. The mask
history must advance by exactly one event. The final releaser carries
the take view. The bit and the payload slot are selected by the same
index. Initial mask ownership and the validity of the original claim
are premises. Physical Box reconstruction is still a boundary.

### B376. Execute the selected reservation attempt

The address projection can run the mask selection and native queue
CAS on a supplied current observation. Success advances the dense
mask frontier by exactly one event, grants an index below seven
and clears that bit. Empty and sealed observations leave the mask
alone. A lost CAS supplies no grant and preserves the mask state.
This proof uses only the loss inequality, without treating the
pinned verifier's failure observation as a read of the actual word.

### B377. Recover the original value after a rejected publication

The producer projection can compose reservation, native push_transport,
the weak indexed placement, native release_transport and physical
payload recovery. On a lost mask attempt the caller keeps the value
for retry. On immediate rejection the mask is unchanged. If the FIFO
rejects after placement, the same value returns to the producer
and the mask advances twice back to its original bits. The proof
supplies the publication rejection. It does not infer it from a
concurrent FIFO trace. The control incorrectly accepts that publish.

### B378. Match weak mask orders and transfer branches to the native path

The source guard now checks the exact weak mask emitter and both
atomic argument lists. It checks the shared push and release macro
branches and the bit selector at the selected address slot. All
32 BoxQueue source mutations are rejected locally, including a
wrong bit, reversed expected and replacement words, an ordering
substitution, a dropped OR, a missing release and a false acceptance.
The source guard does not check compiler lowering.

### B379. Derive the rejected publication from the packed FIFO

The previously supplied rejection can be replaced for a concrete
sealed, empty FIFO by an executable Acquire snapshot, the shared
push_word decision and index_attempt. The unchanged word rejects
both affinity policies without issuing a CAS. The mask may still be
open during the interval before a closer sets the mask seal. This
uses a single-entry FIFO history at that cut. The concurrent prefix
that established the seal remains a premise.

### B380. Admit prior open FIFO words and newer closed images

The snapshot decision can handle an arbitrary dense word history
with a closed suffix. A reader whose view reaches that suffix
cannot publish, even if it reads a closed image preceding the latest
drain. The proof requires the suffix predicate and an observed
lower bound or an entirely closed history. It cannot conclude
rejection for an arbitrary reader that may still observe open words.

### B381. Cross the release sequence from removal to the next mask CAS

The typed take view can be recovered from the executable mask OR
and imported by a subsequent successful reservation. Strengthen
the two steps independently. The release stores a message covering
the end of the pointer removal. A successful Acquire CAS imports the
previous mask message, even if its candidate was stale and matched
again. A lost attempt still carries no acquired ticket.

### B382. Reuse a returned bit before destroying the old payload

The two mask steps can be combined with the same selected address
state. Start from an occupied slot and the mask obtained by clearing
the chosen bit. Return the slot, then let a different thread attempt
to reserve the restored mask. A winner must acquire the old removal
and can install a fresh payload before consuming the old receipt.
A loser keeps the replacement and obtains no cell permission. This
is an adjacent release and reservation suffix. The caller supplies
the initial occupancy, mask coherence and exclusive removal grant.

### B383. Race the only available slot under saturation

The native aligned test now starts a producer before detaching the
old box. If it observes full, it must return the exact replacement
box for retry. Its only successful placement can be in the detached
slot. The corresponding Loom test checks the free mask at the retry,
the full queue after replacement, the six unaffected values and the
final mask. The detached box stays alive across the replacement.

### B384. Match the packed decision and FIFO CAS to native arguments

The guard now compares the weak FIFO emitter positions, Acquire
snapshot, selected identifier, affinity flag and expected and next
words in both the decision and atomic adapter. It checks positions
even when two orderings currently have the same value. All 37
BoxQueue source mutations fail their intended token checks locally.

### B385. Return both fields of a weak-capable owner after rollback

The generated queue projection can use the full checked_cycle body
with an inserted transfer before the original owner's fast probe.
The interrupted push transfers the payload and anchor handles
together. Rollback must restore both handles and dispose an empty
queue. The subsequent losing probe, upgrade, locked debit, callback
and observer retirement use the returned handles. A mutation omits
the debit of the returned anchor field. This covers upgrade after
rollback. It does not yet interleave the upgrade with a staged slot.

### B386. Cancel an upgrade while its predecessor remains in a sealed queue

The same cycle can publish the pair and seal the pool before a
guarded upgrade and cancellation. The queue owns the only external
payload and anchor fields throughout both operations. Exclusive
disposal must recover exactly that pair from a single occupied
physical cell. The later rejected push and takeover continue with
those returned fields. The weak observer and the internal payload
credit remain outside the queue.

### B387. Cancellation while an owner is staged or sealed

The native test cancels an upgrade on a separate thread with the
only external owner in a closed queue. A later upgrade must survive
queue disposal. Both affinity policies are exercised. The Loom
test cancels a temporary owner before rollback and now races the
next observer against the actual rejected publication, removal
and destructor. A reentrant destructor must see a closed anchor.

### B388. Clone a surviving Weak while the payload is already gone

The projected cycle can retain a second observer after the last
active owner and payload have disappeared. Start with a stale count
of two against a single physical anchor credit. The quiet retry
must obtain a new anchor credit. Hold its loan across the original
observer's release, reject a later upgrade from the copied observer,
and return the physical slot through that copy. This exercises
anchor reclamation without a payload permission in the final suffix.

### B389. Drain arbitrary finite observer histories after payload retirement

The counted-handle loop can start from the surviving allocation
instead of always creating a fresh one. It accepts the last copied
observer and its actual anchor permission from the checked cycle.
An arbitrary finite sequence of clone attempts and selected drops
then runs on that same allocation, including stale observations and
swap removal. The slot remains closed until the last anchor callback
takes it apart. The loop spends at most twice the trace length in
visits, assuming the same quiet retry suffix and eventual disposal
of surplus handles. The slab and queued cycles reuse this proof.

### B390. Closed-anchor copies after unwind and during a racing debit

The native unwind test exercises finite clone and swap-remove
histories on the surviving weak anchor. Both the 16-step Miri
sample and 256-step normal trace include head, tail and interior
removals. Every attempted upgrade must fail. The Loom fixture races
one closed-observer debit against a clone, then drops its predecessor
and checks the remaining observer on both sides of the join.

### B391. Exact attempt count after interference stops

The projected retry loop can report the exact number of calls to
clone_observed. A representable, nonzero stale candidate takes two
calls and all other cases take one. The second call need not issue
a CAS if the observed count is exhausted. A normal exclusive load
takes one call, while the surviving observer takeover takes two.
These bounds count decision attempts in the quiet suffix. They are
not a wait-free bound under interference.

### B392. Count clone attempts and physical debits in a finite suffix

Charge each clone_observed call and every physical release one
unit. A clone contributes at most two units and one additional
handle. Releasing a nonfinal handle spends one unit and removes
one handle. The invariant bounds spent units plus remaining handles
by three per input command plus the initial credit. The slab group
and closed anchor callbacks can therefore use the same 3n + 1 bound
through the final release. The unit excludes user callbacks and
allocator work. An overcharging mutation tests the bound.

### B393. Preserve a slab group's logical release right during retry

The quiet suffix of Node::release can consume an arbitrary positive
initial observation. A lost comparison returns both the current
count and the same group ticket. Replay the native refresh_word
branch, then use that ticket on the next attempt. Only the successful
debit can remove the logical right. Both admission retirement and
scoped cancellation call this wrapper. The control retries the stale
word. Fair scheduling and eventual absence of interfering writers
remain premises.

### B394. Admit one logical group after a stale retain observation

With admission open, a positive unsaturated observation and a
positive unsaturated count, a losing retain must leave the ledger
untouched. The native refresh branch uses the winner on the next
attempt. The executable helper returns one non-admission group
and preserves the key and the original admission. The scoped
client uses it for both attempted claims. A control substitutes
the old candidate for the winning count. Overflow remains outside
this successful-retain theorem.

### B395. Interpret the weak address result

The [weak address client](../crates/verus-memory/irc11/box_address.rs)
keeps a PCell for pointer provenance and an integer RMW for visibility.
Its release and reservation controls rejected both weaker mask orderings
in [job 160965834603](https://github.com/mkusaka/ritsu/actions/runs/52058362211/job/160965834603).
The pair is updated under an exclusive grant. A native pointer swap
implements both parts at once. Equivalence of that implementation to
the pair and the routing of all actual thread grants remain obligations.
The executable model never converts a numerical address back to a
pointer to justify reclamation.

### B396. Read a slab count through the retained physical node

The failure projection can execute a Relaxed load through the real
physical node share and the logical count permission. A mismatch
keeps the group ticket and supplies the observed count to the
native retry macro. A matching image can still be stale, so the
client attempts the actual group debit and checks both outcomes.
A lost CAS keeps the ticket. The pinned wrapper does not establish
the actual failure value. This client uses a separate read for the
mismatch cut and does not add that read to production.

### B397. Retain the physical node while refreshing a logical claim

The same read projection can handle increments for positive,
unsaturated candidates. The caller transfers a spare node credit
from a failed admission attempt. A mismatching observation returns
that same credit without admitting a group. A matching observation
still requires the native logical CAS. Only success inserts the
fresh identity and the node count continues to cover all admitted
groups. The observer is not treated as proof of a successful CAS.

### B398. Connect weak physical acquisition to logical retry

The acquire client can pass its returned physical credit straight
to the logical retry. There is no second physical clone. Rejection
preserves both states, a pending attempt returns the unmatched
credit, and success issues a fresh group under the same node owner.
The retry candidate is supplied explicitly because the failed-CAS
wrapper does not expose a justified observed count. A candidate
that matches a later read must still win the logical CAS.

### B399. Bound the read-only retry suffix for a live group

A fixed dense node history with a positive current count can be
sampled through the native Relaxed read order. Every mismatching
read advances the observed timestamp, so the number of mismatches
is bounded by the remaining history span after the first image.
The returned image may be stale. This is a bound on the read-only
projection and does not imply that the following CAS wins.

### B400. Pass a bounded read suffix to a real node debit

The physical share keeps the counter accessible. The group ticket
shows that the live count and every observed candidate are positive.
The client now passes the matching candidate to the actual weak
decrement. A CAS loss returns that exact ticket and cannot alter the
ledger. A win removes its identity once and elects removal only at
zero. An overcount mutation must violate the read bound. This is
conditional progress through one CAS, with no fairness claim about
a subsequent retry.

### B401. Reclaim an unmatched physical node on interrupted admission

A projected unwind can return the provisional Strong share when
logical admission has not succeeded. This debit uses the real
weak release adapter. The original arena credit keeps the node live
and the logical ledger remains unchanged. A successful admission
must return both rights. Ordinary native contention keeps retrying.
The interruption is an explicit branch in this client, not a new
cancellation feature or a proof of Rust's unwinder.

### B402. Cancel after a logical ticket was issued

The interruption client can now take one cancellation step even
after both credits were acquired. A failed logical debit must return
both rights for retry. A winner removes only the inserted group and
then releases the spare physical node credit. The original admission
remains live, so this cancellation cannot elect entry recycling.
A completed cancellation restores both counts and the exact original
logical membership. This suffix assumes no intervening retirement.

### B403. Spend the sole admission and recover the node payload

Under exclusive retirement with no remaining leases, the last
admission is the only logical group and the arena is the only
physical owner. The bounded read and debit either return the exact
live rights for retry or elect the supplied key. In the latter case
the physical Strong release must invoke its callback and return the
original payload. The caller supplies the removed node's physical
share. This helper does not implement the free-list unlink.

### B404. Carry one node from allocation to destruction or retry

The single-node client now starts at the actual weak initialization,
attempts one acquisition and cancellation, and tries to retire the
admission. A completed path recovers exactly the supplied payload.
A suspended path exposes the allocation, both ledgers, the executing
view and either one or two matching pairs of rights. Hiding the
second pair after a failed cancellation violates this contract.
The client uses a supplied key and assumes exclusive arena removal.
It does not model free-list interaction or retry fairness.

### B405. Route the sole debit through the removal branch

The weak client now executes the production retirement flag update.
On a winning admission debit the shared removal macro must take the
exact elected key, and only the resulting detached entry can be
destroyed. The projection supplies the single known entry in place of
the arena operation. The actual generation lookup and free links are
checked in the separate arena client.

### B406. Discharge all queued shares during exclusive destruction

It is feasible to join the SC pointer-swap result to the projected
Strong debit without a pointer or CAS oracle. Use the physical cell
map, including holes, to count outstanding shares. For one allocation
with an additional external owner the verifier can discharge every
occupied cell and then the owner. This scope assumes the destructor
has exclusive access and that all occupied slots refer to that
allocation. The native allocator, compiler and destructor unwinding
remain outside the claim.

### B407. Derive the physical cell count at each offer

An offer clones the external owner and passes that exact handle to
the queue. Success adds one physical cell and one Strong share.
Failure on a closed or full queue returns the handle and spends the
new share. The projection maintains a per-cell pointer and fractional
ownership invariant over all seven cells, so the disposal premise
can be derived without a supplied count.

### B408. Run an arbitrary burst through physical owner destruction

The SC client now starts from an empty queue and one allocation,
applies a finite vector of movable or pinned offers, and destroys
the queue before the final owner. It bounds the number of accepted
offers by seven and recovers the original payload. No free-mask,
cell map or admission witness is supplied. Negative controls omit
one occupied-cell debit or the rejected offer debit. This is one
serialized producer and exclusive drop, not concurrent FIFO service.

### B409. Release counted payloads after the winning physical exchange

Owner pops and either thief selection can transfer the box receipt
from the real SC cell. Consuming that receipt yields the exact handle
previously associated with the id. A winner spends one Strong share
and the root remains live. An empty or blocked claim preserves every
share. The projection invokes the raw consumption helper directly
after the non-null exchange, without a user callback.

### B410. Compose reuse and disposal for a finite operation history

The burst client now accepts interleaved offers, owner pops, newest
steals and oldest steals. Its returned count is the number of
outstanding accepted handles just before destruction. A claimed
cell may be reused, and the proof uses its current receipt rather
than the identity of an earlier occupant. The schedule is chosen
by the caller and each operation runs under exclusive permissions.
The proof therefore covers arbitrary serial orders, without claiming
linearization of simultaneous physical exchanges.

### B411. Exercise physical counts against all pin layouts

The native test `counted_cell_bursts_recover_every_share` uses the
same Strong allocation across 128 affinity masks. It checks counts
before and after full rejection, alternating thief policies, owner
recycling, closed rejection and exclusive destruction. One borrow
spans the whole sweep and the final destructor must run exactly
once. Run with `cargo test -p verus-memory --test box_queue` or the
equivalent Miri command.

### B412. Preserve every queued owner through repeated closure

The finite counted history now includes shutdown. The first close
wins once, later closes preserve every cell credit, and no offer
after closure can succeed. A rejected clone still requires its
release. All five queue debit mutations use one checker with a
distinct verifier function and assertion for each missing debit.

### B413. Bound sealed owner service by the exact remaining credits

The counted burst can now close and drain before exclusive drop.
The packed FIFO length agrees with the physical credit count after
each history step. Every required owner pop after closure succeeds
even with pinned entries and returns one share. The loop therefore
takes exactly the outstanding count, at most seven service steps.
This conditional bound requires owner service and the absence of
in-flight reservations.

### B414. Check both termination paths for every affinity mask

The native sweep now exercises direct destruction and sealed FIFO
drain at each layout. A second close must lose, both thief policies
must be blocked, and the drain branch spends one credit per remaining
item before an empty pop. The root continues to own the only payload.

### B415. Resume cancellation from either exact set of node credits

The weak verifier can check a bounded step using the actual count
permissions and a preserved caller view. It cannot ensure the next
CAS wins. A failed attempt must retain the same physical allocation
and stage. A successful cancellation spends both rights of the
extra group before the sole admission can release the node. This
continues B404's interrupted states without a replacement owner.

### B416. Account for every bounded service attempt

Service now accepts a finite attempt budget. Every step is either
a lost debit or spends exactly one of at most two remaining pairs.
On exhaustion the client returns the exact allocation receipt,
remaining rights and a view containing the initial view. Two wins
suffice for destruction from either suspended stage. This bound
counts wins and failures separately and does not assume scheduling
fairness or identify a failed CAS value.

### B417. Race a counted thief against sealed owner disposal

The Loom client races both steal policies against close with a pinned
head and two movable shares. After joining, it checks the exact number
of physical owners, drops the closed queue with remaining entries,
then spends the root while a loan from the detached pin remains live.
Only dropping that pin may run the payload destructor.

### B418. Stage a counted publication as shutdown wins

The SC adapter can select the split publication schedule using
actual FIFO and mask snapshots. With an open queue and room, it
clones the root, appends a provisional cell, and uses the existing
close-before-publication path. The returned private handle must
be debited separately. Destruction still receives the exact prior
occupants, including any pinned handles. The alternative is direct
exclusive drop. This models a particular overlap, not an arbitrary
race inside pointer exchange.

### B419. Derive replacement admission in the close interval

The weak verifier can start the address client from empty cells
instead of assuming an occupied slot and matching mask. During
the interval after FIFO closure but before the closer seals the
mask, an attempted publication must roll back. A second producer
can reserve its returned credit and exchange a new box before
the old one is consumed. The second publication must then roll
back as well. The test scope starts from a closed FIFO image and
an unsealed all-free mask. It does not derive the closure event.

### B420. Force a last-slot race during a delayed mask seal

The Loom test fills six pinned cells and pauses the closer after
FIFO closure. While the seventh publisher returns its staged box,
another producer either finds no room or reuses the sole slot and
rolls back. Both must recover their own box address. A helper seals
the mask and the six pinned entries must still drain in order.

### B421. Derive the first closed FIFO image by RMW

The weak client now reads a fresh open FIFO, applies the production
seal to its empty bytes and attempts the actual word CAS. A winner
must establish both the first closed timestamp and that timestamp
in the closer's view. A CAS miss leaves the word history untouched.
This is the empty case, so packing only the high byte is sufficient.

### B422. Carry the actual close timestamp to the next publisher

The dual rollback client now starts from an open empty queue.
The closer attempts the seal, reserves the slot and reaches the
first rejection with a view that contains its own close. The
released mask bit and the next producer's Acquire reservation
carry that observation across reuse. The successor can reject
its attempted publication even though the history still contains
an open word. Failed acquisition and failed closure return both
untouched values. This projects the interval before the final
mask seal using exclusive cell permissions.

### B423. Finish the delayed mask seal on every winning close

Both failed reservation cuts and successful dual rollback now
lead to the actual mask OR for a won close. Once the free bits
are restored, the closer's Relaxed load must observe all eight
bits set and the production selector cannot grant another slot.
This assertion concerns the closer's own view, not immediate
visibility to every thread.

### B424. Bind both closure steps to their source adapters

The queue checker now pins the native close sequence, seal byte,
weak CAS argument order, mask update, read and reservation decision.
Eight further mutations fail the token comparison. This protects
the projection against edited source sites. It is not a compiler
or correspondence proof.

### B425. Exclude stale grants after the final mask seal

A second producer now performs a native Relaxed read, without
assuming its image equals the latest mask. The reservation helper
takes the observed candidate and the actual history frontier
separately. An old free candidate may lead to a failed CAS, but
any successful RMW would have to consume the sealed word and so
cannot grant a slot. This proves one probe leaves the sealed
history unchanged. No property of the reported failure value or
eventual observation is required.

### B426. Pack the full FIFO before attempting the close

The adapter can use vstd little-endian conversions around the
actual seal step. The bit-vector argument shows that only the
closure bit is set. All seven low bytes, including pins and stale
unused lanes, are preserved and repeated closure is idempotent.
This replaces the empty-only encoding in B421. The new guards
bind the projected conversion and call sites. Equivalence to
the native byte intrinsics remains part of the vstd boundary.

### B427. Distinguish repeated close, a winning close and CAS loss

The weak close step now starts from a dense history of valid queue
headers in which a closed observation implies the latest word is
also closed. A previously closed read is a no-op. An open candidate
must win the actual RMW to set the closure bit and establish its
timestamp. A failed CAS leaves the history intact and signals a
retry. The cold-start client discharges those input conditions from
initialization. For arbitrary histories no reopening remains a
caller invariant.

### B428. Rule out a second winner at a known closed frontier

A closer whose view already reaches the closed frontier must
return the no-op result. The initial read cannot select an older
open word and the idempotent byte seal skips the CAS. A negative
control changes this no-op into a second reported win.

### B429. Preserve outstanding reservations at the mask seal

The final mask OR and the stale-probe exclusion now cover every
low-bit layout, including no free slots and repeated closure.
The OR preserves every occupied and free bit while setting the
high bit. An observer may read an older open value, but its CAS
still cannot install an open mask at a sealed frontier.

### B430. Release an outstanding cell after the mask is sealed

The same client can finish sealing while a failed publication still
owns its cell. A competing probe receives no credit before the
owner extracts the pointer. Returning the low bit after extraction
restores all seven free cells without removing the high bit. A
second probe is also denied. The old pointer is consumed only
after both probes and the replacement stays with its caller.

### B432. Use a won close as the input for a second close

The adapter preserves the valid-header invariant across the
successful FIFO RMW, including older images and the appended
word. A second call on the same view must report an already
closed queue and preserve the original closure timestamp before
reservation and rollback. The argument uses the pinned verifier's
history insertion and timestamp monotonicity lemmas.

### B433. Admit the first live FIFO ticket before closure

The same weak FIFO can begin open, observe its initial word and
attempt the actual first publication using either affinity. On
success the two-image history is valid input to the close proof.
The production push calculation retains the selected slot under
the affinity bit. A CAS loss keeps the original empty history.
No physical grant follows from setting the FIFO word alone.

### B434. Route a closed FIFO ticket to the original slot

The owner that observes the closed, nonempty word must pop the
original slot even for a pinned ticket. The native pop calculation
clears the lane and preserves closure. A successful CAS leaves a
sealed empty word. A loss changes neither FIFO history nor slot
ownership. The required lower bound on the reader's view is the
one produced by a winning close.

### B435. Preserve a ticket through FIFO and mask closure

The successful publication, close, mask seal and owner pop can
run against the same permissions. The timestamp from closing the
FIFO survives the intervening mask operations. Only a winning
withdrawal returns the selected slot. Losses return distinct retry
points with the precise FIFO and mask frontier for each one.

### B436. Spend the withdrawal on a typed physical receipt

The owner consumes the index returned by the real FIFO claim to
exchange the pointer, return the slot bit and recover exactly the
recorded payload. The resulting free mask remains sealed. At any
retry point the caller retains the entire unchanged array of
physical permissions, including the still-live box receipt.

### B437. Start from allocation and return the actual suspended state

The one-payload weak client now creates every cell and both words
before reserving the slot. On a full successful path it recovers
the same value, an empty cell and a sealed all-free mask. A lost
initial reservation returns the untouched input. A later CAS loss
returns a typed suspended state containing the physical receipt,
the two words and their permissions, the view and the retry
position. All other cells remain empty. There is one caller in
this schedule and no claim of progress after a lost attempt.

### B438. Keep enough history to enter the recorded retry stage

All three stage predicates now cover the permissions needed by
the next call. A close loss keeps the valid header history. A
withdrawal loss preserves a view reaching the closed FIFO word.
The same routing function accepts any of the three stages and
cannot return an earlier stage on failure. This avoids publishing
or closing twice when a caller retries withdrawal.

### B439. Re-enter delivery with the exact original physical receipt

The resumed operation borrows the same mask and FIFO permissions
and uses the slot id retained on suspension. Another failure must
return the same cell array and identical typed receipts, with
the same word locations and no regression in retry stage. The
function accepts no replacement payload, pointer or mask image.

### B440. Bound effective retries without assuming a CAS winner

The bounded client counts calls that actually advance the retry
stage, including final delivery. At most three calls can advance
a single delivery. Unchanged retries spend the supplied budget
and can occur arbitrarily often. On exhaustion the same physical
receipt, cells and atomic locations remain available for the next
budget. The client does not promise a bound on total retries.

### B441. Reject hidden withdrawal and spurious progress

Two controls now target the distinction between a changed FIFO
and an unchanged retry. Suppressing a real claim must violate the
preserved-history contract. Counting an unchanged retry as progress
must violate the remaining-stage bound.

### B442. Race publication against two real closers

The Loom test shares one queue between its publisher and a
competing closer. Either affinity must produce one winning close
and one original box, returned on rejection or removed by the
owner pop. No repeated close can win and all seven credits must
be present under the closing bit after both threads finish.

### B443. Bind publication, withdrawal and retry to their move sites

The queue checker now mutates eight more source cuts. These cover
the actual slot and affinity passed to publication, both word CAS
arguments, the selected withdrawal index and physical receipt,
and the stage used on entry and retry. The report derives its
mutation count directly from the tested table.

### B444. Export the release message consumed by a winning close

The publishing RMW now records a message covering the sender's
view before its snapshot. A winning close imports the preceding
FIFO message even when an older observation led to its CAS.
The proof uses the actual AcqRel operation, without joining
the two threads' views by hand.

### B445. Split sender and owner views in the delivery client

Placement and publication now run with the sender's weak view.
Closure, mask sealing, withdrawal and physical consumption use a
second supplied view. A close immediately following publication
must import the sender's pre-publication view through the FIFO
message. A suspension returns both thread permissions separately.
The calls are serialized cuts with separate views, not simultaneous
borrows of the same physical permission.

### B446. Carry placement visibility through suspended delivery

The successful pointer exchange identifies the exact message at the selected
cell's last timestamp. A failed ticket publication preserves the sender's
view. After publication the FIFO history carries that message across failed
close attempts. After close the worker retains it through sealing and failed
withdrawals. The withdrawal entry assertion applies to both initial and resumed
delivery. This single-box client owns both tokens during suspension and does
not model arbitrary third-party writes between retries.

### B447. Export placement visibility at physical retirement

The withdrawal CAS preserves the reader view on both outcomes. The exact
message that entered through the FIFO is present when the worker removes the
pointer. Its final view and the released free bit both contain that message.
The guarded call in the index-attempt macro still runs the original CAS. Only
the success-view proof is inserted between the call and the returned result.

### B448. Stale publication after a competing close

A sender can observe either timestamp in the two-entry empty-to-closed
history. Observing the close rejects directly. A stale empty observation
takes the actual packed push and CAS path. It can only report a retry,
with unchanged FIFO permission. No freshness or value correspondence is
inferred from a failed CAS. The client does not treat a stale failure as
authorization to reclaim the private box.

### B449. Close between placement and publication

A competing worker now takes a suspended publisher's initially empty
FIFO through close and mask seal. It returns all physical receipts,
the cell array and the publisher's view unchanged. A failed close
preserves the normal publication retry. A successful close retains
the old empty entry needed for the stale sender proof. The two
permissions are borrowed in sequence at this cut.

### B450. Recover the unpublished allocation after a racing close

The sender reuses the same suspended physical receipt. A stale CAS
loss returns the unchanged cells and words for retry. A confirmed
rejection removes the original pointer, restores the sealed all-free
mask and extracts exactly the supplied value. All seven receipts are
then empty. A view already reaching the close cannot take the retry
branch. Eventual observation of that timestamp remains conditional.

### B451. Guard the competing close and rollback argument flow

Seven additional source mutations redirect the sender's stale publication
and CAS, alter the closing FIFO or view, or substitute rollback arguments
and receipts. The checker binds these call sites to the previously checked
atomic, packed-word and extraction bodies.

### B452. Feed the losing CAS result directly to the next push

After a stale snapshot, the production refresh macro discards the
candidate response and forwards the returned word. When it matches
the single competing close, another packed push rejects without
another load or CAS. This resolves rollback even when the initial
snapshot was stale. Other unequal values remain possible in the
pinned verifier contract. Those outcomes retain the physical loan
and do not grant a release. Three source mutations guard the refresh
and second step.

### B453. Exercise the native losing CAS under Loom

A packed step pauses after the actual FIFO load and joins a competing
closer before the CAS. Both affinity modes must run exactly two steps,
with the sealed word supplied to the second. The staged box is never
visible through pop. Physical rollback must preserve its address and
restore all seven credits under the closed bit. This tests one forced
interleaving at the failed-CAS contract boundary.

### B454. Recover both public sender allocations across close

A native test starts two publishers and a closer with six pinned entries
and a single remaining credit. One publisher can also request affinity.
After close the oldest thief must be refused. The owner recovers the
accepted identities in order.
Both senders' allocations survive queue destruction whether rejected or
detached, and all eight destructors run exactly once. This test uses the
public interface and is suitable for the existing BoxQueue Miri target.

### B455. Feasibility of repeated live weak handoff

The native owner projection already checks the slot under its permission,
the two retains, the shared debit probe, its guarded fallback and the final
field release. These cuts can establish that a succession of upgraded
handles preserves both physical allocation identities while each successor
borrows across its predecessor's retirement. This needs no extra assumption
about a stale probe. The SC permission serializes the counter cuts and the
slot permission stands for lock ownership. Arbitrary lock scheduling,
unwinding and the native allocator remain outside this claim.

### B456. Carry a live observer and one owner through repeated upgrades

The generated owner client now runs an arbitrary finite sequence before
its final close. Every step uses the observed slot, upgrades into both
allocations and borrows the new payload during its predecessor's physical
debit and anchor release. The input supplies an arbitrary count observation
to select the fast or locked path. The surviving pair must restore both
counts to two, keep the original slot credit and preserve each allocation's
resource and deallocator. The caller then performs the existing final close,
denied upgrade and observer drain.

### B457. Run live succession through the public weak API

The native and Loom storage targets share two upgrades. The successor
retains a borrow through its predecessor's cross-thread retirement. The
next two physical releases then race. Both relaxed payload writes must be
visible in the unique destructor. The original observer cannot revive the
allocation after the join.

### B458. Reject a leaked predecessor anchor

A focused owner mutation skips the physical predecessor anchor release
while retaining the successful payload debit. The loop must fail its
two-root invariant. Existing postcondition controls still require their
own diagnostic category.

### B459. Feasibility of repeated physical ownership transfer

The weak Strong verifier already executes a measured retention, a
permissioned release and an acquire mailbox handoff. Their contracts
can be composed for alternating owner threads. The useful target is
a loop in which a successful retain transfers a real share, its loan
survives the previous physical debit, and the final owner imports all
predecessor release views. A failed retain must leave its current
share intact. The mailbox models the handoff and the weak CAS
wrapper does not establish eventual acquisition. This is a physical
Strong claim, separate from the SC two-allocation Weak protocol.

### B460. Rotate a physical credit after a measured retain

The rotating cut accepts a sole live owner and two thread views. A failed
retain returns the same share and leaves the other view untouched. On
success the mailbox transfers the new physical share. A borrow via that
share survives the predecessor's debit. The two views exchange roles and
the counter records the exact pre-release view. Both exits preserve the
typed allocation and deallocator.

### B461. Transfer back and forth, then import every predecessor

A bounded loop now alternates the two executing views on each successful
transfer. A separate sequence records the physical release views in order,
including repeated entries. The remaining owner calls the measured retirement
path and returns the original payload. Its final view must contain every
recorded departure and, after any success, the original peer view. The budget
bounds attempts and does not require a successful transfer.

### B462. Distinguish the receiver from the retiring owner

A weak control substitutes the receiver's view for the physical debit
view in the recorded sequence. The new sequence entry must match the
predecessor's departure. The control requires a verifier assertion
failure at that equality.

### B463. Count handoffs against the actual modification order

The nonfinal physical decrement increments its timestamp once. Measured
retention advances it exactly on a grant. Before the retiring suffix the
physical timestamp must therefore advance by exactly twice the departure
sequence length, at most twice the supplied budget. This checks the
accounting against counter history. It does not bound wall-clock time,
failed loads or mailbox scheduling.

### B464. Expose the successful retain timestamp

The projected weak retain now exports the timestamp bound from the
successful RMW. The measured caller also bounds failed refreshes by
the distance from its input view to the current counter frontier
whenever that timestamp exists. The bound counts the retry observations
in the verified read loop, not failed CAS values supplied by the pinned
wrapper.

### B465. At most one stale refresh per isolated handoff

In the alternating two-owner schedule the next holder sees at least
the timestamp of its own retain. Only the predecessor release can
intervene after the mailbox handoff. The view is at most one counter
modification behind, including after an unsuccessful retain that leaves
the counter untouched. This limits the measured stale-read loop to one
failed refresh per call. Additional writers invalidate that distance
bound and remain outside this client.

### B466. Account for freshness recovered by a failed attempt

A retain attempt that did not mint a share cannot discard the timestamp
advanced by its read loop. When at most one step behind, a failed
refresh therefore consumes that lag. The final measured retirement
inherits the same bound. These are observation counts, not elapsed
time or a guarantee that an adversarial CAS must succeed.

### B467. Charge all stale observations to completed transfers

The alternating schedule now counts refresh failures through the retiring
suffix. Each successful handoff can introduce at most one unit of lag.
Any stale refresh consumes that lag even if the retain fails. An arbitrary
number of unsuccessful offers cannot increase the total bound beyond the
number of successful physical transfers. The check starts with the
creator at the allocation's current timestamp.

### B468. Reject phantom refreshes

The weak control charges a further stale refresh on every offer,
including offers made with an up-to-date view. It must violate the
loop invariant that accounts for actual refreshes and outstanding lag
using only the number of completed handoffs.

### B469. Keep the old weak-capable pair queued while upgrading

The queue projection can reuse the live handoff loop because its sealed
owner proof preserves an arbitrary typed payload and its rights. Each
predecessor pair now enters the physical queue before the next upgrade.
The successor borrows across exclusive queue disposal, an optional
publication rollback and the old pair's two physical debits. Both
affinities are inputs. The queue and count permissions describe serial
ownership cuts. They do not certify the native mutex implementation.

### B470. Exercise repeated queued handoff through the public API

The native weak-owner test holds a borrowed successor while another
thread either destroys a sealed queue or pops and has its reoffer
rejected. Across eight alternating-affinity transfers the payload
address remains stable, and no predecessor may run its destructor.
The final callback sees a closed anchor and runs exactly once.
The public rejection here may occur before reservation. The internal
post-placement rollback remains a separate proof and Loom case.

### B471. Detect a forgotten queued payload credit

The queue projection now removes the predecessor debit in a negative
control. With only the anchor debit pending, the payload count should
already be two. Retaining the third credit must fail that assertion.
This complements the separate check for a forgotten anchor release.

### B472. Feasibility of checking the Arena API

The storage proofs already execute allocation, retirement and lookup from
shared bodies. A generated SC root can now check that the public methods
thread the same arena identity, index, generation, free head, value and
length through those calls. The verifier can reason about an allocation
when either a reusable slot exists or the slot vector has room. Native
allocation failure and the iterator implementation of values remain
separate. Hook the projection into the existing owner check so full CI
and dependency tracing exercise it.

### B473. Project Arena's public lookup and bookkeeping bodies

The owner CI script now checks insert, remove, index, get, len and
is_empty from storage.rs. The generated client lowers Option propagation
and calls the checked slot adapters. A set-cardinality proof bounds len
by the slot array and requires room only when the free chain is empty.
The returned key must name the inserted value. Retirement expires the
key and decreases len. Invalid removal leaves the entire arena intact.
Mutations redirect the arena identity, foreign key comparison and getter,
or preserve a stale live length. Native allocation and values iteration
are outside this projection.

### B474. Carry the issued identity into native Arena construction

Construction uses the checked claim loop on one SC counter permission
with arbitrary intervening issuances. The resulting struct must be
empty and have the identity immediately preceding the new counter.
Exhaustion maps the production expect panic to a separate None exit.
A mutation installs a nonexistent free slot in the empty constructor.

### B475. Reuse an index through the projected public interface

A client inserts an initial value, attempts removal with matching
index and generation from a foreign arena, and removes the real value.
It then reuses that free slot. The old key must fail through the public
getter and the replacement must be present under a newer generation.
The client returns both the first payload and the replacement key.

### B476. Bind the mutable borrow to exactly one live key

The projected get_mut uses vstd's mutable Vec indexing contract and the
native option borrow. On success the final referent replaces only the
selected payload. The generation, free head, next link, arena identity,
length and all other slots must remain identical. A stale lookup returns
no mutable reference and cannot change the arena. The checker redirects
a successful access to slot zero as a negative control.

### B477. Exercise mutable references through all six-slot shapes

The public Arena regression covers 64 occupancy patterns, matching
foreign indices and generations, free-list reuse and stale writes.
After every mutation all live keys and the ordered values iterator
must agree with the independent array, including all-empty recovery.

### B478. Feasibility of the occupied-cell iterator

The pinned vstd specifies slice iteration, FilterMap and collection into
a Vec. A projection can insert only the closure contract and consume the
production iterator in a proof-only collector. Collection supplies
production evidence for every returned element. Checking count alone
would not provide it. This can relate outputs to the physical slot order
and exclude holes. It does not prove that a caller must exhaust the
iterator or that cancellation callbacks return.

### B479. Check the occupied iterator against the native filter

The generated Arena client collects the public values expression using
the original mapping body and an explicit closure contract. Every
returned value must come from an occupied input cell, the result is no
longer than the underlying vector, and a discarded position must be
empty. Equal payloads may appear at different positions.

### B480. Match iterator output to each occupied slot in order

For an exhaustively collected values iterator, each occupied cell's
output position is the count of earlier occupied cells. The generated
proof reasons over the filter's actual keep decisions and the consumed
iterator's production flags. This checks each output position even when payloads compare equal.
It does not prove native reference-address identity. The final length equals the occupied count across all slots.

### B481. Connect the external length and the iterator

An induction over the occupied prefix equates its length with the live
set cardinality. For a consistent arena the exhausted iterator must
therefore produce exactly the public length. A mutation replaces the
mapping closure by unconditional rejection.

### B482. Preserve the free chain and all expired keys across mutation

A caller now spends the projected mutable reference on a payload swap.
It must recover the exact old payload or, for an invalid key, retain the
untouched input. The occupied set, free list and every earlier expiration
survive a successful mutation. This closes the invariant needed before
the next arena operation after an arbitrary write.

### B483. Compose construction, reuse, mutation, iteration and removal

A paired client issues two distinct arena identities from one counter
with independent interference traces. It recycles slot zero, refuses a
foreign write, moves a payload through the live mutable getter, rejects
the expired original key, enumerates the replacement and empties both
arenas. All three arbitrary inputs return in their original order. If
issuance exhausts the counter, the explicit proof exit retains the
untouched inputs before any insertion.

### B484. Feasibility of connecting slab retirement to public storage

The existing slab group proof already verifies claim and release CAS,
including the last release right. It currently retires a raw slot with
the retirement flag held outside the vector. The generated Arena client
can store that flag alongside an arbitrary payload, set it through the
public mutable getter, then pass the actual final key to public removal.
The proof can check both release orders. Mutex exclusion remains the
borrow premise and the physical node allocation is still covered by the
separate owner projection.

### B485. Store the retirement flag in the checked slot

The generated client now sets the resident retirement flag through
get_mut and calls the shared retire_once body. Repeated retirement
cannot reopen admission. The checked group removal branch consumes
the actual final-release identity at count zero. It removes the
retired resident through the public Arena method and expires the key.

### B486. Route either group-release order through the public Arena

An arbitrary consistent arena receives one resident. The first group
acquires through the checked lookup and can run the existing finite
lease-copy trace. The admission may retire before or after the last
lease. Repeated retire and new claim are refused, while enumeration
still counts the closed resident before its pending removal. The
returned zero-count key removes the original payload and restores the
earlier live set. A final public lookup must reject the old key.

### B487. Reject reopening a resident pending removal

The owner CI projection mutates the claim guard after logical retirement
but before the final removal right reaches the arena. Letting a physical
presence alone grant access must violate the explicit denial assertion.

### B488. Preserve earlier generations through an entire group lifecycle

The public lifecycle now exports the actual retired key and resulting
free-chain witness. Every prior expiration survives insertion, both
retirement-flag writes, delayed final release and removal. A reusable
retired generation must return to the free head. This is the invariant
needed to connect successive generations instead of treating every
admission as a new slab.

### B489. Carry retired keys through repeated slab reuse

A finite work vector supplies both release orders and optional lease
clone histories. The same payload is reinserted into the same arena
until the vector empties or storage cannot grow. All previously
retired keys remain expired and pairwise distinct. Every reusable
predecessor gives the next admission the same index and a strictly
higher generation. Counter permissions are reissued by the existing
group initializer for each new admission.

### B490. Check public stale-key rejection across slab generations

The native storage test keeps one unrelated resident alive while
alternating early retirement and admission-last release. Each round
rejects acquisition, scoped lookup and retirement for every earlier
key. Two independent groups and a cloned remote lease exercise both
physical and logical counts. Every drained resident must drop once.
Miri runs eight generations and the ordinary suite runs 32.

### B491. Feasibility of attaching the real node credit

The projected public Arena can store a Counted node with the logical
PAtomicUsize and payload in the same allocation. Its identity can be
predicted from the free head, then checked against the actual public
insert result. An independent group can retain the node before
retirement and borrow through removal, slot debit and stale lookup.
The existing owner projection checks the final physical allocation
release. A single held Arena borrow stands for exclusive mutex access.
Native mutex poisoning, Box conversion and callback unwinding are
outside this projection.

### B492. Hold the actual counted node across public removal

A generated client predicts the public key from the free head or
append position and checks the identity returned after inserting the
physical counter and payload. It acquires an independent counted owner,
closes the resident in place, and spends both logical group debits.
The slot's physical release must leave exactly one share. Its borrowed
payload survives removal and stale lookup, and the last owner consumes
the allocation. The counter and payload travel together throughout.

### B493. Reject a detached node whose slot debit was skipped

An independent control omits the physical release while retaining
logical retirement and successful removal. It must fail at the
one-share assertion before the active claim's final release. Thus
a stale lookup alone is insufficient to discharge this obligation.

### B494. Inspect the complete generated Arena projection

Run `python3 crates/verus-memory/check-owner.py --show arena` to inspect
the exact combined root used for the positive check. The owner CI command
runs that root and its source mutations. The output includes absolute
paths to the repository proof files and is intended for local review.

### B495. Reverse the physical release order

When the claim finishes before retirement, both its logical credit and
its physical node share must be spent. The surviving resident carries
the final counter permission through closure, removal and allocation
teardown. Only the identity of the counter crosses the mutable Arena
borrow as ghost state. A second mutation skips this first claim debit.

### B496. Reuse the generation induction with counted payloads

The public history client now runs over plain entries and over actual
counted node owners. Each step selects either release order and its own
finite clone history. Prior keys remain expired across all subsequent
allocations, including exhaustion of a slot generation. The proof still
takes exclusive access to the table and assumes successful allocation.

### B497. Retain the node and key through lease clone histories

The counted client now transports the generational key, physical node
owner and logical ticket in one receipt. Scoped access uses that receipt
directly. An escaping claim runs the checked Strong constructor, indexed
clone attempts, releases and final recovery through `owner_history.rs`.
All handles in one lease group consume exactly one node share together.
Admission reads the counter through the slot. The group uses the recovered
key to authorize its own debit. The shared table is still borrowed under
exclusive access and its independent reference count is outside this step.

### B498. Check table destruction without explicit retirement

The shared native and Loom handoff exercises the final cloned lease
when its table owner disappeared with admission still live. The table
must drop its unrelated resident before the claim's remaining physical
node owner. A native unwind case forces that resident to panic for both
live and explicitly retired claims and checks both destructors ran.
This supplements the normal-return projection with executable evidence.

### B499. Keep the entire retired public Arena through the last lease

For admission-first teardown the exclusive table now moves into a
permissioned cell, including its generation and free-list metadata.
An escaping claim retains a cloned table handle after the external
owner releases it. The final lease recovers both node and table, removes
the resident, spends its slot share, checks stale lookup, and consumes
the table allocation before the last node debit. A scoped claim retains
the original handle. A control deletes the external table release.

The projection models Mutex exclusivity with a cell permission and
returns the remaining Arena to the history harness. The temporary
placeholder never services a lookup. This checks transfer at retirement,
not the acquisition-time lock implementation or destructor unwinding.

### B500. Detect a mismatched generation on lease recovery

The generated negative cases now include changing the generation in
the receipt while retaining valid physical owners and ticket. The
recovered-key assertion must fail. All four physical mutations check
their intended assertion and require a Verus verification report.

### B501. Force a stale admission debit in the public Arena client

A second independent claim retains both physical and logical ownership
while the first is still live. It finishes after retirement snapshots
three rights and before the admission CAS. The failed comparison must
return the original ticket, refresh to two and retry without disturbing
the surviving lease. A control substitutes the stale count. This is one
concrete interleaving under an exclusive table borrow, not arbitrary
interference during every retry.

### B502. Preserve physical ownership through a failed retain CAS

While the table protects lookup, an independent old group spends its
logical credit after the incoming owner has reserved its physical node
share. The candidate's failed retain CAS observes one instead of two
groups. Only the retried attempt obtains a fresh ticket. Releasing the old
physical owner leaves two shares covering the resident and the new claim.
A control refreshes a disposable copy of the observed count.

### B503. Follow retirement before the weak claim debit

The iRC11 client starts with the counter and payload in one allocation.
A successful acquisition can remain live when retirement consumes
admission. On each unsuccessful debit the returned state retains both
physical credits, outstanding tickets and the thread view. Only the
last logical claim elects removal, then the slot and lease spend their
physical shares in order. The new mutation omits the slot release.
This path carries the key across the weak atomic operations. Concrete
Arena removal remains checked independently by the SC client.

### B504. Bound service of admission-first retirement

The iRC11 service loop runs from a newly allocated node through claim,
admission closure and physical release with or without a surviving claim.
A yield preserves the same backing pool and pointer, carries the latest
view and conserves the number of logical rights. At most two successful
debits remain. A budget of two plus the actual number of failed service
attempts therefore suffices. Repeated interference remains unbounded.

B502 also exposes the successful comparison in the checked
`claim_group` contract. This excludes a grant after a stale observation
without appealing to an external CAS assumption.

### B505. Reuse production slot retirement after weak election

The last claim's weak CAS now runs while the slot share sits inside
the production cell representation. Failure recovers that same share
without touching the free list. A successful election runs the checked
`retire_cell` transition before releasing either physical share. The
local client starts with an empty free list. The cell contract covers
an arbitrary previous head, including saturation at `u64::MAX`. A
negative control recovers the share without recycling the slot.

This imports the same storage transition proof in both verifier builds.
The weak projection still receives exclusive access to a single matching
slot. Index lookup and the complete vector invariant remain in the
public Arena proof.

### B506. Borrow the resident share to release sole admission

For a node with no surviving group the admission CAS now borrows
directly from the occupied cell. A failed attempt returns that same
owner. A successful one uses its elected key to update the generation
and recycle the slot before consuming the final payload.

### B507. Distinguish exhaustion from ordinary generation changes

After a weak terminal debit the client now checks the native generation
comparison as well as vacancy. At the maximum generation the identifier
still matches and vacancy alone rejects access. Otherwise the increment
makes the old identifier fail and the slot becomes the new free head.

### B508. Transfer a weak claim through a whole slot vector

A second iRC11 client places the retained slot credit in an arbitrary
valid vector at the predicted generational key. Installation reconstructs
the occupied state from a vacant head or append position. A failed CAS
preserves the entire vector, chain, owner and view. Success uses the
elected key to remove exactly one cell, preserves unrelated slots and
all older tombstones, rejects the expired key, and debits both physical
owners. The new control removes the slot without debiting its share.

This is a terminal projection after admission has closed. It does not
derive table lock ownership or interleave unrelated vector mutations.

### B509. Publish before acquiring or retiring the weak node

The vector client now inserts the original physical owner before
acquisition and borrows the slot for the first claim. An admitted lease
keeps its own logical and physical credits. If no claim succeeds, only
the slot remains. Each subsequent step either preserves all rights,
consumes admission while retaining both physical shares, or removes the
winning slot and releases exactly its owners. The vector stays intact
on every nonterminal step. No reconstruction of a retired cell is needed
for this composition.

### B510. Compose weak retirement from publication to vector reclamation

`retire_with_storage` selects the real free head or append position,
publishes and borrows the node in the vector, closes admission and runs
the weak debit service. If the budget expires, the same physical table
owner remains installed and the returned credits are valid input to
`service_installed`. That driver keeps the pointer, free list, slot vector
and thread view across failed attempts. Each successful debit reduces
the remaining rights by one. At most two successes suffice. Completion
returns the original payload, restores the initial live set and expires
the new key without revalidating any earlier tombstone.

The client uses exclusive vector access and an arbitrary arena identity.
It does not prove how mutex ownership is acquired or how often contending
weak comparisons eventually succeed.

### B511. Keep admission closure in the installed weak entry

The weak client now stores the retirement flag next to each node share.
The same checked `retire_once` operation updates the actual slot through
a mutable vector borrow. Every retry retains the flag and removal
requires a retired entry. A shared frame lemma preserves the vector
and tombstone invariants for this update in both public Arena and
weak clients. Reopening the retired claim gate fails the new control.

### B512. Race the departing group against acquisition and retirement

The same native and Loom test drops the first claim on a peer while the
main thread acquires a second independent claim and retires the key.
Each writes to the payload with Relaxed ordering. Its final destructor
must observe both writes, run exactly once and leave no occupied entry.
Run the storage tests with filter `independent_slab_claims`.

### B513. Route weak table access through the public key lookup

The SC and iRC11 clients now share the checked production `locate` body
and stale-key rejection. The integrated driver carries the table identity
separately from the issued key. Acquisition, retry and final removal each
check the slot against that identity, its generation and occupancy. After
removal the same lookup rejects the old key. The added negative control
removes the foreign-table check from the production macro.

### B514. Connect cross-thread release visibility to final reclamation

The weak debit wrapper exports the release view recorded by the actual
successful CAS. The table driver retains prior publications through all
failed attempts and checks the final view against both the logical and
physical histories. `transfer_to_lease` then switches to a separately
supplied receiver view after admission releases. The receiver holds the
outstanding group. Its final successful debit and physical releases must
observe the retiring thread as well as its own prior writes. A yield
retains the published view in the logical history.

The negative control requires the incoming receiver to have already
acquired the publication, which need not hold. This client covers
visibility across retirement, without modeling arbitrary user drop code
or the transport that initially handed the lease to its owner.

The generated owner and Arena proof entry points explicitly read
`weak_raw.rs`, `index_overlap.rs`, `owner_history.rs` and `slot_frame.rs`
so the script cache also tracks their dependencies. The checked lookup
itself is discovered through the ordinary `arena_key.rs` include tree.

### B515. Project the production retirement method

The owner gate now extracts the public `ConcurrentSlab::retire` branches
from `src/slab.rs`. The projection checks invalid keys, repeated retirement,
a still-live group and immediate final removal. The resident stores the
actual SC counter. Only the first valid retirement consumes the admission
ticket. If that is the last ticket, the elected identity drives public
Arena removal and the detached owner reaches the sink after the source's
explicit unlock. A negative control omits that unlock.

The projection models lock access by exclusive borrow and transfer to
the sink by a move. It checks an uncontended admission CAS. Interference,
physical owner release and destructor behavior have separate clients.

### B516. Feed native Claim destruction into both counted histories

The public owner projection now extracts the `Claim::drop` branch,
including its conditional table access and debug assertion. On a
nonfinal debit it must leave the entire table intact. On final removal
the elected key and generation must match, and the projected temporary
guard ends before handing the node to its destructor. Both physical
release orders now use this client and feed the returned owner into the
counted teardown. The control retains the guard through that handoff.

### B517. Bind the native slab adapters to their proof operands

The owner gate now checks the first production arm of each group macro.
This covers the initial live counter and open flag, independent node
retention, propagation of the elected key and lazy removal from the
table. Nine source mutations exercise those bindings. The public
constructor, insertion and occupied-count wrappers are also checked
for drift. These are source checks in addition to the verified shared
steps, not proofs of Mutex internals.

### B518. Route scoped reentry through the public claim method

The physical retirement client now extracts the public slab lookup,
early return and group-claim call. On a valid open key, the checked
node clone precedes the logical credit. On a stale or closed key,
neither the physical pool nor the group changes. The independent group
uses this path and repeats the lookup during retirement before finishing
its callback. The table remains borrowed in this scoped projection.

### B519. Feasibility of joining public Arena and completion keys

JoinSet stores remote handles in the public generational Arena. Its
`join_next` lookup requires a live key after the ready queue has already
removed it. The existing completion proof reasons about a generic key,
and the Arena gate proves lookup and removal separately. They can share
one concrete key by importing the production completion queue operations
and `verus-async/src/join.rs` in a generated Arena client. The intended
check covers publication before observation and callback publication
after registration, followed by stale lookup after removal and reuse.
A serialized client cannot establish the executor's scheduling or native
mutex behavior. Keep those premises explicit and exercise them separately.

### B520. Consume one JoinSet key through the public Arena

The owner gate now imports the native completion queue, receipt and
checked join Slot into a public Arena client. It binds the source order
of spawn, notification, member polling and join_next. The completion
can precede the initial probe or follow parent registration. The receipt
survives the pending probe and a finished result consumes it. The client
removes the exact exhausted member, checks the queue is empty, rejects
its stale key and preserves all older expired keys. An extra callback
publication must fail at the empty-queue check.

This client serializes a single completion against arbitrary existing
Arena occupancy. Other tasks, the worker scheduling policy and Waker
execution remain outside the proof.

### B521. Withdraw the parent before or after child publication

The Arena composition now uses the same observer claim as `Next::drop`.
Dropping the registered parent first removes its observer and the callback
publishes a key without a wake. In the other order publication transfers
the observer and withdrawal sees no remaining registration. Both orders
leave exactly one consumable child. An omitted withdrawal is rejected.

### B522. Check stale cancellation lookup after actual reuse

After returning one result, the client inserts the next receipt. Both
shared and mutable abort lookups for the old key must fail without
changing the successor. Reusable generations force the same index and
a strictly greater generation. Exhaustion cannot resurrect the old key.
The control substitutes the current key for the stale one.

### B523. Bind the native reply member polling sequence

The owner checker now projects the actual `Handle::poll_member` body
rather than only checking its shape. The result guard becomes an
exclusive Slot borrow, and the generated code keeps the original
observe call and match on the returned state. The receipt must remain
owned while pending and its release must follow guard withdrawal.
The new mutation holds the projected guard through that release.

### B524. Project parent registration, withdrawal and completion publication

The JoinSet client now extracts `Next::poll`, `Next::drop` and
`Ready::push`. It verifies the registered flag against the selected key
and the exact disposition of displaced and notified observers. Queue
access uses an exclusive borrow. Wake and discard return their tokens to
the checker. No mutable task borrow remains across the simulated wait.
The completion and resumed consumer each look up the task again by key.

### B525. Preserve rejected submissions before publishing a JoinSet key

The synchronous and waiting spawn methods are checked for a common
post-admission path. The generated client now verifies that an error
returns unchanged with no insertion, queue update or parent notification.
A successful submission inserts its receipt and publishes exactly the
returned key. The completion client starts with this checked path.
The additional control clears a registered observer on rejection.
Worker admission before this point remains a separate proof.

### B526. Keep every other ready child valid while probing one member

The public Arena contracts expose untouched cells on insertion and
removal. A ready-queue invariant requires distinct live slot indices
and a pending member without a callback or a finished member at each
key. Admission preserves that invariant. Removing one arbitrary front
key now checks that every remaining probe still resolves, a pending
member keeps its receipt and callback, and a returned result belongs
to exactly the selected key.

### B527. Complete a child among unrelated ready keys

The finishing worker preserves an already queued probe or spends
the stored callback to append a new one. The checked `finish` and
projected ready publication preserve the entire valid queue and
publish the exact child result. The new control drops the callback
instead of inserting its key. This is the serialized publication
step, with fairness and actual wake execution outside the proof.

### B528. Preserve the native join_next selection and removal order

The arbitrary queue probe now projects the production loop iteration
after its cooperative checkpoint. It covers a fast pop and the case
where the initial empty observation races a publication before
`Next::poll`. Both must consume exactly the first key and preserve the
entire remaining queue. The cancellation-only pending path retains its
separate registration proof. The new control consumes an extra key
during the recheck.

### B529. Isolate parallel ownership checks

The initial owner projection must pass before any dependent family
starts. Run `python3 crates/verus-memory/check-owner.py --jobs 2` to
check independent Arena, slab, queue and Strong families concurrently.
Each family uses a private directory, and a failure cancels queued work
and propagates after running verifiers exit. `RITSU_OWNER_JOBS` supplies
the default. Without it the checker stays serial so the outer proof
runner can control its own parallelism. Run
`python3 crates/verus-memory/tests/owner_workers.py` to test colliding
filenames, cleanup and failure propagation without a verifier.

### B530. Derive a pending child beside an unpolled peer

The Arena client starts with empty storage and an empty ready deque.
Two accepted submissions create distinct live keys, then the projected
join loop consumes the first probe. Its observer names the first key
and the second receipt remains unobserved at the only queued key.
Admission, completion and dequeue expose a frame for every other
physical slot. Insertion grows storage by at most one, establishing
space for the second admission. Worker acceptance is still an input.

### B531. Targeted cancellation with a ready peer

The new client uses both admissions, selects the pending child's
actual Arena receipt and applies an error reported by its worker.
The callback appends exactly one probe behind the peer. Successful
peer settlement preserves that order and both owners, with the error
and success stored in their respective slots. A control redirects
the cancellation lookup to the unpolled peer. Cancellation winning
the worker race is conditional. An abort request can lose to a
running poll, and the lookup does not prove weak upgrade or dispatch.

### B532. Deliver each peer's own outcome and retire both keys

Two projected join iterations consume the queue derived by B531.
The queued peer returns its successful result with its own receipt,
then the registered child returns the error with its own receipt.
The deque and live set are empty. Neither key resolves through Arena
lookup, and the caller receives the post-removal free-chain witness.
The client verifies this serialized interleaving, including concrete
queue and storage operations. General worker liveness remains separate.

### B534. Retire worker signals in the actual peer slots

The JoinSet projection reuses the checked remote transition macro and
its publication relation. Each accepted child owns an independent
worker field in its receipt. The projected Mutex cancellation request
returns the registered worker signal and disarms just the selected
member. Publication via the native resolve prefix and resolve_pair
returns no second signal for that child and returns the peer's own
signal on success. Both joins see disarmed receipts. The projection
maps guarded Pair access to exclusive borrows and represents the
signals as returned values. Weak upgrade, mutex implementation,
callback execution and scheduling remain separate obligations.

### B535. Negative controls for worker teardown

Dropping the cancellation disarm must fail the empty-worker assertion.
Returning publication signals before the projected unlock must fail
the separate Pair guard check. Both controls verify the corresponding
function in isolation and require a diagnostic at the intended site.

### B536. Preserve physical owner identity through JoinSet

The drain client now carries two distinct SC Control allocations
through both admissions and both removals. Their actual returned
receipts feed the existing retire_observer verifier, including
direct weak references and the optional compact relay. Successful peer
finalization consumes only the peer's rights. The cancelled receipt still identifies the selected allocation
and is consumed with its original weak counts. This composition uses
the runtime proof's Arc contract and atomic lifetime model. It does
not verify std::sync::Arc internals or connect every wake event to a
concrete decrement.

### B537. Late successful upgrade after real Arena reuse

A second client keeps an abort call that upgraded before the pair
drain and has not returned, and a direct abort handle. A third admitted child takes the exact retired
index with a higher generation. The stale Arena lookup fails while
the old Control still accepts an upgrade. The SC request returns no
worker callback, consumes the paused call and weak tail, and cannot
take the successor's worker signal. The new child returns its own
successful result before its control is released. Arena index reuse
is explicit here. Reuse of the allocator address is not assumed.

### B538. Exercise an escaped child waker against a live successor

The native JoinSet test retains a worker waker and both direct and
compact abort handles before cancelling the original child. It then
submits a replacement blocked on a one-shot and replays the stale
aborts and wakes before authorizing its successful result. The test
uses messages for synchronization and requires no timing sleeps.
The public key is opaque, so exact index reuse is checked by B537.

### B539. Reject stale cancellation redirected to the new owner

The new negative control deliberately disarms the current key after
a late abort-handle upgrade succeeds against the old allocation.
The verifier must reject this extra request at the successor's
worker-field assertion. A failed lookup or unrelated type error
does not count as a successful check.

### B540. Feasibility of bulk cancellation on borrowed Arena members

The current tools can project the public abort_all loop through
Arena's verified occupied-cell iterator and the actual Handle::abort
branch. A shared borrow of a member cannot yield an exclusive result
slot. The worker field can instead be represented by a PCell and a
linear permission for the duration of the Mutex critical section.
The intended claim is per-member disarm and return of its previous
worker signal, preserving every join receipt and queued key.
The projected iterator materializes references for verification.
Acquiring the mutex, arbitrary wake code, simultaneous worker
publication and loop scheduling are separate obligations.

### B541. Disarm a borrowed JoinSet member

The generator checks the bulk loop and projects Handle::abort into a
borrowed receipt. The worker cell's permission must match the handle.
Replacing that field by None and applying the native disarm to the
displaced value returns the old worker signal exactly once. The
postcondition retains the permission for the same now-empty field,
without taking the child receipt, observer or result.

### B542. Cancel a whole ordered snapshot

The bulk projection now iterates a vector of borrowed members with
one linear worker-field permission per position. Its loop invariant
records exactly which signals have been returned and which permissions
have not changed. The caller recovers the same permission domain.
Each processed worker is disarmed, and entries outside the visited
range remain untouched. The ordering link to occupied Arena slots
is the next obligation.

### B543. Connect bulk cancellation to the Arena iterator

The projected loop consumes collect_values from the public values
filter. An induction locates the occupied slot at every output rank,
including sparse layouts and holes left by retired generations.
Each live slot's own rank receives the displaced worker signal.
The return count equals the Arena live count, while permissions beyond
it remain unchanged. The checked traversal collects signals where
production invokes them. Their effects between iterations are outside
the serialized claim.

### B544. Exclude replay on a repeated bulk request

Reusing the exact worker permissions from a completed bulk request
keeps every live member eligible for another call. A second pass
without intervening worker changes returns only empty signals and
preserves the original correspondence for the first pass. The proof
quantifies over arbitrary live counts, including zero, while both
result slots and queued probes stay under shared borrow.

### B545. Exercise sparse and repeated bulk abort in the runtime

The native regression retires alternate children, admits two more,
replays the old compact abort handles, then cancels the live cohort
twice. Before runtime shutdown it checks exactly one cancelled result
per expected key and the live count after each join. This covers a
mix of holes, reused slots, pending observers and queued probes.

### B546. Require both the physical debit and the returned signal

Two verifier regressions cover opposite mistakes. Leaving the worker
cell armed must fail its immediate permission check. Disarming it but
dropping the returned signal must fail the per-position delivery check.

### B547. Feasibility of JoinSet destruction under worker publication

Dropping a borrowed join_next future only withdraws a parent observer.
Dropping the set itself releases every resident Handle. The immediate
gap is the race between Handle::take_withdrawal and worker settlement
on a child that already registered a Completion. Both locked bodies
can be projected onto the same Pair fields and checked in either
serialization. The claim concerns callback suppression and unique
payload ownership. Rust drop glue, mutex acquisition, actual wake
code and destructor isolation still need separate evidence.

### B548. Project the actual receipt withdrawal

The generator imports take_withdrawal and checks the subsequent
Handle destructor dispatch. An absent receipt leaves the member
intact. Otherwise withdrawal returns precisely the old result or
observer and the armed worker signal, leaving the result Taken and
the worker disarmed. Pair access is exclusive for the serialized
step. Both returned values leave the step for post-unlock processing.

### B549. Serialize removal before or after worker publication

For a child with a registered callback, withdrawal first takes that
callback and settlement later returns the untouched payload to the
worker. Publication first instead returns the callback to the worker
and withdrawal owns the finished payload. Both paths retire the
worker signal once and leave the member Taken. The callback is still
allowed to run late when publication already captured it.

### B550. Withdraw the two enrolled peers

The composition takes a pending child and an unpolled peer directly
from the two-admission client. Both handles release their own worker
signals and owner receipts. The unpolled peer has no callback. A
callback previously captured by the worker can still publish to the
retained Ready queue after both withdrawals, but cannot wake an absent
parent. The proof models explicit field destruction and a retained
queue, not the compiler-generated Arena drop glue.

### B551. Observe actual set destruction before shutdown

The native test drops a registered parent wait, admits an unpolled
peer, then drops the entire set. One-shot sender destruction witnesses
release of each child, whether the second sender is still held in a
future or has become a finished result. The test waits for both
releases and checks that the old parent is neither retained nor
woken, all before shutdown can force cancellation.

### B552. Reject withdrawing from the wrong slot and re-arming

One mutation takes a different result field while disarming the real
worker. Another reopens a withdrawn observer before a late worker
settles. The checker requires failures at the original member's Taken
assertion and at rejection of the late payload respectively.

### B553. Use the native post-unlock dispatch in worker completion

The generated client now imports the result match from reply::resolve
as well as its guarded prefix. The successful observer arm projects
the actual signal to publication on the ready queue and consumes the
exact callback selected by resolve_pair. The unregistered arm does
nothing. Rejection is unreachable for this live waiting member,
while the withdrawal race checks the separate abandoned-result path.

### B554. Put the key lookup contract on the native function

The lookup takes ordinary slices in all clients and needs no modeled
atomic receiver. The pinned tools can therefore check a direct
verus_spec contract on locate. Removing the native emitter and the
proof signature matcher leaves a single definition. The existing
include keeps the function in the same module as Cell and the
foreign-key mutation in the weak resident_slot verification scope.
The branch order and occupancy check are unchanged.

### B555. Direct contracts on the storage operations

The ring offset calculation and the four pure slot and generation
operations share ordinary Rust parameter types in both proof roots.
Direct contracts replace the native storage_steps emitter and its
proof matcher. Each contract keeps the earlier preconditions and
postconditions with native parameter names. The storage control
still removes generation advancement and requires a verifier failure
at the increment postcondition. Reference-count arithmetic remains
in its existing independent wrapper.

### B556. Share one checked logical count implementation

The slab's increment, decrement and release_right take identical
Rust operands under SC and iRC11. Each function now carries its own
contract. The three proof-side signature matchers disappear. The
node client scopes logical counts separately from the Strong physical
decrement. The early retirement mutation changes only executable code
and must still fail against the original release-right contract.

### B557. One source for Strong retain and final-owner decisions

The arithmetic decisions depend only on the previous count.
Both memory models can check them directly on the production
functions, leaving the CAS invocation macro separate. The SC,
weak retry, weak release and weak allocation clients no longer
restate those contracts. Allocation reuses the definitions from
the included release client. The final-owner mutation changes only
the executable comparison and checks the same contract diagnostic.
Unsafe operations, release ordering and allocation layout are unchanged.

### B558. Direct contracts for the weak anchor cut

The two threshold decisions are ordinary Rust functions under both
memory models. The lock-free debit still requires a count above two
and the locked detachment still requires exactly the anchor's last
credit. The original Option value moves out in that case only. Both
negative controls target the executable branches without altering
their postconditions. The native weak module no longer needs an
item-emitting macro.

### B559. Keep FIFO contracts next to slot movement

Both FIFO operations use identical slice and cursor types in Rust and
Verus. Their native definitions now carry the wrapped-index contracts,
including the exact rejected item and unchanged storage for a full
ring. The FIFO refinement and its higher-level deque clients still use
the same pos function. The negative control mutates the executable
head step without touching the specification.

### B560. Check the growth bound on the call used by the deque

A full deque now invokes the checked capacity_for function directly
instead of expanding arithmetic twice. It rejects sizes above half
of usize::MAX before multiplication, requests four slots below two
and doubles larger permitted sizes. The growth loop still uses its
existing transfer invariant. The zero-capacity regression changes only
the production return expression and checks the strict growth bound.

### B561. Why the static inventory now reports weak.rs

Removing the native item emitter in B558 lets the scanner classify
the complete weak.rs file as a direct Loom include. No Rust proof
root includes that entire file. check-owner.py reads it separately
and projects its constructor, paired retention, release dispatch and
locked withdrawal. Its source checks reject a missing owner, omitted
release, retained lock and substituted count. Inspect the result with
`python3 crates/verus-memory/check-owner.py --show owner`. This still
leaves the complete compiled module and the surrounding mutex and
destructor implementations outside the static claim.

### B562. Consume both native weak observer constructors

The downgrade and Weak clone methods contain ordinary record
initializers. The checker can project these directly by replacing
only the record type and its anchor clone expression. The generated
owner cycle now consumes the fields constructed by both native
methods. Downgrade uses the live root's counted retain. Cloning
after payload teardown keeps the retry with a stale observation
and carries the resulting anchor into the final deallocation proof.
Both constructors had previously been checked only for source shape.

### B563. Reject unretained observer constructors

Two source mutations replace the anchor clone in downgrade and in
Weak::clone independently. Both must fail before generating a proof.
These are source-correspondence checks. The ordinary cycle continues
to verify ownership and final release with real counted permissions.

### B564. Put retirement election on the actual boolean update

The first-retirement check has the same exclusive boolean operand
in production, SC and weak clients. It now proves its contract on
the native function. The separate verification modules use their own
included definition and no longer import an identically named
function from the parent. This removes the last native item emitter
from slab.rs and the duplicate retirement matchers.

### B565. Check allocation and retirement on the actual Arena cell

The cell structure and its two update functions require no extra
verification-only operands. Their contracts now live on the native
Rust definitions. The client still derives freelist and generation
invariants separately. Its successor-loss control edits only the
real take from slot.next and must fail the free-list postcondition
in arena_steps.rs. The generation exhaustion branch continues to
quarantine the index permanently.

### B566. Keep a single Strong allocation declaration

The native, SC and weak clients use the same two-field Allocation.
Only the AtomicUsize import changes between them. A direct verification
attribute replaces the three structural emitters and their invoking
macro. The source check now rejects an accidental change to the
counter type. This checks declaration correspondence, not the ABI
or compiler field offsets. Raw pointer operations remain unchanged.

### B567. Use the actual slab header and order constants

The native and weak clients can share one node declaration and
three independently checkable order constants. The weak clients
substitute a permissioned atomic type. Both consume the actual
READ and DEBIT constants without re-emitting a table. The release
control now changes only DEBIT from AcqRel to Release and checks
the same failed visibility obligation. The static source inventory
may now report slab.rs as a whole-file gap because Loom includes
it and its local emitter disappeared. The operational projections
in check-slab.py and check-arena.py remain separate evidence.

### B568. Share the four Strong ordering constants

The native module, iRC11 history and failed-load client now include
the same RETAIN, RELEASE, OBSERVE and COUNT_READ constants directly.
The other weak clients inherit the declaration through the history.
The source checks pin the four values, their relation functions, and
the actual read, release and count sites. The native release RMW is
still AcqRel and the final count read is still Acquire. Removing the
last local emitter in strong.rs can expose its whole-file Loom
include in the static inventory. check-owner.py separately projects
selected production methods and leaves the raw boundaries explicit.

### B569. Check timer linkage directly on the native edits

The timer linkage functions need no ghost arguments. The append
and detach contracts now sit on the Rust functions that compute
the neighbor patches and update both endpoints. The existing
sequence proof still checks cancellation at every position. Its
wrong-neighbor regression now names the native parameters.

### B570. Move timer positioning contracts to production

All seven scheduling, overflow migration and range functions and the
Migration enum now have direct annotations. The verifier still uses
the admitted and at relations for timing and exact wrapped positions.
The boundary control rejects losing the final valid tick. The
runtime's existing timer backend selection is unchanged.

### B571. Direct timer occupancy contracts

The four word operations use the existing trailing-zero lemma under
verus_only. The executable paths still mask the same ranges and
clear exactly the lowest selected bit. The timer module now has no
local emission macro. Its negative control requires the bit-clear
equation to fail when the original word is returned unchanged.

### B572. Check the live admission cursor on its native branch

The physical admission deque uses one pure decision after owner
pop or thief removal. Its native contract now preserves the newest
movable index, selects its predecessor on removal and clears the
index when the lane empties. The ordered-index refinement still
calls this exact function. The remaining linked operations reuse the
module's existing Rust item emitter.

### B573. Attach routing bounds to ShardedSlab's actual helpers

The affinity lane uses the same remainder lemmas under verus_only.
A separate key lookup checks the presented index against the current
shard count before validating the Arena identity and generation.
The one-past-end mutation is anchored to the executable comparison
so it cannot weaken its own specification.

### B574. Active owner field feasibility

The counted client projects anchor credits but still flattens the
active owner's payload into a second argument. The initial and upgrade
constructors both wrap it in a local Option. Preserve that field in
the checked handoff loop and project the destructor prefix before the
first debit. Since Counted has an inherent deref, expand as_deref on
a known Some into as_ref followed by deref. Check the slot becomes
None and the withdrawn receipt is the same one, with the replacement
owner's borrow live through the two old credits' release. This can
reuse existing ownership rights without changing production layout,
orderings or the weak-memory model.

### B575. Project active receipt withdrawal through live handoffs

The counted client now checks the initial active initializer and
the successful upgrade initializer with the native two fields.
It expands the active borrow as described above, and executes the
destructor's take with unwrap under an occupied-field precondition.
Withdrawal empties exactly that field, preserves the anchor and
returns its original payload receipt. Each handoff keeps the
incoming borrow through both outgoing debits. Initial withdrawal
also covers the deferred release after a missed fast probe. Final
withdrawal feeds the detached payload into the existing last-owner
client. Two new source mutations substitute clone for take and
remove the payload dereference. Mutex scheduling, generated drop
glue and the standard library's as_deref adapter remain outside
this projected sequential proof.

### B576. Route both cancellation branches through active fields

The cancellation client builds the direct clone with clone_with's
field initializer. A guarded upgrade uses upgrade_with's successful
initializer. Each withdraws the resulting object before the fast
payload release and charges exactly one anchor debit. A new Verus
mutation suppresses that debit and must fail restoration of the
original observer count. This case requires a surviving predecessor
and a fresh count observation. Contended release continues through
the separate release and retry clients.

### B577. Check the initial Strong receipt at its native construction

Extract the field initializer from Strong::new. The allocation and
Box conversion remain a typed raw allocation cut. The checked
initializer embeds its non-null address, preserves provenance and
uses the split allocation credit where production uses the owning
PhantomData marker. Its result owns one count and the original
payload. The counted history, two-allocation weak cycle and Arena
lease table and resident now use that projection. Source controls
reject changing into_raw or losing the Box ownership marker. This
checks the native initializer after allocation. It does not verify
Box layout, auto-traits or allocator behavior.

### B578. Reuse the checked first owner at each storage boundary

Slab insertion and its held table now mint Counted handles through
the same Strong initializer. Both boxed queue clients, including
the burst and close path, start there too. This removes four hand
built permission and pointer pairs. The independent lower-level
slab client still exercises raw shares directly. The projection
checks its source bindings before replacing them.

### B579. Feasibility of interrupted pair retains

The physical weak client currently calls the single-observation
Strong clone for each half of an upgrade. Its two separate
clone_until_quiet clients already prove the retry on a stale
candidate. Supply each retain with either its actual fresh load
or one saved positive word. This lets the same upgrade and
cancellation client check a successful anchor retry followed by
a failed payload retain. At exhaustion the production panic is
represented by a failure result and explicit rollback. Prove
resource restoration for any such input. Reachability of the
saved counts in a particular concurrent history and Rust's
unwinder remain separate obligations.

### B580. Carry each interrupted retain into upgrade rollback

Each half of the projected pair now selects a fresh load or
resumes with a supplied positive native word. Once interference
stops a stale nonterminal candidate gets at most two attempts.
The checked cycle resumes a stale anchor and encounters an
exhausted payload, then retries both halves of the next pair.
The first path returns both budgets without publishing a pair.
The second withdraws and cancels a real credited pair. A mutation
replacing every saved candidate by one must fail the resumed
retain contract. This conditional SC theorem neither proves that
those input counts occur together nor sets a bound on competing
writers.

### B581. Feasibility of a physical public lease borrow

The slab projection validates the public acquire, clone and deref
bodies, then drains anonymous counted claims. It can preserve the
Lease wrapper across the first clone and dereference instead.
The physical claim holds a node credit, so the payload borrow can
outlive release of the original Lease. Return the surviving claim
owner to the existing finite drain and keep the acquisition group
count unchanged. This uses the typed storage model and requires
no assumption about how Rust lowers Deref or a new unsafe site.

### B582. Hold a borrowed slab payload across the first lease debit

Extract the native lease construction, clone and access expressions.
The slab projection represents the outer and inner dereference by
the two checked Counted accesses. A loan from the clone remains live
through the first lease release. It returns the exact original node
payload, and the surviving counted claim enters the existing drain.
A control suppresses that first debit and must fail the one-owner
assertion. The drain cost bound starts after the extra clone and
release. The model continues to represent unwinding and field drop
order explicitly.

### B583. Feasibility of nested, scoped final retirement

The storage regression scoped_last_release_after_nested_retirement_and_unwind
has no escaping lease. The current finalizer projection always mints a
lease object and a table credit. Reuse the pre-wrapper final_drop
projection to check a second branch in which both callbacks borrow
their table. Keep the outer payload live across inner retirement and
inner node release. Run the same generation, slot and physical checks
when the outer claim returns. The actual unwinder remains covered by
the regression, since Verus checks explicit cleanup here.

### B584. Reclaim a retired node with only borrowed claims

The checked callback argument now borrows the outer node across
a nested acquisition, retirement, rejected reacquisition and
nested release. Final dispatch can take the scoped path directly,
without creating a counted lease or taking the table credit.
It checks stale-key rejection after removal and consumes the
resident node credit before the claim's final debit. A mutation
retains the resident credit in this branch alone. The escaping
lease path keeps its independent mutation. Explicit finalization
models the same releases performed by unwind in the storage test.

### B585. Feasibility of preserving unrelated live residents

Repeated retirement already keeps tombstones and occupied indices.
Those facts do not say that a neighbor still has the same node
credit, generation or retired flag. Arena insertion and removal
already preserve other cells. Propagate the same equalities through
claim cleanup, retirement election and reclamation, then compose
the frame for both repeated histories. It compares the stored
handle, not mutable atomic contents hidden behind the handle.

### B586. Keep unrelated resident handles stable across slot reuse

Both single-cycle proofs now retain the old vector prefix except
at the elected slot, including the path that moves the table into
the escaping claim. The generated Claim destructor and removal
lemma carry that fact through the last logical release. Induction
over the public and counted histories preserves every originally
live cell, including its generation, retirement state and stored
handle. The statement applies to exhausted histories that stop
early too. A neighbor's shared payload can still be changed through
its own authorized operations.

### B587. Reject a retirement bit change in the first neighbor

The Arena control toggles the retirement flag of an unrelated
resident through get_mut. Its identity assertion must fail even
though the active count and generation can stay unchanged. The
storage regression holds a neighbor lease across all cycles and
checks the address of each fresh acquisition against that loan.
Retiring the neighbor cannot drop its payload before the saved
lease is released.

### B588. Feasibility of public queue observations

The owner projection checks the mutations of the FIFO but the
public IndexQueue and transport wrappers still choose affinity
and decode status outside those checks. Validate those bindings
at source and feed the pure status expressions to the counted
client after one permissioned load and the established byte
round trip. This can prove the answer for one observed word.
Concurrent callers must still revalidate before taking a slot.
The three independent public calls do not form a transaction.

### B589. Pin initial queue state and affinity routing

Extend the queue source checks through both public affinity calls,
the mask helpers, transport construction and the three status
forwarders. Reject binding a reservation to a constant mask, freeing
the wrong bit, swapping push policies, altering either initial
atomic or answering a status query with a constant. All 74 source
mutations were exercised by the extraction test.

### B590. Check the public occupancy decoder across owner shutdown

The owner projection reads a permissioned FIFO and applies the
actual snapshot, length, empty, closed and movable expressions to
its observed bytes. The counted close client samples both sides
of shutdown. At this serialized cut the length and emptiness are
preserved, closure is visible and no steal is eligible. The mask
control loses the fourth ticket and must fail the decoded length
assertion. Five extra source controls cover these expressions.
Independent public calls can still observe different words.

### B591. Feasibility of public IndexQueue admission

The transport theorem assumes a reserved slot below seven.
IndexQueue also accepts repeated IDs and seven-bit public IDs,
and its failures return the original input. The packed offer
equivalence already handles every byte. Apply it at the actual
CAS, preserve the refreshed word on failure and project the public
return branch. Rejection linearizes at the first observation,
which may be stale by the time the caller sees the result.
No allocation receipt should be inferred from these public IDs.

### B592. Carry public ticket rejection and failed CAS results

The counted queue client now projects the native index attempt
and push return statement over an arbitrary valid prior and current
word. Successful publication appends the selected affinity byte.
A stale positive proposal cannot report success and returns the
current word for retry. A stale rejection leaves the current word
alone and returns the original ID. Controls replace the ID with
zero or recycle the lost candidate. The byte-level theorem accepts
duplicate public IDs. Only a separate transport reservation conveys
ownership of a cell.

### B593. Finite public admission under repeated interference

The same attempt now feeds an executable retry loop from the
initial atomic load. Each failed proposal consumes a transition
to a different observed word. Success identifies the packed
affinity stamp, and rejection preserves the latest environment
word and returns the original ID. A mutation discards the retry
candidate. Environment swaps represent the net writes between
attempts, with the final observation held stable. They are not
claimed to be real queue operations or evidence of fairness.

### B594. Exercise every admission byte against the real queue

The storage tests use every input byte under both affinity policies.
The public queue is filled with duplicate IDs, checked for correct
length and steal eligibility, rejected at capacity, then closed
with space remaining. Both thief policies are disabled after close.
The owner drains the remaining duplicates and sees a closed empty
queue. Invalid input must preserve its high bit on every rejection.

### B595. Feasibility of unrestricted public claims

The owner and both thief equivalences apply to arbitrary valid
words. Use those before the projected native index CAS. For a
successful claim compare the exact removed sequence position
and preserve the affinity bits of every survivor. On loss
distinguish retry from a completed empty or blocked observation.
Without a transport reservation equality of public ticket IDs
does not establish a shared slot identity.

### B596. Distinguish missing work from a failed claim CAS

Project the same index CAS after owner, newest movable and oldest
movable selection. An unavailable candidate may complete without
writing. A CAS failure reports the fresh word, never the stale
ticket. A successful claim must remove precisely one matching
occurrence with the specified policy, retaining the close bit and
all other ticket bytes. A control promotes a lost claim into a
false success.

### B597. Reuse the same bounded retry proof for all claim policies

Generate the claim and admission loops from one finite-interference
template. Claim either finishes on an observed block or commits a
specific occurrence against the matching word. Every failed attempt
must consume a change in the observed words. This bound ends at the
last supplied change. It makes no claim that competing publishers
eventually stop or that equal IDs name the same work item.

### B598. Closing public duplicate IDs

The same CAS template can cover close after extracting the native
seal and first-close flag. Strengthen only the closure history
with the existing monotonicity condition on intervening words.
This is needed because a closed observation can finish without a
CAS. Preserve the entire byte sequence of pending IDs, including
pinned duplicates, rather than comparing only occupancy.

### B599. Preserve pending duplicate tickets through close

The same checked CAS now executes the public close expression.
A first close wins at the matching word. It preserves the exact
sequence, including duplicate and pinned bytes. A losing attempt
refreshes and cannot reopen the queue. The history proof requires
intervening states to keep an observed closure. A control inverts
the first-close result and must fail its observational assertion.

### B600. Preparing cross-operation public histories

The close retry proof assumes monotone closure of observed words.
Every completed public CAS already fixes its output. Instantiate
those operations at their linearization word to prove closure
and occupied-count preservation for concrete sequences. Keep the
Verus client in proofs/support/public_queue.rs, with substitutions
and source checks in check-box.py. The generated client stays in
the counted proof target. A serialized sequence does not prove
the extraction of a legal weak history from compiler output.

### B601. Check each executed public operation at its commit word

A single operation client reads the actual atomic, runs the chosen
admission, claim or close projection, and reads back its result.
It binds each success to that final word by byte injectivity. One
accepted push adds one byte and one delivered ticket removes one.
Closure is monotone, a first close can occur only from open state,
and after closure only the owner can deliver tickets. The operation
takes place in a serialized permission interval.

### B602. Derive the close premise and count conservation from a schedule

Induction records the initial word and each post-commit word
from a finite sequence of public operations on one permissioned
atomic. The output words satisfy the close retry client's required
monotonicity. Initial occupancy plus accepted pushes equals final
occupancy plus deliveries. At most one call wins closure. An
initially sealed queue has no first close. Controls double-count
a delivery or a successful closure. The counters are ghost values,
so recording the trace is confined to this proof client.

### B603. Avoid repeated parsing of unchanged mutation inputs

Bound each method and token cache to 256 entries for one invocation
of check-box.py's check function. Keys include the complete source
string and requested contract. Changing the source or expected
method therefore invalidates the lookup. Three local Python runs
per case over the same in-memory bundle produced identical Verus
text and the same 79 rejected mutants. The extraction stage averaged
0.235 seconds cached and 3.53 seconds uncached. This excludes file
retrieval, Verus and runtime tests. No verification root or control
was skipped.

### B604. Feasibility of draining repeated public ticket IDs

The BoxQueue drain uses a no-duplicates ownership partition.
IndexQueue supports duplicate IDs, so that client cannot establish
its public drain order. The projected first-close and owner claim
operations can instead prove a sequence decomposition after each
delivery. Check the exact sequence of IDs, including repetitions,
after removing only the affinity bit. The caller still owns their
meaning and must prevent concurrent owner pops during this drain.

### B605. Recover each pending public ticket in order

Close then pop until an empty observation. Each successful claim
decomposes the previous ID sequence into head and suffix. The
returned vector equals the initial sequence without requiring
unique IDs or internal ownership slots. Every iteration consumes
one byte and at most seven can remain. The control substitutes
zero for a delivered ticket and must fail the head assertion.

### B606. Compose public initialization, schedule and final drain

Use the public constructor's zero initializer with the permissioned
atomic. The complete serialized lifecycle admits arbitrary public
operations followed by an owner drain. At most one effective push,
claim or first close occurs per command. Exactly one first close
occurs across the schedule and final drain. Earlier deliveries plus
the pending tail account for every accepted ticket. The abstract
history stores one extra initial word, so this client excludes a
command vector of length usize::MAX.

### B607. Feasibility of interrupted publisher cancellation

The weak pointer client already checks close against a private
publication and a separate rollback attempt. Compose them over
a finite service budget. Both pieces preserve the slot mirror
and can expose the same cell set, FIFO and mask locations and
history origins to callers. Once the mask is sealed, a retry
cannot return to open admission. Exhausting service must return
the still-owned cell and its phase. A caller already observing
the closing FIFO message can finish rollback in one service
step. The verifier's failed-CAS mismatch still rules out a
general bound to first observation.

### B608. Preserve the exact suspended placement across close

The weak close and rollback methods now export equality of
the physical cell ledger, sender's ticket, mask and FIFO
locations and both history origins. A step that does not
advance phase preserves both atomic histories. The composed
step keeps sender visibility monotone and cannot reconstruct
before close. If the sender has observed the close, the next
rollback must succeed.

### B609. Budgeted cancellation keeps every unrecovered box

The composed loop returns the original value or the same suspended
cell and phase when the budget runs out. Starting open needs at
least a close and a rollback step. Starting sealed with observed
closure and a positive budget consumes exactly one step. Repeated
attempts cannot reopen the queue or lose the placement. Two weak
controls clear the phase on a successful close or while resuming
an already sealed publisher.

### B610. Feasibility of routing interrupted close by publication

The two retry budgets cover different physical rights. A stage
still awaiting publication can be cancelled, but an already
published ticket belongs to the owner drain. The executable stage
is retained on suspension, so use it for dispatch and preserve it
as a classification through repeated service budgets. Keep the
private rollback flag separate from FIFO closure, since an owner
can already be draining a sealed FIFO.

### B611. Keep a published ticket out of private rollback

On cancellation service the suspended stage selects private
retraction or owner delivery. The result identifies the recipient
of the original value. Further suspension must preserve the
publication classification, cells, physical receipts, history
origins, slot number and queue locations. A retry after publication
cannot be mistaken for an unpublished reservation.

### B612. Compose creation through repeated close service

Start from the actual seven-cell initialization, reserve, pointer
placement and FIFO attempt. A suspended operation then receives
a finite vector of service budgets. It either returns the original
payload to the producer, delivers it to the owner, or yields the
same physical rights for resumption. A suspended private rollback
whose sender already observes the close cannot consume positive
service without finishing. Two controls change the recipient and
silently skip a budget. The history is for one initial reservation,
with interference admitted by the weak operation contracts.

### B613. Reenter a queue from the destructor of a rejected value

The shared Loom pause test now drops the returned payload explicitly
and lets its destructor inspect the real transport. The free credit
must already be restored, a second close must report no change and
no reservation or pending ticket may remain. The callback reports
through a flag inspected outside Drop. A separate native test fills
the queue, verifies rejection preserves the box address and reenters
from its destructor before unwinding. The old pinned suffix survives
and the popped head can be resubmitted only if the queue is open.

### B614. Exercise duplicate ticket affinity under Loom

Race the two thief policies against closure with three public
occurrences of 127, one pinned. If the oldest thief loses to
closure its ticket must remain ahead of the next pin. The newest
thief succeeds before closing, and the owner must drain the
original pinned suffix in order in both outcomes.

### B615. Feasibility of physical cell destruction order

The counted queue history takes the seven cells into a batch
and spends its Strong handles by popping that vector. This proves
the final count but reverses the release order of a native Rust
array. For exclusive disposal with no pending publisher, project
the existing permissioned swap and reconstruction at each index.
Consume that cell's credit before touching the next. Retain the
existing batched rollback path for comparison. An external root
prevents user payload destruction during the scan. Unwinding
arbitrary Drop implementations remains a separate runtime check.

### B616. Spend each counted owner before inspecting the next cell

Without a competing close, exclusive disposal now uses the
permissioned take from the SC array projection at each physical
index. The prefix credit count accounts for sparse cells.
Reconstruction consumes one pointer receipt and each present
handle releases one Strong credit before advancing. At the end
the external root is the sole owner. The negative control skips
that inner release. This concerns handle accounting, not the
allocator's ordering relative to arbitrary user Drop code.

### B617 — Preserve array order after a raced close

When an attempted publication loses to closure, the counted
client now discharges the returned batch in ascending physical
order. Each consumed entry becomes empty, the unvisited suffix
keeps its exact handles, and reversing the extraction index
violates the slot identity check. The raced branch still
separates transfer of all pointer receipts from application
of the inner debits. Only the exclusive branch interleaves
the two operations at each cell.

### B618 — Exercise queue-only final ownership

An external survivor prevents the counted projection from
reaching final release inside the physical scan. To exercise
that case, populate seven cells with aliases, remove every
movable handle, then release the root before dropping the queue.
The remaining pinned mask ranges over every nonempty subset.
The payload must survive release of the root and be destroyed
exactly once by the queue, including when the last owner precedes
an empty suffix. This test covers both open and sealed queues.

### B619 — Finish on the last occupied cell

The counted burst client can release its external root before
a nonempty exclusive teardown. The count then equals exactly
the number of unvisited occupied slots. Each successful take
passes the reconstructed handle to the projected final-release
body. Its terminal branch returns the original payload and
proves that the remaining suffix has no pointer receipt. It
may skip exchanges of null for null in that suffix. A control
that retains the root violates the initial queue-only count.
As elsewhere in the projection, the finalizer returns the
payload to the caller. Arbitrary destructor effects, unwind
and allocator behavior remain separate obligations.

### B620 — Race the detached handle against the last queue cell

A Loom case transfers a movable handle to a second thread while
a pinned alias remains in the queue. Both threads write separate
relaxed flags immediately before release. The destructor records
the flags before the join, so the join cannot supply missing
visibility to the destructor. After both retire, the test checks
a single finalization with both writes visible.

### B621. Feasibility of replacing the slot PCell abstraction

The existing AtomicSlot proof transfers a PCell permission at
the successful CAS and restores it at publication. The native
implementation calls UnsafeCell::get and replaces an Option
through a raw pointer. Reuse the concurrent proof's exact
macro expansion with a typed raw permission, splitting replace
into one consuming read and one initializing write. Pin the
native replacement site, state layout and constructor so the
projection fails closed on changes. Disjointness of two
permissions to the same address needs a nonzero Option size.
Keep the existing PCell client for the general case.

### B622. Check raw Option movement under the successful claim

`python3 crates/verus-memory/check-owner.py --show slot` emits
a second SC client for the public AtomicSlot API. It initializes
caller-supplied uninitialized storage. The winner carries the
only initialized raw permission out of the CAS, reads the old
Option and writes the replacement before publishing the tag.
A second permission to this nonzero-sized location contradicts
raw-pointer disjointness. Controls remove the initializing write
and the disjointness argument. The correspondence from a stable
UnsafeCell address to the supplied storage and the lowering
of replace to a read and write remain premises. No raw
permission is assumed to survive a move of the containing slot.

### B623. Restore the losing lease without touching the payload

The leased swap uses the same raw movement as a winning CAS.
The SC client derives the swap pattern from the existing
exclusive lease proof. Encountering BUSY leaves the permission
with the earlier caller. A different occupancy takes the raw
permission temporarily, restores the original tag and returns
the rejected input without a payload read. The mismatch control
omits the disjointness proof on restoration. Each successful
path separately rejects a missing initialization.

### B624. Extend the raw projection to InlineQueue

The SC transport proof currently uses an exclusive PCell for
each slot. For a stable array, supply seven caller-owned raw
Option locations with uninitialized permissions instead. Keep
the exact public and leased exchange bodies, constructor loop,
reservation and rollback protocol. Check the exchange's old
and new values through tracked reads and writes. The raw
projection does not model the container moving while borrowed.

### B625. Project seven leased cells on raw Option permissions

`check-owner.py --show inline` generates the complete exclusive
queue client with seven caller-supplied locations. The constructor
removes one initialization right from the indexed map for each
cell. Both public CAS and lease paths consume the original Option
through its typed pointer before restoring an initialized
permission to the same location. Existing insertion, extraction
and close proofs operate on this representation. Two independent
controls omit each write. The shared mutation selector now checks
for exactly one eligible site per slot control.

### B626. Return raw storage for each retired inline value

An exclusive client takes the seven cells of an open or sealed
queue in physical order. For each cell it returns the old
Option and the uninitialized permission to the same address.
Swapping the initial two cells violates the position check.
The vector used to express the scan is proof scaffolding. Native
drop glue destroys the array in place. This client hands each
value to the caller and does not model payload destructor code.

### B627. Verify the active admission deque's observations

The mutex inbox checks length after insertion to decide whether
to clear the idle hint, and checks emptiness before stealing and
after a local claim. The existing link proof models initialization
by a separate struct literal. Move the production constructor
and observers beside the verified link writes and attach their
contracts directly. The sequence relation then supplies the
meaning of each observation without assuming the eventual
worker assignment of an entry. Allocation failure remains
outside the normal-return proof.

### B628. Tie clearing the idle hint and backlog to the stored length

The active admission client calls the same with_capacity
constructor and checks the first-insertion branch after push.
An owner pop observes more work exactly when its starting
sequence had at least two jobs. An unsuccessful steal may
still leave pinned jobs, so the destination check must observe
all entries. A control makes is_empty count only movable jobs.
These are decisions at the locked queue boundary. Extracting
the waiting waker does not require a first insertion. Actual
wake delivery and scheduling remain outside this proof.

### B629. Bound retained admission storage by the occupancy peak

The existing link partition accounts for both occupied and
vacant indices. Track the maximum queue length across arbitrary
bounded insertions, owner pops and steals. A returned cell must
be reused before extending the backing vector. Its initialized
length should therefore equal the historic peak, including
unsuccessful steals and churn around pinned entries. Reserved
capacity and allocator bytes require separate measurements.

### B630. Check bounded churn and the reserved backing pointer

A replay client records the observed depth after each command,
checks that the physical link count equals its running maximum,
and returns the samples witnessing that maximum. A negative
control changes the peak comparison. The native test reserves
seven cells, tries every initial mobility mask, steals all
movable entries and fills the holes before draining. Neither
the vector capacity nor the backing pointer may change.

### B631. Track one live link through finite interference

The fleet service proof reasons over abstract queue edits.
An executable storage client can instead track the selected
physical index under the actual push, pop and steal methods.
At every step its original payload must remain there until the
matching claim. Count only successful owner turns, bounded by
the starting position plus one. Appends and steals may occur
arbitrarily often in a finite prefix, then owner service must
continue. This gives no wall-clock guarantee.

### B632. Follow one selected payload to its claim

The client exercises submission and both removal policies.
It tracks the original cell as the live position shifts,
including when an unrelated hole is immediately recycled.
A matching claim returns the original payload, marks its
cell free and places that index at the free-list head.
The check rejects transferring responsibility to another
index even if both payloads compare equal. The bound counts
owner pops before or at the matched claim, including the
fallback owner service when no interfering commands remain.

### B633. Race claims and reservation movement under Loom

Two tests exercise the active link edits under Loom mutexes.
The first races theft with an owner removal and the reuse of a
hole next to a pinned job. The second races a pinned destination
arrival with theft across paired locks, using the runtime's
live-count transfer. The destination must either retain the
pin alone or account for a transferred job outside the queue.
The lock protocol here is a harness, not a claim that Loom
ran the full runtime. The admission note above also distinguishes
clearing an idle hint from extracting a waker.

### B634. Immediate refill with unrelated residents

The worker refill example starts with an empty logical queue.
A nonempty victim can have a stale backward link at the oldest
movable node. Reuse a claimed physical index before unrelated
residents leave and verify the survivor sequence plus the new
tail. This client can use the existing submission and removal
contracts without guessing a scheduler policy or using payload
equality to identify the removed element.

### B635. Reclassify the same index on refill

After a successful dispatch the free-list head is exactly the
claimed index. A subsequent submission consumes that head,
restores the previous free list, keeps the physical length
unchanged and appends the new payload after all survivors.
A movable replacement becomes the next theft target regardless
of the original classification. The control incorrectly pins
the replacement.

A native regression keeps the old box alive and submits an
equal-valued box into the same physical slot. It checks distinct
addresses, theft order and the pinned survivor in both mobility
cases, including the stale backward edge from the prior lifetime.

### B636. Follow any ready prefix through the active JoinSet

A JoinSet ready queue can contain first probes for pending
members ahead of a completed member. The generated Arena
projection already models an individual probe and a pair of
members. For a finite prefix with no intervening publication,
reuse that probe until the first completed member. Require
the exact key, owner and result, retirement of only that
generation, and the untouched ready suffix. Cooperative turns
and worker mutations between probes remain separate assumptions.

### B637. Retire only the first finished generation

Iterate the projected poll and Arena operations up to the
selected completion. Each pending member installs its own
observer once. Its key and owner survive removal of the later
result. The processed prefix, completed generation and untouched
suffix are distinguished by position and slot identity. A
mutation that treats the first probe as completed must fail.
These witnesses require a well-formed queue and normal callback
return. They do not establish a bound on worker scheduling.

### B638. Interleave a worker with the ready scan

A suspended member can finish before the next probe. Use the
projected worker settlement body after a pending head installs
its observer. The worker must append the key once, keep the
existing suffix in order, return its registration and preserve
every unrelated receipt. This is a serialized publication cut
between two cooperative polls, not an OS scheduling model.

### B639. Resume at the original completed member

The pending head now finishes between probes. It moves to
the tail behind a pre-existing completed member, shifting
the target position by one. Composition with the prefix
client checks the selected receipt, untouched suffix and
newly published tail with its own payload and owner. A
control uses the pre-publication position on resumption.

### B640. Re-enroll after a nonempty ready prefix

The source-backed insertion cut returns either the original
submission failure or a fresh key. Apply it to the exact
Arena left by prefix service before the suffix is drained.
The retired index may be reused when its generation can still
advance. Its old identity must fail both lookup modes, and
the successor probe must follow the existing queue suffix.

### B641. Keep the old key stale on success or rejection

A successful admission consumes the recycled index, restores
the original active set and free chain, and appends a distinct
generation. The rejected path returns the submission error,
retains the freed index and keeps the ready suffix unchanged.
The negative control substitutes the successor in the mutable
abort lookup. Terminal generations are excluded here and are
covered by the Arena retirement client.

### B642. Attach contracts to the active link edits

The active admission deque now shares construction and
observations directly. Its remaining macro emits the two
types, insertion, unlinking and endpoint selection without
substituting any operation. This makes it a candidate for
ordinary Rust declarations with attached contracts. Closed
specifications expose only the endpoint indices and shape
needed by the public methods. Keep the same production and
Loom edits and require both direct and transitive clients.

### B643. Replace the emission macro with ordinary methods

Production, Loom and Verus include the same Link and
AdmissionDeque declarations. The method contracts now sit
on push_back, unlink, pop_front and steal. No verifier-only
copy of the method signatures remains. The controls use
scripts/mutate.py to remove tail repair or append storage
instead of initializing the selected hole.

### B644. Use native Arena and Key declarations in the JoinSet proof

The Arena projection repeats the key fields, owner-local table
and length observations. Move those definitions and the identity
lookup into one production source shared by a standalone root
and the existing owner generator. Keep the iterator, identifier
acquisition and ghost free-chain arguments in the existing
generator. The new root can directly reject a lookup redirected
to the resident identity without changing verifier adapters.

### B645. Bind public key rejection to the actual table

The Arena root now imports the production declarations and
identity lookup. The existing owner generator uses those types
through its shared Arena root and no longer redefines their
fields, length, emptiness or index operation. One control
replaces the key's arena at native lookup. Another redirects
the generated get wrapper before dispatching to that lookup.
Both operations must reject cross-arena access.

### B646. Check borrows at the public Arena methods

The generated Arena methods lower the optional index and replace
mutable vector indexing with a verifier adapter. Move both borrows
into the existing shared declaration file. Express the mutable frame
using the value at the end of the loan, so a valid edit changes only
the selected payload. A rejected borrow must preserve the whole table.
Keep the generation and owner checks in the existing lookup.

### B647. Check both Arena accessors on native vectors

The public borrow methods now use a match on the checked key and
direct indexing in both builds. The generated owner client consumes
these contracts without substituting a vector adapter. Three negative
controls move to the production declaration file. They forge the key's
identity, redirect an immutable borrow to slot zero or redirect an
exclusive borrow to slot zero. Construction, filtered iteration,
insertion and retirement still use the owner projection. Thread
synchronization around the table remains a caller obligation.

### B648. Refine insertion without replacing the allocator call

The production allocator already has a cell-level contract.
Lift that effect through the public insertion method and reuse
one proof of its free-chain and live-set consequences for both
the standalone allocator and the JoinSet client. The proof can
cover a vacant slot or a vector append on normal return. Resource
exhaustion and unwinding remain outside the contract.

### B649. Connect JoinSet admissions to the returned production key

The public method checks the length change, exact key, free-list head
and physical vector effect in one contract. A common lemma derives
preservation of stale generations, unrelated slots and occupancy from
that effect. JoinSet now passes its handle through the native method,
then applies the lemma. The two direct mutations return a key with
the wrong owner or omit the length increment.

### B650. Derive generation retirement from native removal

The removed cell already records the prior value and generation.
Specify its effect on the owner's vector, list head and count, then
derive live-set removal, free-list shape and expiration with the same
lemma as the standalone slice client. Invalid keys must leave the
entire arena unchanged. No modeled destructor or callback is needed
because ownership of the removed value returns to the caller.

### B651. Reuse the checked retirement path at every owner

The live-set clients now wrap the public insertion and removal
methods in the standalone Arena key root. This includes the JoinSet
and slab resident clients. The generator retains only the counter
and filtered iterator adapters for the table. Two production controls
omit the length debit or recycle the wrong index. The latter must fail
even though the correct payload was extracted.

### B652. Construct each arena using the granted identity

The process-local counter and exhaustion panic require an adapter.
The table itself can be created by one ordinary function shared
with the verifier. Check the exact granted identifier and the
initially empty free list, length and vector there. This isolates
the counter adapter from any choice of table layout.

### B653. Bind occupied values to the production selector

The public iterator now passes a checked selector to filter_map.
The projection wraps that same function in a closure to expose its
postcondition to the iterator specification. It still collects the
result for the ordering proof. One direct mutation suppresses a live
slot, another starts an empty table with a bogus free head. The
adapter controls check forwarding of the granted identifier and
retention of selected values. The process-global counter, its
exhaustion panic and the iterator adapter remain explicit boundaries.

### B654. Exhaust a ready queue whose probes are all pending

The prefix proof for a completed member stops at a selected result.
A JoinSet can also reach an empty queue with live handles still held.
Under the same serialized scan assumption, check the whole initial
sequence, arm every pending observer exactly once and preserve all
member payloads. Then model parent withdrawal before or after an
arbitrary child's completion using the existing registered-waiter
adapter. Waker execution, progress of the child and OS scheduling
remain separate obligations.

### B655. Settle completion following an exhausted scan

The client starts with any nonempty sequence of queued probes that
all return pending. A worker holds a key from any original position.
After the scan registers a parent, a withdrawal can precede or follow
the worker's completion. Exactly one side receives the parent token.
The next scan recovers the original handle and completed output,
expires that generation and leaves the completion queue empty.
Controls stop the scan early or lose the registered withdrawal.
A completion concurrent with the scan itself remains covered only
by the separate prefix examples, not by this quiescent-scan client.

### B656. Check a completion on either side of each pending probe

A worker can finish while the parent scans an initially pending
batch. Split that scan at any prefix length, including zero and
the full queue. The selected child has a registered observer exactly
when the scan already passed it. Check that completion either appends
the key or retains its current position, and that rechecking the
ready queue then returns the completed value. This is one worker
completion during a scan, with no other concurrent event.

### B657. Check delivery at a budget boundary on the actual worker

The new client derives queue membership from a prefix of any size
and checks the number of probes remaining until a completion at
any original position. A negative control changes the callback's
position to the front even when unprobed peers remain. The native
JoinSet test exhausts the cooperative budget after zero, four or
eight probes, drops that join, then completes one member. An
eight-slot worker must accept and run a later job before the next
join starts. That join must return exactly the selected key and
payload, and the remaining keys must retire exactly once.
