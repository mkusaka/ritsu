# Storage, reclamation and generic delivery

These components live in verus-memory. Only the admission deque is intended
for immediate use in Ritsu workers. No normal library dependency was added.

## Contracts and trust boundaries

| Component | Implementation and contract | Evidence and open work |
| --- | --- | --- |
| [Ring](../crates/verus-memory/src/deque.rs) | Fixed-capacity, single-owner FIFO. All positions usable. A full or zero-capacity push returns its element. | Shared offset translation, payload placement and destructive removal verified. Compare wrapped histories to the standard deque. Full sequence refinement remains open. |
| StealDeque | Growable ring. The owner pops oldest first. A thief takes the newest matching job while retaining all other relative order. No mutation until the predicate succeeds. | Stealing from the middle costs linear time. The specialized worker implementation below avoids this scan. The queue and reservation must transfer under paired locks. Neither locking nor scheduling fairness follows from the ring proof. |
| AdmissionDeque | A single vector contains doubly linked FIFO indices, reusable slots and a backward chain of movable jobs. The runtime owner pops the oldest job. A thief takes the newest movable job in constant time. | The shared successor decision and its projection onto the movable subsequence are verified. The full link invariant and paired locking are still trusted. Tests compare 100,000 operations with VecDeque under reuse. |
| [Arena](../crates/verus-memory/src/storage.rs) | Arena ID, index and generation name a value. An exhausted generation retires its index permanently. Process-local arena identifiers never wrap. | Shared advance and comparison bodies verified. Tests cover foreign keys, stale removal and max generation. The free-list invariant and memory allocation remain trusted. |
| [ConcurrentSlab](../crates/verus-memory/src/slab.rs) | A mutex serializes insertion, acquisition and retirement. Retirement revokes admission. Existing leases may be cloned. Reclamation needs retirement and the last release. | The logical reference count controls index recycling. Standard Arc protects allocation lifetime. This is not a drop-in replacement for Arc. Loom runs real clone and retirement paths. Full physical memory refinement remains open. |
| [BoxQueue](../crates/verus-memory/src/box_queue.rs) | Seven-cell MPMC handoff for arbitrary owned boxes. No allocation in push or pop. Contended return semantics below. | Mask decisions and one-item handoff checked with Verus. Miri runs the unsafe boundary. Loom explores competing producers and consumers. General histories and weak memory refinement remain open. |

### Reference counts

An admission holds one reference. Acquire and clone run a checked Relaxed
CAS loop. An existing reference or the arena lock protects acquisition.
Every drop and retirement performs a checked AcqRel decrement. Only the
thread observing one previous reference can recycle the index. A lease
keeps its arena alive. Dropping the final arena releases non-retired
values as well. Payload destructors execute outside the mutex. Keeping
one lease may retain unrelated storage. This policy trades retention for
a simple lifetime argument. There is no bound on how long a user keeps a
lease.

### Box ownership and progress

The reservation word has one bit per slot. Successful CAS claims a free
cell. Ownership moves from Box into a private atomic pointer. Publication
linearizes at the append CAS on the separate [ticket FIFO](queue.md).
The receive CAS removes that index, its owner destructively exchanges the
pointer for null, then releases the bit. The ticket FIFO never contains an
index twice. Its outstanding indices are distinct from reserved, claimed
and free indices. These partition properties are assumptions of the
single-transfer proof.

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

## Reproduction

Run from the repository root. The two controls remove a claim or reuse
a generation. CI must see the specific postconditions fail.

```sh
bash crates/verus-memory/check-controls.sh
cargo +stable nextest run --locked -p verus-memory
cargo +ohm nextest run --locked -p verus-memory
bash scripts/memory.sh
cargo +nightly miri test --locked -p verus-memory --test box_queue --test storage
cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin queue
cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin storage
```

The storage harness verified nine items and the queue harness seventeen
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
| Ring enqueue and drain vs VecDeque | 82 (82–109) | 80 (80–83) |
| Newest eligible steals and owner drain vs VecDeque | 180 (180–197) | 207 (205–244) |
| Arena insert/remove vs HashMap | 378 (348–543) | 693 (663–2,403) |
| Slab insert/acquire/retire vs Mutex<HashMap> with Arc | 1,737 (1,722–2,521) | 1,659 (1,649–1,799) |
| Lease clone/drop vs Arc | 451 (433–472) | 136 (118–221) |

The [original predicate-based scan](../perf/storage-before.csv) measured
506 microseconds vs 227 for VecDeque at one movable job in four. The
worker now uses AdmissionDeque. Push records the movable flag at admission.
Each transfer reuses the same index storage and removes a link without
shifting payloads. A backward link at the bottom of the chain can refer
to a reused index. [after_removal](../crates/verus-memory/proofs/admission.rs)
ignores that link when the movable count reaches zero. There are no
sequence numbers to wrap. Extra link fields increase bytes per entry.
These figures exclude the worker mutex, executor dispatch and wake costs.
The slab stays opt-in given the extra logical counts and arena ownership
in the lease clone path.
