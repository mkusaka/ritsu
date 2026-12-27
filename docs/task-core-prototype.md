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
| Bodies of run, finish, join and detach | The proof mirrors them, the text is not shared yet, see [below](#contracts-on-the-production-bodies) | Histories, Loom |
| Weak memory | The proof assumes sequential consistency, so every operation is SeqCst, see [below](#memory-orderings) | Loom finds each ordering that is weakened to relaxed |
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

### Memory orderings

**All operations on the word are SeqCst.** The proof then covers what runs. Weaker ones
save nothing. Counted with rustc 1.101.0 -O for wake, begin, pause, finish, detach and
the load in join:

| Target | SeqCst against acquire and release | Relaxed |
| --- | --- | --- |
| x86-64 | The same instructions for all six | The same number |
| arm64 with LSE, as on Apple | The same for the five updates. The load is ldar instead of ldapr | The same number |
| arm64 without LSE | As above | The same number |

So no iRC11 proof is planned for this word.

### Contracts on the production bodies

Before adoption the contracts have to move to the production functions, or the two texts
drift apart. A pilot attached one to `detach` as a plain function that contains its two
unsafe blocks. The permission for each block is a ghost argument, and Verus rejected a
version that touched the waker without owning it.

| Part | Contract on the production text |
| --- | --- |
| begin, pause, finish, join, detach | Possible, with `verus_spec(with ..)`. `scripts/tcb.py` has to allow `proof_with!`, and each function needs a file that the proof can include |
| run | Its control flow is possible. The poll itself stays one trusted call, because Verus has no `Future`, `Pin` or `catch_unwind` |
| The access through `UnsafeCell` and the atomic operation | Trusted. They stand for the `PCell` and `PAtomicU32` of Verus, two functions of a few lines |
| A leak | Not found by this kind of proof, because permissions may be dropped. Miri finds it |

### Stale wakers

A waker keeps the memory of its task, although the future itself is destroyed at the end.
A future above 2,048 bytes therefore gets an allocation of its own. Bytes that one
forgotten waker keeps after the end:

| Bytes held across the await | Kept, default | Kept with `boxed-futures` on Linux |
| ---: | ---: | ---: |
| 16 | 112 | Header only |
| 1,024 | 1,120 | Header only |
| 16,384 | 80 | Header only |

So the worst case is about 2.1 KB for each waker, instead of the size of the future. The
limit of 2,048 is a judgement. How long wakers stay behind depends on the
driver and the channels, and is examined with them.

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

**Rule, fixed on 2026-12-27 before any time was measured.** The variant with one unsafe
operation wins if it costs less than about 3% in the server load and 10% in spawn and
join. All three variants stay until then.
