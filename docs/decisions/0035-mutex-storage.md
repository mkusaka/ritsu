# 0035 Where a mutex keeps its value

**Question.** How does a guard reach the protected value?

| Option | Lock path | Other effects |
| --- | --- | --- |
| Move it into the guard and back | Grows with the size | Large futures. A forgotten guard loses the value |
| UnsafeCell | Constant | No allocation, three unsafe sites |
| Box in the slot | Constant | One allocation for each mutex, safe code |

**What was tried.** All three were built. Median ns, from
[primitives](../primitives.md#mutex-value-storage):

| Case | Moved | UnsafeCell | Boxed |
| --- | ---: | ---: | ---: |
| Lock without contention, 8 bytes | 21 | 21 | 21 |
| Lock without contention, 1 KiB | 79 | 21 | 21 |
| Handoff, 64 KiB | 12,405 | 78 | 88 |
| Create and drop, 8 bytes | 5 | 5 | 16 |

**Decision.** The box, since [37a81ac6](https://github.com/mkusaka/ritsu/commit/37a81ac6).

**Why.** Up to 1 KiB the cell and the box do not differ on the lock paths. Locks are
usually built once. Saving about 11 ns there does not justify unsafe code.

**Sources disagree.** The [first prototype](../in-place.md#local-timing) found the box
faster even for 8 bytes, 9 against 12 ns, and a handoff at 45 against 70 ns. The later
comparison found no difference. Hosts and code differ.

**What would change it.** A workload that creates mutexes on a hot path.
