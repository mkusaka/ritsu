# 0033 Storage types without a user

**Question.** What happens to types of verus-memory that the runtime does not use?

Checked with a search of the runtime and protocol crates at a6be6e51. They use only
`Arena`, `AdmissionDeque`, the ticket word and the one-shot slot.

| Type | Measured against | Result | Source |
| --- | --- | --- | --- |
| BoxQueue | concurrent-queue | Slower median in all three tests | [storage](../../perf/queue.csv) |
| InlineQueue, IndexQueue, AtomicSlot | Their earlier versions and references | Part of the deleted atomic workers. InlineQueue is listed as slower | [results](../../perf/slot_roundtrip.csv) |
| ConcurrentSlab, ShardedSlab | Mutex and HashMap with Arc | 2,092 against 1,578 µs | [storage](../../perf/storage.csv) |
| Strong, and its form with weak handles | Arc | [Clone and drop](../../perf/storage.csv) about equal. An upgrade of a weak handle takes 14.45 against 4.51 ns | [storage](../../perf/weak.csv) |
| StealDeque | VecDeque | Trails it away from the ends. Replaced by 0030 | [storage](../../perf/steal_distance.csv) |
| TimingWheel | BTreeMap | See 0018 | [time](../time.md#storage) |

**Decision.** Keep them until the prototype decides, because BoxQueue and Strong may fit
it (stated afterwards, 2026-12-27). No new proofs for them. Then delete the types that
[neither design uses](../plan.md#direction-from-2026-12-27).

**Why they were built.** The first [plan](../plan.md#parallel-work-and-integration-order)
had storage as its own track, beside the runtime. A result to keep the reference was
allowed from the start.

**Superseded by the storage cleanup.** At `81b3c832` neither task core used these
implementations. Removing them now retires nine unsafe allowances and
keeps the shared proof inputs listed in [storage](../storage.md).
