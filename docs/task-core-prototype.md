# Prototype of the task core

Results of [ritsu-core-proto](../crates/ritsu-core-proto), a separate crate that no
other crate uses. The [requirements](task-core.md) and their limits were fixed before.
The owner decides on these results.

## Task and its word

A task is one `Arc` with [one atomic word](../crates/ritsu-core-proto/src/state.rs), the
future or its output, the waker of the handle and a header of the scheduler. The
execution right is a value, `Runnable`. It exists while the task is queued or running.
Whoever sets the first of these two bits creates it, and dropping it cancels the task.

Each change of the word is one read-modify-write operation that cannot fail. There is
no loop that tries again, and no lock.

| Invariant | State | How |
| --- | --- | --- |
| 1, one right to poll or destroy | Proved for any number of threads | The right is a linear value that owns the memory of the future |
| 2, an accepted wake leads to a poll or the end | Proved up to the queue: a holder cannot give the right up while a wake is pending | The queue has to be proved separately. Visibility comes from Loom |
| 3, one end, one destruction, one receiver of the output | Proved | The same linear value goes to the handle or to the one who finishes |
| Waker of the handle has one owner | Proved | As above |

The [proof](../crates/ritsu-core-proto/proofs/task_state.rs) has 52 checked items. It uses
the constants and decisions of the production file. **Not covered:**

| Part | Why | Instead |
| --- | --- | --- |
| Bodies of run, finish, join and detach | The proof mirrors them, the text is not shared. Provable, if the module of the task is written with permissions | Histories, Loom |
| Weak memory | The proof assumes sequential consistency. All changes are acquire and release operations on one word, so an iRC11 version looks possible | Loom. Each ordering that was weakened made it fail |
| Pinning, aliasing, unwinding, the count of `Arc` | Verus has no model of them | Miri with both borrow models |
| A right that is forgotten | Values in Verus may be dropped | `Drop` of `Runnable` |

### Do the checks find faults?

| Fault | Histories | Loom | Verus |
| --- | --- | --- | --- |
| A wake during a poll is not queued | found | found | found |
| Pause also clears the wake | found | found | found |
| A wake during a poll makes a second right | found | found | found |
| The handle writes the waker without taking it back | | found | |
| Each of the four orderings weakened to relaxed | | found, all four | |
| Abort is ignored | found | | found |
| Output dropped although the handle wants it | found | found | found |

### Unsafe code and its alternatives

All unsafe code is in [task.rs](../crates/ritsu-core-proto/src/task.rs) behind a written
contract. The variants share the source and are chosen when the crate is built.

| Variant | Unsafe operations | Allocations on Linux, macOS |
| --- | --- | --- |
| Cells without a check, the default | 13 blocks and one `Sync`: 11 accesses to a cell, one pointer, one pin | 1, 1 |
| `checked-cells`: a mutex that is only tried, a conflict ends the process | 1, the pin | 1, 3 |
| `boxed-futures`: also a box for the future | None | 2, 4 |

macOS allocates each mutex on first use. The Linux numbers of the last two variants are
derived and will be measured with the benchmark.
