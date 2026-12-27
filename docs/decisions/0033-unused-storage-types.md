# 0033 Storage types without a user

**Question.** What happens to types of verus-memory that the runtime does not use?

Checked with a search of the runtime and protocol crates at a6be6e51. They use only
`Arena`, `AdmissionDeque`, the ticket word and the one-shot slot.

| Type | Measured against | Result | Source |
| --- | --- | --- | --- |
| BoxQueue | concurrent-queue | Slower median in all three tests | [storage](../storage.md#comparison) |
| InlineQueue, IndexQueue, AtomicSlot | Their earlier versions and references | Part of the deleted atomic workers. InlineQueue is listed as slower | [ledger](../p0.md#b-storage-and-lifetime) |
| ConcurrentSlab, ShardedSlab | Mutex and HashMap with Arc | 2,092 against 1,578 µs | [storage](../storage.md#storage-and-admission-comparisons) |
| Strong, and its form with weak handles | Arc | [Clone and drop](../storage.md#storage-and-admission-comparisons) about equal. An upgrade of a weak handle takes 14.45 against 4.51 ns | [storage](../storage.md#optional-weak-ownership) |
| StealDeque | VecDeque | Trails it away from the ends. Replaced by 0030 | [storage](../storage.md#b92-move-the-shorter-side-when-stealing) |
| TimingWheel | BTreeMap | See 0018 | [time](../time.md#storage) |

**Decision.** Keep them until the prototype decides, because BoxQueue and Strong may fit
it (stated afterwards, 2026-12-27). No new proofs for them. Then delete the types that
[neither design uses](../plan.md#direction-from-2026-12-27).

**Why they were built.** The first [plan](../plan.md#parallel-work-and-integration-order)
had storage as its own track, beside the runtime. A result to keep the reference was
allowed from the start.

**Cost.** The page on [storage](../storage.md) has 7,208 lines, most of them about these
types. So are 9 of the 12 pieces of unsafe code in the [inventory](../unsafe-sites.txt).

**What would change it.** A user in the prototype, or a separate release of the library.
The [assessment](../verus-layer.md#reuse-by-another-project) calls some of them reusable.
