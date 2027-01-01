# Prototype of the task core

**[Report for the decision](task-core-report.md).** Results of [ritsu-core-proto](../crates/ritsu-core-proto), a separate crate that no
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
| The pin of the future in its cell, aliasing, unwinding, the count of `Arc` | Verus cannot check them, see [pins in Verus](#pins-in-verus) | Miri with both borrow models |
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

Verus reads [rights.rs](../crates/ritsu-core-proto/src/task/rights.rs) and
[state.rs](../crates/ritsu-core-proto/src/state.rs) as they are compiled. So the functions that hand
out access cannot drift away from their [proof](../crates/ritsu-core-proto/proofs/task_rights.rs).

| Part | State |
| --- | --- |
| begin, pause, finish, reclaim, arm, detach and the side of the handle | Proved on the production text |
| Wakes, values that are handed over, one destruction | Proved on a [transcript](../crates/ritsu-core-proto/proofs/task_state.rs) |
| run | Trusted. Verus refuses the pin into the cell of the task and has no contract for `catch_unwind`, see [pins in Verus](#pins-in-verus) |
| A right that is lost | Accepted by the proof unless a contract says who gets it, because permissions may be dropped. Then a task hangs or leaks, and the histories find it. For the waker of the handle the contracts say it, see below |

**A waker was left behind until 2026-12-29.** If a task ended while its handle was about to wait, `arm` returned the output and said nothing of the waker, which
stayed in the cell. The same happened after a waker whose `clone` had panicked. It was dropped with the memory of the task, in a worker that had already taken the
next one, so a destructor that blocks hid that one. A [test with hostile wakers](../crates/ritsu-core-proto/tests/hostile_shuttle.rs) found the first way, and reading
the second. Now both contracts say that the handle gets its waker back unless the end has it, and
[no_waker_stays_behind_after_the_end](../crates/ritsu-core-proto/tests/rights.rs) checks five orders.

Eight faults in the production text were refused, such as an access after `finish` or a `begin` that
ignores RUNNING.

### Stale wakers

A waker keeps the memory of its task, although the future itself is destroyed at the end.
A future above 2,048 bytes therefore gets an allocation of its own. Bytes that one
forgotten waker keeps after the end:

| Bytes held across the await | Kept, default | Kept with `boxed-futures` on Linux |
| ---: | ---: | ---: |
| 16 | 112 | Header only |
| 1,024 | 1,120 | Header only |
| 16,384 | 80 | Header only |

So the worst case is about 2.1 KB for each waker, instead of the size of the future. **The same holds for the
output since 2026-12-29.** Before, only the size of the future was looked at, and a future of 32 bytes with an output of
64 KiB left 65,600 bytes, even if it was aborted. A [test](../crates/ritsu-core-proto/tests/task_cost.rs) varies both
sizes. The limit of 2,048 is a judgement. How long wakers stay behind depends on the
driver and the channels, and is examined with them.

### Unsafe code and its alternatives

**In use: typed rights.** Who may touch a cell of a task is a value. Three unsafe places
remain, but more than three places have to be trusted. This is the whole list for tasks:

| Trusted | What it has to do | Covered by |
| --- | --- | --- |
| The access and `Sync` in [cell.rs](../crates/ritsu-core-proto/src/task/cell.rs) | Give access to the cell that the right names | Verus proves that no two rights for a cell exist. That these lines do what their contract says: review, Miri, Loom |
| The atomic operations in [word.rs](../crates/ritsu-core-proto/src/task/word.rs) | Be the operation that their contract names | Review, Loom, Miri. No unsafe code |
| The projection of the pin in `run` | The future never moves, and nobody makes a shared reference to it | Miri with both models, and review. Verus refuses this pin, and has no model of aliasing, unwinding or leaks |
| The rest of [task.rs](../crates/ritsu-core-proto/src/task.rs) | Call the functions of rights.rs, with the task they belong to | The types. A wrong state or task ends the process. Histories, Loom |
| pin-project-lite, for local tasks | Project a pin without moving the future | Its own tests, and Miri on ours. Its macro contains unsafe code |
| The standard library: `Arc`, `Waker`, `Mutex`, `catch_unwind` | As documented | Trusted without a check of ours |
| Verus and its solver | Refuse a wrong proof | Faults that have to be refused |

Creators of an `Owned`, the value that allows access: `begin`, `finish`, `reclaim`, `arm`, `detach` and
`place` for the side of the handle. **All six are covered by the proof on their production text.**
The error that Miri found was one of aliasing, so no proof would have found it.

All but the typed rights were built, measured and [removed](#results).

| Variant | Unsafe places for tasks | Cost of the check |
| --- | ---: | --- |
| `plain-cells`, the first default | 13 blocks, one `Sync` | None |
| Typed rights | 3 | An exchange in place of an addition, and one comparison |
| `held-guards`: a right holds the guard of a mutex | 1, the pin | 4 lock pairs for a spawn and join |
| `checked-cells`: a mutex at each access | 1, the pin | 7 lock pairs |
| `boxed-futures` | 0 | The same, and a second allocation |

**A second try without unsafe code** was counted on 2026-12-29 and dropped at ef25a37a. The box with the
future is the right to poll it, so no access is checked. One mutex protects the rest, and the bookkeeping part of a finished
task serves the next one if `Arc::get_mut` shows that nobody else has it. Limits, fixed before: memory of a sleeping task
at most 1.10 of the present core, and only then times. All tests of the crate passed except those about the
unsafe files and one that demands a single allocation for a first task. Counts on Linux, x86-64, with callgrind:

| | Present | Safe | Ratio |
| --- | ---: | ---: | ---: |
| **Resident bytes of a small sleeping task** (`memory-trivial`) | 128 | 152 | **1.19** |
| The same with a timer (`memory-timer`) | 256 | 280 | 1.09 |
| Instructions for a spawn and join, one at a time | 1,862 | 2,211 | 1.19 |
| 1,000 at a time | 1,300 | 1,539 | 1.18 |
| Atomic operations for a spawn and join, one at a time | 32 | 35 | 1.09 |
| Instructions of a turn that wakes itself (`yield-1`) | 363 | 473 | 1.30 |
| Atomic operations of that turn | 7 | 10 | 1.43 |

- **It misses the limit by 11 bytes.** A second allocation needs a pointer with its type, 16 bytes, and the
  overhead of the allocator, at least 8. A future of 512 bytes adds only 4%.
- 8 of the bytes that it saved come from a list of tasks without a tag, which the present core could have as well.
- A turn needs three more atomic operations, because a mutex takes two where the word takes one.
- **No time was measured.** On macOS a mutex allocates, so the first use of each task costs more there.
- Unsafe code remains in the macro of pin-project-lite, which local tasks use too.

- **What the types rule out** is tested by programs that must not compile, in
  [tests/rights.rs](../crates/ritsu-core-proto/tests/rights.rs). `pause`, `finish` and `arm` take the right and
  end the access before they touch the word. The access is in a private field. Otherwise
  `mem::swap` could exchange the futures of two running tasks, and pausing one would leave access
  in the other.
- **What they cannot rule out** ends the process: `begin` in a wrong state, and a side of a handle
  used on another task. The latter is a comparison of addresses. Only a fault of this crate can
  cause it, because users never see a side.
- **Why `begin` is an exchange.** Its loop tries again when a wake, an abort or the handle changed
  another bit in between, so each retry means that one such operation succeeded. Nobody else can
  change QUEUED, RUNNING or DONE meanwhile, so a correct program is never stopped. A plain
  addition would do for a correct program. In a wrong state it would turn QUEUED and RUNNING into
  DONE, and others could take the output before the old value is checked.
- Machine code, arm64: 627 instructions for a spawn and join against 598 with plain cells.
  `finish` is the same, no path runs more atomic operations.

Local tasks keep their future in a table of the thread, with 2 allocations and no unsafe code of ours.
In the first complete runs they were slower than now, with 328 and 192 ns against 191 and 138. **Part of the
cause:** spawn, each wake and the end took the lock of the queue, although no other thread may
touch such a task. Now they use a queue of the worker without a lock, and only a wake from another
thread takes it.

#### Task cell comparison, 2027-01-02

**Keep typed rights.** Three sites are not a Rust minimum. Two compiled in one allocation
at the same rounded counts, but only by moving the Sync implementation. Neither safe
handoff passed the cost screen. The other single-allocation shortcut lost a destructor.
None went to server timing. These are independent, rejected experiments, not supported
build modes; do not apply their patches to a release or infer proof coverage for them.

**Control:** `24c3defc`, ordinary Send tasks. The three sites are not the whole safety
argument. `task/cell.rs:39–61` allows `Send` but not necessarily `Sync` payloads: it is
only the container that can be shared. `Owned::new` does not check uniqueness itself.
The callers in `task/rights.rs` grant access after Begin and end it before Pause or Finish;
`task/word.rs:25–43` supplies the SeqCst handoff. A waker aliases the Arc, not the future:
`task.rs:394–403` touches the word and schedules only on the idle edge. Neither a wake
nor cancellation during poll can acquire a second stage. Never turn that into a shared
reference to the stage to inspect its tag. `UnsafeCell` permits mutation through a shared
container, not two mutable references to the payload. A suspended future can still borrow
its own fields; the `!Unpin` case depends on Rust's pin and alias rules, not just the
address staying equal. See Rust 1.101 `core/src/marker.rs:920–933,1021–1034` and the
similar poll in Tokio 1.55.0 `runtime/task/core.rs:365–376`.

The Arc never unwraps the stage. Poll and clearing it have separate unwind boundaries
(`task.rs:180–196,358–370,454–466`). Assignment drops in place and installs Empty even
on unwind; only a finished output is moved out. The poll panic wins if drop also panics.
This is not protection from two panics during a single unwind. Nor is Finish the only
possible destructor: a detached task made directly with `task::new`, outside the runtime
roll, may lose its last waker while pending. The last Arc must then drop the live future
in place, possibly on another thread. See `the_last_waker_drops_an_unregistered_future_in_place`
in [task_history.rs](../crates/ritsu-core-proto/tests/task_history.rs). This review and
that test do not prove unwinding, provenance, Arc lifetime or eventual reclamation.

`a_mutable_self_borrow_survives_a_wake_and_worker_change` also keeps a real `&mut`
into a Send but non-Sync async state across a self-wake and resumes on another thread.
Both tests passed on the control under strict-provenance Miri with Stacked and Tree
Borrows. A rustc 1.101 `-O --emit=llvm-ir` probe incrementing field zero through
`&mut (u32, PhantomPinned)` lacked the `noalias` parameter attribute seen with
`&mut (u32, ())`. This is compiler evidence, not a guarantee for every `!Unpin` type.

**Screen fixed before running:** keep the public API, one ordinary allocation and the
existing correctness checks. Compare small sleeper bytes and task work with a 10% budget;
only a viable reduction in trusted code goes to free-host timing (10% task, 3% server).
Counts cannot pass a timing gate. One Linux ARM64 container on a development Mac,
official rustc 1.101.0 `4fe83d837`, Valgrind 3.24.0, `proto-lazy`. No elapsed times.
Use a fresh archive per arm, not an extra backend in the runtime. On Linux:

```sh
out=$(mktemp -d)
git archive d13c00e3 | tar -x -C "$out"
cd "$out"
# Apply one trial here, or none for the control.
CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=1.101.0 python3 perf/task-cell/count.py
cargo +1.101.0 test --locked -p ritsu-core-proto --no-fail-fast \
  --test task_history --test runtime --test task_cost -- --test-threads 1 --nocapture
```

[Counts](https://github.com/mkusaka/ritsu/blob/d13c00e3/perf/task-cell/count.py): live allocator bytes per trivial sleeper from
`counts memory proto`; median RSS growth over 999,000 tasks in three `bench` processes
(range in parentheses). Cold allocations from `spawn_and_join_costs` with its small test
header, not runtime RSS. Each work pair is **spawn-1 / yield-1**. Subtract 10,000 from
20,000 operations inside one worker. Ir includes userspace libraries; RMW counts only
executed read-modify-write instructions in the executable, not plain atomic loads,
stores or fences. Round to the nearest operation. A second control gave 2,130 / 394 Ir
and 32 / 7 RMW too. These are not the x86-64 binaries of 0165.

| Arm | Own unsafe sites | Live B | RSS B | Allocations | RMW | Ir |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Typed rights | 3 | 112.8 | 129.3 (129.1–129.3) | 1 | 32 / 7 | 2,130 / 394 |
| Concrete box | 2 | 120.8 | 144.7 (144.6–144.7) | 2 | 32 / 7 | 2,337 / 395 |
| Proof PCell (missed drop) | 1 | 112.8 | 128.7 (128.6–132.3) | 1 | 32 / 7 | 2,121 / 394 |
| Mutex take and restore | 0 | 136.8 | 161.7 (161.4–162.2) | 2 | 48 / 11 | 2,704 / 488 |
| AtomicCell pointer | 2 | 112.8 | 129.3 (128.7–130.4) | 1 | 32 / 7 | 2,130 / 394 |
| Atomic box take | 0 | 144.8 | 162.3 (161.8–162.4) | 2 | 45 / 9 | 2,607 / 419 |

**0454 — Box only the future.** `git apply perf/task-cell/boxed.patch`. Expected a
second allocation, ≥16 B more resident, unchanged RMW and ≤10% extra turn instructions.
The resident gap was 15.4 B, just below the prediction but **11.9%** above control.
`Pin<Box<F>>` moves without moving `F`; it needs no dyn metadata in the stage. Both
cell sites stay. Pin creation moves to std (`alloc/src/boxed.rs:2121`), not a new crate.
`task_cost` rejected two allocations (73 B versus 72 B requested); the other five tests,
23 runtime tests, two original histories, 11 rights tests and eight Loom tests passed.
No claim that boxing alone costs the three extra RMW of 0165.

**0455 — Compile the proof cell.** In the archive run `python3 perf/task-cell/pcell.py`,
then `cargo +1.101.0 fetch` both at the root and with `--manifest-path perf/baseline/Cargo.toml`
to resolve the experiment-only vstd dependency. This compiles the actual cell module
from `proofs/task_rights.rs:124–246`, retaining the real address comparison. Expected
erasure to leave the same work but not close the trust boundary. The first extraction
lacked the ghost `View` and replacing the model cell broke model builds. Keeping that
view and the instrumented model cells compiled on stable with unused ghost warnings.
Native counts were close, **not a demonstration of identical code**. The baseline lock
gained 15 packages. No production dependency changed.

The 23 runtime and six cost tests passed, but the last-waker test saw **zero drops
instead of one**. In [vstd at fb52791](https://github.com/verus-lang/verus/blob/fb52791/source/vstd/cell/pcell.rs#L44-L51),
`ManuallyDrop` suppresses implicit destruction. Four relevant unsafe sites are now in
vstd: unconditional Send and Sync, borrow and borrow_mut (lines 92–94, 163, 179).
Permissions are erased; ordinary Cargo does not check that the caller has one. The proof
transfers permissions, but does not recover one at final Arc release. `into_inner` would
also move a live pinned future. Require a verified in-place finalizer including abandoned
and unwind paths, not an assumed token. Reject even if timing were free.

**0456 — Take a concrete box under a short lock.** `git apply perf/task-cell/mutex.patch`.
Keep the word and rights. After Begin the runner replaces the stage with Empty and owns
the pinned box locally; no mutex spans a poll, user drop or waker callback. A racing wake
sets QUEUED while RUNNING prevents a second runner. On Pending put the box back **before**
Pause, so either the runner requeues or a later wake sees it. Cancellation, readiness and
panic instead consume it before publishing the result. Keeping the box just in the queue
entry misses the idle state: there is then no entry and any of many wakers may win.
Expected two allocations and >10% extra RMW. The allocation test failed (89 B requested);
the other five cost, 23 runtime, three history, 11 rights and eight Loom tests passed.
The price was 25% more resident memory and four extra RMW per turn, not a better 0165.

Count unsafe sites on the **native Send path**, not whole libraries or model substitutes.
The box relies on two std pin operations (creation above and reborrow at `core/src/pin.rs:1418`).
The mutex replaces our sharing and dereference with std's checked guard. In 1.101
`std/src/sync/poison/mutex.rs` the relevant sites are Send/Sync for Mutex, Sync for its
guard, unsafe lock body and guard constructor, mutable dereference and unlock on drop
(lines 238, 257, 297, 497, 725, 742, 750). These seven sites and the two pin sites are
not a transitive count of the allocator, platform lock or other shared dependencies.

**0457 — Move only Sync.** `git apply perf/task-cell/pointer.patch` adds a direct
experiment dependency on crossbeam-utils 0.8.23, already in both lockfiles. Predicted
no extra bytes or RMW; counts agree. The 23 runtime, three history and six cost tests
passed. `AtomicCell::as_ptr` is safe but gives no exclusive access. Nothing calls its
atomic update methods here. Three relevant unsafe sites in `src/atomic/atomic_cell.rs`
are the Send and Sync impls (47–48) and in-place drop (346–347); the raw borrow and
pin are still ours. The model keeps the original instrumented cell. This is a real
two-site, one-allocation build but **relocation, not a stronger invariant**. Do not add
a production dependency and a second model adapter for it.

**0458 — Lock-free future slot.** `git apply perf/task-cell/atomic.patch`. Same extra
experiment dependency as 0457. The runner takes `Option<Pin<Box<F>>>` out of an
`AtomicCell` and puts it back only on Pending, with exactly the wake rule of 0456.
A compile-time assertion requires a lock-free slot. No spin for an empty slot: that
would violate the right and aborts instead. This does not make the whole task lock-free.
Output and waker still use short mutex sections. Besides the box and mutex sites above,
count five in AtomicCell: the three of 0457 and the call and implementation of
`atomic_swap` (195, 1141). `store` swaps too because the box needs drop (171–174).
The model substitute uses a mutex, not evidence for the native exchange.

Predicted two allocations, ≥16 B extra resident, 9 turn RMW and >10% more spawn work.
The allocation test failed (97 B requested); the other five cost, 23 runtime and three
history tests passed. Compared with 0456, the turn saved two RMW but the dedicated slot
added eight live bytes. Compared with control, turn instructions rose only 6% but spawn
instructions rose 22% and RSS 26%. This beats 0165 on **turn RMW alone** (9 vs 10);
there is no claim of a cross-architecture speedup.

**What would remove the remaining trust?** A shared address, an exclusive borrow and
pinning through destruction are three different requirements. With today's layout the
future shares an Arc with arbitrary wakers and the handle. `Pin<Arc<dyn …>>` preserves
an address but does not yield `Pin<&mut …>`; `Arc::get_mut` needs uniqueness even
against weak references. `pin-project-lite` 0.2.19 can project an already exclusive pin
(`src/lib.rs:1152–1160`), not create it from a shared Arc. `pin!` on a poll-local value
ends too early. Requiring `F: Unpin` would exclude ordinary async blocks.

Rust 1.101 compile probes: `SyncView` (formerly Exclusive) is stable and projects a
mutable pin, but needs one first; `&SyncView<T>` cannot yield `&mut T` (E0596).
`Pin<Arc<T>>::as_mut` failed (E0599). `UnsafePinned`, `SyncUnsafeCell`, `Mutex::data_ptr`
and `ThinBox` are unstable (E0658). Even `UnsafePinned` exposes raw access, not a checked
poll permit. A thin box still has to live somewhere. A small audited crate could hide
these sites, but must own the right constructors, handoff and final release too or it
merely exports the same assumptions.

The best case for paying for the safe box is that a future mistake in the word protocol
need not create aliased mutable references, and a forgotten waker retains less memory
after completion. That matters more than CPU. Yet 0165 was one design, not a lower
bound: the box alone did not increase turn RMW, and changing the handoff changed them
again. Reopen for a safe, pinned shared slot that checks or proves unique access and
in-place cleanup on **every** exit, or storage that amortizes the second allocation
without reusing an address still held by a waker. There is no evidence here that Rust
forbids such a design, or that stabilizing a raw pointer API alone would provide it.

### Pins in Verus

Tried with 0.2026.12.20.7c69201 on 2026-12-29:

| Shape | Result |
| --- | --- |
| `Pin::new_unchecked(&mut future)` with the future in a local variable, then `poll` | Verified. With `broadcast use vstd::std_specs::pin::group_pin_axioms` also that a ready value is the one that the future stands for. The claim that it is always ready is refused |
| The same with a future in a `PCell`, with or without an enum around it | Refused: "unable to check that the argument to `Pin::new_unchecked` obeys pinning restrictions" |
| The same with a future inside an enum in a local variable | Refused with the same words |
| `catch_unwind` | No contract, and none of the forms tried was accepted |

- **So polling can be proved, but not the pin into the cell of a task,** which is what `run` does. That stays with Miri and review.
- `Pin::new_unchecked` as the value of a variable skips the check altogether
  ([verus#3813](https://github.com/verus-lang/verus/issues/3813), open). So a proof that passes says nothing about a pin that is made that way.

## Scheduler

Each worker has one mutex around a FIFO of movable tasks, a FIFO of pinned ones that were woken
from outside and the list of the movable tasks that were spawned there. The pinned tasks that it
wakes itself are in a queue without a lock. See the rules at the top of
[runtime.rs](../crates/ritsu-core-proto/src/runtime.rs).

| Question | Choice |
| --- | --- |
| Spawn or wake on a worker | It stays there. A sleeper is called only if a task waits behind another one |
| Wake from outside | The workers in turn. The chosen one is woken if it sleeps |
| Search | Half of a queue, at most 32. Busy workers [even out](#results-of-the-third-round) longer queues. While one worker searches, no other is called |
| Long poll | Every worker looks at the others once in a millisecond. An idle one takes any waiting task, a busy one helps only a worker that is still in the same turn. One sleeper keeps this limit while anyone is awake, see [duty.rs](../crates/ritsu-core-proto/src/duty.rs) |
| Idle process | No periodic wakes. The watching sleeper has no limit while all sleep |
| End of a worker | It refuses new tasks, aborts those in its list and stays until its queue is empty and its pinned tasks are gone. Later wakes go to other workers, or destroy the task if none is left |
| Pinned against movable | They alternate |

No thread holds two locks of queues, and no code of a user runs under one. **No lost
wake:** a sleeper sets its bit and then looks into its queue under the lock, while a
waker queues under the lock and then reads the bit. Whoever has the lock second sees
the other.

| Case | Behaviour |
| --- | --- |
| `block_on` inside a task | The worker counts as blocked. What the inner future starts goes to all workers in turn, and others take the tasks of this one. With a single worker it can wait forever |
| Runtime dropped by its own task | The other workers end at once, and this one after that poll. See [shutdown](#shutdown) |
| Stuck worker at shutdown | Reported by number. The tasks in its queue end when it comes back |
| Thread-local values | They can change at each await of a movable task. Libraries that keep one across an await need `spawn_local` |

### Why the p99 with 1,000 connections was high

**Cause: a thief took at most 32 tasks.** With 1,000 busy connections a queue holds hundreds. One
worker ran dry, took 32, and was soon back. New events then went to the shorter queue and were served
before older ones in the longer queue. So some connections got more replies than others.

| Four hosts, six rounds, [run](https://github.com/mkusaka/ritsu/actions/runs/52149015627) | At most 32 | Half | Ritsu now |
| --- | ---: | ---: | ---: |
| Spread of the replies per connection | 6 to 10% | | 1 to 2% |
| p99 to Ritsu, 64 bytes, each host | 1.15, 1.11, 1.06, 1.18 | 1.10, 0.97, 1.02, 1.02 | |
| p99 to Ritsu, 16 KiB, each host | 1.31, 1.21, 1.15, 1.44 | 0.98, 1.04, 1.31, 1.13 | |

The most events of one wait, 32 or 1,024 in place of 128, changed nothing. A wait returns 6 to 9.
The number 32 came from a review and was never measured.

**The price is a longer lock.** A thief moves its half into a buffer under the lock of the victim,
and holds no second lock. Measured on a loaded Mac:

| Tasks that wait | Lock held, p50 |
| ---: | ---: |
| 1,000 | 0.58 µs |
| 10,000 | 6.3 µs, p90 6.7 |
| 100,000 | 63 µs |

A victim that queues or takes a task at that moment waits so long, once for each halving.
`a_long_queue_that_changes_can_be_stolen_from` runs both at the same time.

### One watcher that stays

At 5,000 requests/s the first version made 0.43 extra wakes for each reply: 0.25 were limits that ran
out, and 0.18 woke a sleeper to watch. A worker that had just fallen asleep counted as a watcher, so the
real one gave up its duty and was woken for it a millisecond later. Now one sleeper has the duty and keeps it
until it finds work. Others sleep without a limit at once. The [proof](../crates/ritsu-core-proto/proofs/watch.rs)
covers these rules for any number of workers and refuses wrong versions of them.

## Groups and supervisor

`JoinSet`, `TaskGroup`, `shield`, abort handles and supervised tasks have the names and the meaning
that they have in `ritsu`. Dropping a handle, a set or a group cancels its tasks.

| Part | Where the code is |
| --- | --- |
| Set and queue of a `JoinSet` | Shared with the present core, in [children.rs](../crates/ritsu/src/runtime/children.rs). [Proved](proof-coverage.md#children-of-a-joinset) for any handle that keeps its contract. That the one of this core does is only tested |
| Supervisor | That of `ritsu`. [supervise.rs](../crates/ritsu-core-proto/src/supervise.rs) starts its children as tasks and gives it the timers of this core |
| `TaskGroup`, `shield` | [group.rs](../crates/ritsu-core-proto/src/group.rs). A proof is bound to the text of the present `TaskGroup`, so that one did not move |
| Handles, `JoinError` | Of this core |

| Different from `ritsu` | Reason |
| --- | --- |
| A spawn into a set or a group returns no error | A spawn cannot fail here. After the end of the runtime the child is cancelled |
| `add` puts a task into a set or a group | It may have been started in a scope |
| No compact abort handle | A stale one keeps at most 2,150 bytes, because a future or an output above 2,048 bytes has an allocation of its own. A [test](../crates/ritsu-core-proto/tests/task_cost.rs) holds that |
| `add_spawned` is a function | The method of the supervisor takes the spawner of the present core |

A spawn and join needs one allocation, as before, and a pending child of a `JoinSet` one more, for its
waker. A child that has ended before its first look needs none.

The [specification](../crates/ritsu-core-proto/tests/group_check.rs) has no workers. Its clients run the
queued tasks themselves, because a check has to know when nothing else can happen. First seed that
finds a fault, `-` if none does:

| Fault | sequences | threads | Loom | Shuttle | Other test |
| --- | --- | --- | --- | --- | --- |
| An abort handle does nothing | 76 | 19 | - | 19 | groups.rs |
| A pending child gets no waker | 67 | 1 | 2 | 1 | groups.rs |
| A wait that is given up loses the output of a task that ends now | - | - | - | - | task_loom.rs |
| A wait that is given up keeps its waker | - | - | - | - | task_loom.rs, groups.rs |

## Scopes

A [scope](../crates/ritsu-core-proto/src/scope.rs) limits what one client has at a time: live tasks,
bytes and blocking jobs, and how long all of it may last. The application opens one for each client.

| Call | If there is no room |
| --- | --- |
| `Spawner::spawn` in a task of the scope | The task ends with `JoinError::Full` |
| `Scope::try_spawn` | The future comes back |
| `Scope::spawn_wait`, `Spawner::spawn_wait`, also of sets and groups, `shield` | Waits |
| `Scope::reserve` | Waits before the future is built |
| `Scope::charge`, `try_charge` | Waits for bytes, or returns None |
| `Scope::block` | Waits. The closure keeps its place until it has ended, also if nobody waits for it |

- **Strict order.** Nobody passes a call that waits, also if a smaller one would fit. So a large
  charge is served some day, and the price is that small ones wait behind it.
- **Without a limit** a spawn never fails or waits and has no atomic operation for it. On a worker it
  has one allocation of 80 bytes and four locks with its join. Before the groups it had 88 bytes.
- **A place costs a lock** when it is taken and one when it is given back. Before it was one atomic
  operation each, but that could not serve waiting calls in order.
- **A wait that was woken holds what it was given** until it is polled or dropped, as a permit of
  `Semaphore`. A `select!` that only keeps it holds up others.
- **A waiting task keeps its own place.** If all places belong to tasks that wait for another one,
  they wait forever. Leave room for the children.

| Not covered | Instead |
| --- | --- |
| A thread that a task starts itself, a closure on the threads for blocking work | Pass the `Scope` on and spawn with it |
| Memory that nobody charges | The protocol crates have to charge theirs, and none does yet |
| Hostile code. Whoever has a `Spawner` can open another scope | A process of its own |
| Reserved shares for classes of blocking work | The pools of `ritsu` have separate limits for files, names and other closures |

**The time limit.** At its end the scope closes, its tasks are aborted and end with `JoinError::Late`,
and whoever waits for room gets `NoRoom::Late`. `Scope::over` waits for that moment.

| Question | Answer |
| --- | --- |
| A task that computes without a pause, a blocking job | Goes on, because nothing can stop it. `Scope::overdue` names the task by the type of its future, `Scope::used` counts the job |
| A task that comes while the scope ends | One lock decides. Either it is refused or the end finds it |
| Many tasks | The scope is marked first. Then each turn stops or wakes 64 at most and gives way. The end of one task takes 1,960 instructions, with its own last turn, so 10,000 tasks take 20 million and no turn more than 125,000 |
| The end of the runtime before that | Not the end of the time. The tasks end with `Cancelled` |
| Aborted by hand just before the end | `Late`, if the future is destroyed after the end |
| Cost | One timer and 3 allocations for the scope, one entry in a list for each task. Without a time limit one test of a pointer, and only in a scope |

The [specification](../crates/ritsu-core-proto/tests/term_check.rs) covers the list and the mark, and a
[simulation](../crates/ritsu-core-proto/tests/scope_time.rs) the whole runtime in simulated time.
**It found a fault that was about to land:** a task that was refused before a worker had listed it
gave up place 0 at its end, which belonged to another task. The end of the runtime would never have
cancelled that one.

**A way out of the scope is closed.** A spawn inside of a `block_on` in a task, or into another
runtime, had no limit before, because the worker counts as outside there.

The line of units has a [specification](../crates/ritsu-core-proto/tests/room_check.rs) with calls of
different sizes. First seed that finds a fault, `-` if none does:

| Fault | sequences | threads | Loom | Shuttle |
| --- | --- | --- | --- | --- |
| A dropped wait keeps the units that it was given | 4 | 5 | 3 | 0 |
| A large call that leaves the line wakes nobody | 4 | 5 | 58 | 0 |
| Only one call is served when several fit | 184 | 5 | - | 5 |
| A small call passes a large one | 4 | 3 | 5 | 0 |
| No second look before a wait | - | - | 3 | 3 |
| The close wakes nobody | 9 | 1 | 14 | 1 |
| Units that come back wake nobody | 3 | 1 | 1 | 0 |
| A new waker does not replace the old one | - | - | - | - |

The harness polls each call with one waker, so the last one has a test in
[scopes.rs](../crates/ritsu-core-proto/tests/scopes.rs).

## A limit for the runtime

`Builder::limit` sets the most tasks at a time, from the spawn until the future is destroyed. It is off by default here. One counter
for all workers would be a line that everybody writes. So each worker keeps some free places in a word of its own, in
[room.rs](../crates/ritsu-core-proto/src/room.rs), which also has the rules.

| Call on a full runtime | Result |
| --- | --- |
| `spawn` | The task never starts and ends with `JoinError::Full` |
| `try_spawn` of a scope | The future comes back, and the place in the scope is free again |
| `spawn_wait`, `reserve` | Wait in strict order, first for the scope and then for the runtime. The end of either one ends the wait |
| `spawn_local`, `block_on` | Need no place |

- **How exact:** there are never more tasks. A spawn is refused only if at some moment of the call all places were taken or given to
  somebody who waits. Whoever has seen the end of a task finds its place free.
- **Tasks that all wait in `spawn_wait` wait for each other**, because each keeps its own place. The same holds for a scope.
- A supervised child that finds no place has failed. Its policy decides, and without `give_up_after` that is a new try after each pause.

| A task that a worker starts and awaits, arm64, one worker | Instructions |
| --- | ---: |
| Before | 1,927 |
| Without a limit | 1,947 |
| With a limit of 1,024 or 65,536 | 1,998 |

It allocates nothing for a task. With more workers only the calls that find their word empty or too full take the lock, at most one of 32 if
the limit is large enough. That is by the rules and not measured.

| Check | |
| --- | --- |
| The specification of a scope's units, also for a room whose parts keep units | Sequences, threads, Loom and Shuttle. Seven of nine wrong rules that were put in are refused |
| [room_loom.rs](../crates/ritsu-core-proto/tests/room_loom.rs) | The eighth: a refusal after two looks without comparing the returns. It needs a place that moves three times |
| A test in room.rs | The ninth, which only costs time: the words stay stopped after a wait |
| [limit.rs](../crates/ritsu-core-proto/tests/limit.rs) | Who takes and returns a place: ends, aborts, scopes, waits that are dropped, shutdown, a supervisor |

## Shutdown

The end of a runtime is that of a scope around all its tasks. The forms mean what they mean in `ritsu`.

| Form | What it does |
| --- | --- |
| `shutdown_graceful(grace, limit)` | Refuses new tasks, lets the others go on for the grace, then as the next one |
| `shutdown(limit)` | Refuses, cancels all tasks and waits until the workers have left and no task is listed. A worker still polling at the limit is reported, not interrupted. So is a task held by an [outside thread](task-core-shutdown.md). [Closing the driver](core-skipped-wakes.md#defects-found) lets a nested socket wait report closure and a timer continue on the process queue. |
| `shutdown_background()` | Refuses, cancels and waits for nothing |
| Drop of the runtime | As `shutdown` without a limit, but it does not wait for a thread outside that has a task in its hand |

- **Refused** is every spawn after the call has begun, also that of a running task and of a [local](../crates/ritsu-core-proto/src/local.rs)
  task. The handle ends with `JoinError::Closed`. `try_spawn` of a scope gives the future back, except if the shutdown begins during
  that call.
- **Waited for** is every task that was accepted, also if it has not begun, and every local task.
- On a worker of the same runtime `shutdown` waits for the other workers only, and `shutdown_graceful` panics.

**The steps.** The letters are in [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs). The rules are in
[closing.rs](../crates/ritsu-core-proto/src/closing.rs): each worker has a roll of the tasks that were spawned there and have not ended,
under the lock of its queue.

| Step | Who | What |
| --- | --- | --- |
| R1 to R4 | The caller | Say that the end has begun, let each roll refuse, close the line for places, wake every worker. R3 calls nobody itself |
| W1 | Each worker, once | Say that it has no local task. After it has seen R1 it refuses new ones. Its end does the same |
| F1, F2 | Whoever clears an ended task from a roll | Remove it under the lock. If the roll refuses and is empty now, ring after the lock |
| D | The caller, up to the grace | Look at one roll after another under the lock of the bell, and wait if one is not done |
| E1, E2 | The caller or a worker that sees E1 | Publish `Stopping`, repeat R1 to R3, then publish `Ending` and wake every worker |
| E3 | Each worker | Close its roll for good, cancel what is on it, 64 at a time, and destroy what is in its queue |
| E4 | The caller, up to the limit | Wait for the workers, then for their threads, then until everybody was told, and then until every roll is empty |

- **Once a roll was seen done, no task of a user is listed there any more.** So D needs no lock over all workers. Only work of the runtime
  itself can still come, which stops the tasks of a scope whose time ends during the grace. If D misses that, no task of a user is left either.
- R2 counts the list of each worker once under its lock. With very many tasks that worker stands still for that time.
- **All workers refuse before anything is cancelled.** A cancelled task gives its place back, and a spawn that waits would get it and start.
  A trial of `ritsu` on this core with the other order did that in 6 of 1,500 runs.
- **Several threads can end a runtime at once.** Each does all its steps itself.
- After a worker has seen E1 it begins no poll. So a worker that was left alone polls nothing after it comes back.

**A fault in the first version.** W1 was only in the loop of a worker. If one thread waited in D and another one cancelled the tasks, the workers
went to their end without W1, and the first thread waited forever. The simulation with two threads found it.

| Check | Covers |
| --- | --- |
| [closing_check.rs](../crates/ritsu-core-proto/tests/closing_check.rs) | The rolls and the bell against a specification: sequences, threads, Loom and Shuttle. Ten wrong rules that were put in are refused |
| [shutdown_shuttle.rs](../crates/ritsu-core-proto/tests/shutdown_shuttle.rs) | The whole runtime in simulated orders with threads that are held up: accepted tasks run to their end, two threads that shut down, a place of a cancelled task, a scope that ends during the grace, the end in the background |
| [shutdown.rs](../crates/ritsu-core-proto/tests/shutdown.rs) | The same with real threads, and stuck workers |
| [shutdown_compat.rs](../crates/ritsu-core-proto/tests/shutdown_compat.rs) | The cases of `ritsu` for a grace on the caller's own worker and a place whose waker blocks, including background shutdown |
| [blocking_wakers.rs](../crates/ritsu-core-proto/tests/blocking_wakers.rs) | [Code of a user can block](#code-of-a-user-can-block) |

### Descriptor waits at shutdown

- Graceful shutdown uses R1–R4, W1, F1/F2 and D. A task waiting for a read, write or connection stays on its roll until it ends. It may finish during D. A descriptor or `PollState` on its own is not a task and cannot prolong D.
- At the deadline E1/E2 refuse before cancellation. E3 drops the task's future, including a pending connection and its socket. E4 bounds the caller's wait, not the duration of a poll. Background shutdown uses E1/E2 and leaves E3 to the workers without D or E4. Neither form needs another shutdown step.
- Each [hand-written poll](../crates/ritsu-core-proto/src/source/polling.rs) keeps a ticket and its readiness table per waiting direction, not a runtime. Completion or cancellation leaves only that ticket. A driver close wakes both sides. On migration the old table loses the ticket before the new one gets it. An edge already dispatched may still wake the task.
- `into_inner` removes the first and all later registrations before handing back the nonblocking descriptor. A borrowed descriptor can be duplicated, so exposing it also opts into explicit kernel removal at drop. A stale state cannot cancel a ticket in a replacement table.

[Shared cases](../crates/ritsu-core-proto/tests/socket_builder.rs) check re-registration, waker replacement, cancellation of both directions and a started connect. `poll_state_outlives_the_driver` in [Shuttle](../crates/ritsu-core-proto/tests/runtime_shuttle.rs) races both edges with extraction, cancellation and background shutdown. These are tests and simulated schedules, not a proof of kernel delivery.

Compare the same scheduler on the base and candidate in CI. Require no extra allocations or bytes in `prototype-counts` (`spawn_join`), no extra system calls per `spawn_on_worker`, and no repeatable instruction increase for `spawn-inside-1`, `yield-1-task` or `ping-pong-1-worker` in `dissect` with `group=instructions`. Also compare `prototype-work` for existing sockets. The task and scheduler paths do not change; the cost of checking that a descriptor is still present needs the CI comparison.

### Earlier checks of the shutdown protocol

Rules that were broken on purpose, 20 in the runtime and ten in the list: each is noticed by a test. Two of them showed that a test was missing or too weak: the
order at the end of a task, and the wait until everybody was told. That a sleeping worker has to report is noticed only with real threads and not by the simulation.

| Instructions, arm64, one worker | Before | Now |
| --- | ---: | ---: |
| A turn of a task that wakes itself | 420 | 400 |
| A spawn on a worker and its join | 1,996 | 1,975 |

A spawn has no new step. The end of a task has one test more under a lock that it takes anyway, and a pointer for the calls that come last.
Both got shorter because rare branches are now calls of their own. A task still has 80 bytes.

Not covered:

- [What is proved of the shutdown, and what is not](task-core-shutdown.md).
- A poll that a worker has decided on before seeing E1 can still begin after the caller was told that this worker is left behind.
- A supervisor tries to start a failed child again as its policy says, until the grace is over. Stop it first.
- While the workers begin to refuse, one can refuse a spawn and another one still accept the next.

### Code of a user can block

A waker is code of a user, and so are its clone and every destructor. A review on 2026-12-29 found two places where something else waited for a
waker: `shutdown(5 ms)` took 1.5 s, and a result came 1.5 s late, each as long as an unrelated waker blocked. A search for more of the kind
and [programs with hostile code](checking.md) found the five rows after it. The last row came from an experiment with another driver.

| Place | Before | Now |
| --- | --- | --- |
| End of a task | Whoever got its place was called before the joiner | The joiner first, then who got the place, then the drop of an output that nobody wants. The place is free before the output can be seen, as before |
| Shutdown, places and timers | The caller and the last worker called those who waited | A thread of its own does, started only if somebody waits. So the caller keeps its limit, no worker counts as stuck because of a waker, and those who wait hear of the end also if all workers are stuck |
| Shutdown, threads | The caller joined them without a limit. The values of a thread can block in their destructor | With a limit another thread joins them |
| End of a scope's time | Those who waited for it were called in the timer, before the tasks were stopped | The tasks first. The calls are made in a task |
| A dropped permit, a dropped wait, the close of a scope | One place was given back or one line closed, its waiters called, and only then the next | All of them first, then the calls |
| Memory of an ended task | If a handle was polled just when the task ended, its waker was dropped with the memory. A worker did that with the next task in its hand | The handle gets its waker back, and nothing of a user is left there |
| A cancelled wait for a place or bytes | It dropped its own waker and then told whoever fits now | The other way round |
| Test clock | A waker was cloned under a lock that every turn takes | Cloned before |
| A socket that goes while its event is delivered | The worker had a reference of its own. If that was the last one, the waker of the other side was dropped before the wakes of the batch, and a panic there ended the worker | The worker takes the wakers under the lock of the table and has no reference. Whoever removes the socket drops the waker |

The functions that give something back return these calls as a [`Later`](../crates/ritsu-core-proto/src/task.rs), which the compiler does not
let the caller forget.

**What is left:** a joiner whose waker blocks holds up whoever gets the place of that task, because the result is what somebody asked for. The place
itself is free. The wakers of one such list are called one after another. If one blocks, those behind it wait. The same holds for the wakers of
one batch of events. If the thread for the calls cannot be started, the caller makes them.

## Budget

Each poll of a task may finish 64 operations. Then the next one yields, before it takes anything, and
the task goes behind all others. It is the [budget of `ritsu`](../crates/ritsu/src/coop.rs), with the
same limit and meaning. Without it a loop over messages, children or datagrams that are always there
holds a worker, and the others wait for help each time.

| Charged | Not charged |
| --- | --- |
| Channels, locks and `Semaphore` of `ritsu`, `join_next` of a set or group, waits for a scope, every result of a socket, a pipe or a signal, errors too | Timers, `CancellationToken`, awaiting a single handle, `try_` calls |

| Place | What happens |
| --- | --- |
| A turn of a worker | One write of a thread-local before it. Nothing is restored, because nothing polls around a turn |
| `block_on` | 64 units for each poll. A task around it gets the rest of its own back |
| Tasks that a worker destroys at its end | 64 units for each, because a destructor can poll as well |

A turn takes 403.7 instructions, 400.3 without this, on arm64 with a task that only wakes itself.
Allocations are the same. The code of the present
core is the same, instruction by instruction. [Tests](../crates/ritsu-core-proto/tests/budget.rs) use one worker. They
notice if any of the three resets is missing.

| Turns that the budget ended, reads and writes charged | |
| --- | ---: |
| 64 connections, one request at a time | 1 of 128,000 |
| 1,000 connections, one request at a time | 22 of 201,000, all in the loop that accepts them |
| One connection that sends 200,000 requests at once | 6,249 of 6,252, with 3 sleeps in all |

So a task that used up its units goes behind the others and does not wait in the kernel.

**Rule, fixed on 2026-12-28 before the count.** `prototype-work` with 64 and 1,000 busy connections and
64 bytes, the version directly before the budget and the one with it in turns in one job. In the
version with it, reads and writes are charged too. The budget lands if the system calls for each reply
grow by at most 1%, or by no more than the version before differs from itself.

[Result](https://github.com/mkusaka/ritsu/actions/runs/52296917791) on Linux: the rule is met. Each
value is the median of four runs. The last column is the largest of the four runs of the version
before, divided by the smallest.

| Host | Connections | Calls for each reply before | With the budget | Change | Before against itself |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 64 | 3.122 | 3.117 | -0.13% | 0.43% |
| 1 | 1,000 | 3.130 | 3.131 | +0.04% | 0.30% |
| 2 | 64 | 3.100 | 3.102 | +0.06% | 0.28% |
| 2 | 1,000 | 3.075 | 3.077 | +0.09% | 0.38% |

The counts come from a corrected `perf/baseline.py`. Before, the calls and the replies were counted in
different windows, which gave values below the two calls that a reply needs.

## Names, counters and the test clock

The features `diagnostics` and `test-clock` give the tasks of this core what they have in `ritsu`:
`instrument`, `snapshot` and `TestClock` are the same items. What the core adds is in
[probe.rs](../crates/ritsu-core-proto/src/probe.rs) and [time.rs](../crates/ritsu-core-proto/src/time.rs).

| Wanted | How |
| --- | --- |
| The name of what a stuck worker does | `Stuck::task_names`, the innermost future with `instrument` that it polls or destroys |
| The name of a task without `instrument` | The type of its future, always there, see [scopes](#scopes) |
| A clock that stands still | `clock.scope(future)` for one task, `time::run_until(&clock, &runtime, future)` for all tasks of a runtime |
| When the clock may jump | Only if no task is queued or runs, on any worker. A counter of these tasks exists only with the feature |

- `sleep`, `Monotonic` and the time limit of a scope go by the clock under which they were made. A sleep
  that was made outside takes the clock of its first poll, because `clock.scope(sleep(hour))` means that.
- Sockets, blocking jobs and threads outside look idle, as in `ritsu`. Hold the clock for that time.
- The look at busy workers goes by the real time.

Counted on arm64, one worker:

| | Before | Features off | Both on |
| --- | ---: | ---: | ---: |
| Instructions of a turn | 402.9 | 401.8 | 521 |
| Instructions of a spawn and join | 1,911 | 1,911 | 2,179 |
| Bytes of a task | 80 | 80 | 80 |

## Driver

One event queue for the runtime. One worker at a time waits in it, the others wait for
their own bell. A worker leaves that role before it runs a task. The rules are at the top of
[driver.rs](../crates/ritsu-core-proto/src/driver.rs).

### Driver A is dropped

A had one queue for each worker, and a source stayed where it was added. Run
[52127402797](https://github.com/mkusaka/ritsu/actions/runs/52127402797) with three hosts for each
group and five rounds, both with a look every millisecond. Ratios are medians to the
present core.

| Measurement | A | B |
| --- | ---: | ---: |
| 5,000 requests/s, p99 | 83 µs, 1.13 | 73 µs, 1.06 |
| 5,000 requests/s, CPU per reply | 16.5 µs, 1.17 | 16.9 µs, 1.20 |
| 64 busy connections, p99 | 293 µs, 1.05 | 339 µs, 1.17 |
| 1,000 busy connections, p99 | 5.3 ms, 1.24 | 5.2 ms, 1.04 |
| Beside a computing task, p99 | 122 µs, 0.98 | 87 µs, 0.70 |
| Beside a blocked worker, p99 | 1,167 µs | 73 µs |
| 20,000 requests/s on 64 connections, CPU per reply | 1.11 | 1.02 |

- A needs a rule for the events of a stuck worker, a second look into the queues of others and
  a repeated notification. B needs none of them. Two of the faults found so far existed in A only.
- A is better with 64 busy connections.

**What the p99 with 64 busy connections costs.** It is the shared event queue and not
moving tasks. Variant A with a delayed call moved 0.51 tasks for each reply and had a p99 of
286 µs, 0.99 of the present core. B moved 0.29 and had 339 µs. Tokio, which also shares one
queue, had 352 µs, and the present core 289 µs.

- **One call before a sleep.** A worker without tasks waits in the queue at once, without
  a look before.
- **One read before a sleep.** A short transfer means that nothing is left. The conditions
  are at the top of [source.rs](../crates/ritsu-core-proto/src/source.rs):

| Condition | Evidence |
| --- | --- |
| Plain read or write of a TCP stream, stated by the caller | epoll(7) allows it for streams and forbids it for datagrams and terminals. Tokio excludes pipes since #8593. A Unix stream stops at a passed descriptor (known from the kernel source, not tested) |
| Edge-triggered epoll or kqueue | Tokio issue 5866 |
| 0 < count < 1 GiB | The kernel caps longer calls, Tokio #8931 |
| For a read, count < 1 KiB | [Bulk uploads](#short-reads-of-a-bulk-upload) on new connections waited a round of the queue for each window |
| No end of the stream reported so far | Data and end can come in one edge. The simulation fails without this condition |
| No urgent data reported so far | tcp(7): a read stops at the mark |

Everything else reads until the kernel would block.

### Short reads of a bulk upload

The x64 screens of 74337928 had the p99 of the closed 1 MiB upload over WebSocket and TLS at 1.4 to
1.8 times the present core, with the same or a higher rate and no more CPU. All 30 paired rounds
on six hosts agree. Tokio was higher still.

- **Where.** The slow messages are the first four or five of each connection. Its receive window is
  still about 89 KiB then. The client refills it while the server decrypts, and the server took the
  short read at the end of the window as the end of the data. So the task went to the back of
  the queue behind 15 others, up to 12 times for one message. The present core reads again. Later
  messages need two turns in both cores.
- **Message 1** is the warm-up and is not in the p99. Messages 2 and 3 took up to 11 and 8 turns.
- **Why n matters.** A sample has 200 messages on 16 connections, so its p99 is the third slowest.

Trials in a Linux container on ARM64, 200 messages, seven rounds, one server CPU. The latency is
counted in MiB that the server took from all connections meanwhile, because the machine was
shared. This ranks variants and is not a timing.

| A short read ends the turn | p99 in MiB, shared / own queues | Turns of message 1 |
| --- | ---: | ---: |
| Present core | 18.6 to 19.1 | 2.3 to 2.5 |
| Always, as before | 30.6 to 32.4 / 29.8 | 8.1 to 9.6 |
| Never | 20.2 / 19.1 | 2.2 |
| Below 4 KiB | 27.0 / 25.7 | 2.9 to 3.0 |
| Below 1 KiB, chosen | 19.7 / 19.4 | 2.6 |

Also ranking only: on the same machine when it was quiet, the p99 in time was 1.70 and 1.90 times the present core before
and 0.97 and 0.96 after, for WebSocket without TLS 1.47 and 1.34 before and 0.95 and 0.96 after.
The final build has the counts of the last row.

About one window in 18 still ends with a read below 1 KiB and so with the turn (inferred from the read
of 18 KiB). From the code, not tested here: the budget of 64 units ends a turn whose peer never
stops, as in the present core. Receives for each request, 16
connections, under strace, in present / before / after:

| Request and reply | 64 bytes | 16 KiB |
| --- | ---: | ---: |
| WebSocket over TLS | 2.7 / 1.0 / 1.0 | 3.0 / 1.0 / 2.0 |
| HTTP/1.1 | 2.8 / 1.0 / 1.0 | 5.0 / 3.0 / 3.0 |
| HTTP/2 | 1.0 / 1.0 / 1.0 | 4.0 / 3.0 / 3.0 |

So the cell to watch in the next screen is WebSocket over TLS with 16 KiB.

### Timers

| System | What ends the wait | An earlier timer is added while somebody waits |
| --- | --- | --- |
| Linux | A timerfd in the event queue | The registering thread checks the alarm under its lock and moves it only if needed |
| macOS | The timeout of kevent | The registering thread requests a token for the waiter to scan again |

In the worker pool, [every new store minimum](core-timers-proof.md#why-every-new-store-minimum-checks-the-waiter) checks for another worker holding the queue role, even if a different store appeared to have an earlier timer.

- **Why a timerfd:** epoll_wait counts milliseconds. epoll_pwait2 has the slack of all timeouts, and
  rustix chooses between the two when it is built, so there is no fallback for old kernels.
  Above all, neither can be shortened while a thread waits.
- **On macOS** a kqueue has timers that any thread could move. On a busy Mac they ended about 4 ms
  late for waits from 100 ms to 1 s, and the timeout 1 ms.
- **The bell of a worker** is a kqueue without sources on macOS, so it costs one descriptor for each
  worker. A condition variable with a limit ended up to 160 ms late on
  [macos-15](driver.md#timed-waits-outside-of-the-driver), and the watcher has a limit of 1 ms. Linux
  keeps the condition variable.
- **An alarm that is set earlier stays.** A server cancels nearly all of its timeouts, so it makes
  one call for each length of a timeout and not one for each request.
- The limit of the watcher stays a timeout of epoll_wait, which is precise enough for it.
- **Trap:** setting a timerfd again forgets that it went off. A waiter that read the first timer before
  could so replace an alarm that another thread had just set and that had passed. So the first
  timer is read [under the lock of the alarm](../crates/ritsu-core-proto/src/sys/alarm.rs).
  [Loom](../crates/ritsu-core-proto/tests/alarm_loom.rs) finds the version without that. The simulation
  did not in 4,500 runs. It uses an alarm that moves in half of its runs.

[Run 52163820374](https://github.com/mkusaka/ritsu/actions/runs/52163820374), one runner for each
system, two workers. How late a sleep of a task ended, median / most, with the helper that is
called and without (`lazy-role`). The last two columns are the calls alone, beside the default.

| Sleep | macos-15 | macos-15, lazy | ubuntu-24.04 | Linux, lazy | ppoll, slack as epoll_pwait2 | epoll_wait |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 µs | 0.08 / 3.0 ms | 0.03 / 0.9 ms | 19 / 1,857 µs | 16 / 33 µs | 58 / 102 µs | 961 / 1,109 µs |
| 1 ms | 0.5 / 3.0 ms | 0.2 / 10.7 ms | 23 / 273 µs | 20 / 383 µs | 59 / 319 µs | 62 / 152 µs |
| 10 ms | 1.2 / 6.3 ms | 1.2 / 5.8 ms | 47 / 222 µs | 37 / 84 µs | 67 / 120 µs | 93 / 292 µs |
| 100 ms | 1.1 / 4.3 ms | 1.2 / 4.9 ms | 100 / 141 µs | 122 / 156 µs | 150 / 184 µs | 172 / 224 µs |
| 1 s | 1.1 / 4.6 ms | 1.1 / 4.1 ms | 90 / 169 µs | 128 / 153 µs | 1,053 / 1,086 µs | 1,065 / 1,103 µs |

System calls for each operation on Linux, counted under strace, which also changes the timing.
A lone request is preceded by a pause of 2 ms. Its client and that pause make 3 of the calls.

| Work | Default | Of these timerfd_settime | Lazy | timerfd_settime |
| --- | ---: | ---: | ---: | ---: |
| Sleep of 1 ms in a task | 5.13 | 1.14 | 3.97 | 1.00 |
| The same on a thread outside, beside a later timer | 11.15 | 2.02 | 7.35 | 1.22 |
| 100 tasks that sleep up to 10 ms | 1.79 | 0.43 | 1.96 | 0.45 |
| Request without / with a timeout that is cancelled | 5.06 / 5.21 | 0 | 5.10 / 5.23 | 0 |
| Lone request without / with a timeout | 12.00 / 12.00 | 0 | 11.12 / 11.10 | 0 |

**A task behind a long turn** waits this long while the watcher sleeps at its bell, median / p99 /
most. The limit is 2 ms at p99. **`lazy-role`, the candidate for adoption, meets it on both systems,
on macOS with little margin.** The default variant missed it there:

| System | Default | Lazy |
| --- | ---: | ---: |
| macos-15 | 1.14 / 6.10 / 21.3 ms | 1.18 / 1.76 / 4.0 ms |
| ubuntu-24.04 | 0.53 / 1.02 / 1.1 ms | 0.56 / 1.02 / 1.1 ms |

A second run on 2026-12-28 had 1.85 ms in the default and 1.83 ms in `lazy-role` at p99 on macOS, and at
most 12.2 and 7.7 ms. So 6.10 ms was not a property of the default variant.
There is no measurement with the condition variable on that runner. On a developer's Mac both
bells were alike.

#### One lock for all timers, or one for each worker

All timers are in one map under one lock. In the present core each worker has its own. **This rule
was committed before the measurement:**

Take a request with a timeout that is cancelled, while 100,000 other timers wait, on the Linux
runner of the measurements.

| Value | Meaning |
| --- | --- |
| T | Time that the lock of the timers is held for the request |
| E | Time that the one worker in the event queue needs in the kernel for an event, 64 at once |
| C | 7.3 µs, processor time of the prototype for a reply under full load: two workers and 273,000 replies/s in the [original report](https://github.com/mkusaka/ritsu/blob/fc85dca936c6077cb9007ed4892699bec57c32e0d53be9cf6d80bdfce0abb930/docs/task-core-report.md#limits) |

1. With 64 workers the lock is taken for 64 T / C of the time. Below 50% it stays.
2. Above 50% it stays as well if T is not more than E, because the event queue then limits first.
3. Otherwise each worker gets its own map, if that brings each lock below 50% and costs neither
   a system call nor more than 5% of the processor time of a request with two workers. If it costs
   more, the lock stays and the question is open.

The rate is an upper bound. It assumes that nothing else gets slower with 64 workers and that each
request has a timer of its own.

**Result of parts 1 and 2:** [run 52171393210](https://github.com/mkusaka/ritsu/actions/runs/52171393210)
on ubuntu-24.04 with four processors.

| | |
| --- | ---: |
| T | 304 ns |
| E | 127 ns |
| 64 T / C | 267% |

One lock would be busy half of the time with 12 workers and all the time with 24, before the event
queue is. So part 3 decides. Its first condition holds: a lock for each worker is busy for T / C, 4% of the
time. The cost follows below.

| Threads that do nothing else | A request with one lock | With a lock for each |
| ---: | ---: | ---: |
| 1 | 387 ns | 389 ns |
| 2 | 2,095 ns | 753 ns |
| 4 | 5,836 ns | 944 ns |

**Result of part 3:** [run 52178489127](https://github.com/mkusaka/ritsu/actions/runs/52178489127),
two workers with `lazy-role`, 15 rounds in turn. **It passes, so each worker has its own store.**

| | One store | One for each worker |
| --- | ---: | ---: |
| Processor time for a request with a timeout | 53.7 µs | 53.5 µs, ratio 0.998, from 0.969 to 1.043 |
| Processor time for a sleep among 100 tasks | 9.6 µs | 9.6 µs, ratio 0.992, from 0.979 to 1.024 |
| System calls for a request with a timeout | 5.98 | 6.04, none of them for the timer |
| System calls for a sleep of 1 ms in a task | 4.17 | 4.31 |
| System calls for a sleep on a thread outside | 7.07 | 8.04 |

- A request without any timer went from 5.63 to 5.67 calls as well, and the default variant had 5.21 and 6.34 in
  two runs. So 0.06 calls are within the spread. The sleep outside is not part of the rule. One
  measurement does not show whether its additional call is real.
- The processor time is that of the whole program with its client.
- The driver counts what needs the event queue. A store takes one place in that count, not one
  for each timer. Raising and lowering a shared counter for each request took 29 ns with 4 threads, so it would be
  busy for a quarter of the time with 64 workers.


### Sockets and operations of a user

| Source | After a short transfer | Waits without an event |
| --- | --- | --- |
| TCP, plain read below 1 KiB, plain write | Not ready, which saves a call | None |
| TCP, longer read | Still ready, see [above](#short-reads-of-a-bulk-upload) | None |
| Unix stream | Still ready. A read stops at a passed descriptor although more is there | Connecting while the queue of the listener is full, on Linux. Tries every 10 ms |
| UDP | Still ready. Each datagram is shorter than the buffer | None |
| Unix datagram | Still ready | Sending while the queue of the receiver is full. Tries every 10 ms, as the present core does |
| `Io::read_with`, `Io::write_with` | Still ready. The operation can be a peek or leave data for another reason | None |

- **An operation of a user cannot ask for the shortcut.** Its result can have any type, and the driver
  does not know whether it leaves something behind. So every wait after a success costs one more
  call that finds nothing.
- A [test](../crates/ritsu-core-proto/tests/sockets.rs) sends three parts in one event, with a descriptor in the second. With the
  shortcut in `UnixStream::read` it never ends.
- The simulation runs the same operations with reads that are cut short without another event.

#### Several operations on one source

Any number of tasks can receive from one UDP socket, accept from one listener or run
`Io::read_with`. [readiness.rs](../crates/ritsu-core-proto/src/readiness.rs) holds the rules.

- **An edge wakes all that wait on its side,** in the order in which they began. The first one that runs takes
  what is there, and the others wait for the next edge. There is no order of service.
- **Dropped or kept, an operation holds up nobody.** One that is dropped only takes its waiter out.
- The present core does the same, and so does Tokio 1.55.1 (`ScheduledIo::wake`).

**Waking one was tried and hung.** It woke the one that had waited longest, which passed the turn on when it was done or
dropped. If it was only kept, by a task that is busy or behind another branch of a `select!`, the datagram
stayed where it was. Two of [three tests](../crates/ritsu-core-proto/tests/sockets.rs) for that never ended: with the second receive
in another task, and in the same task under a waker of its own. The runtime cannot tell an operation that is
polled soon from one that is kept, so a bound would need a timer.

| Cost without contention | Before | Now |
| --- | ---: | ---: |
| Locks of the source for a request on a TCP connection | 3.0 | 2.0 |
| Bytes of a source and its readiness, Linux / macOS | 96 / 112 | 96 / 104 |
| Allocations for a wait | 0 | 0 |
| Bytes in the future of a shared receive | | 8 more, for its place |
| Attempts of the kernel for a datagram, one / four receivers, macOS | | 1.41 / 1.54. Waking one: 1.37 / 1.31 |

- A lock is saved because an edge without a waiter takes none. Every edge of a socket reports writing as well.
- One waiter of each side lies in the source. A second one at the same time allocates a table, which stays.
- The specification `receivers` runs on one thread, on real threads, in Loom and in Shuttle, and finds each of four
  faults that were put in. It did not find the hang above, because its clients poll or drop what they start.

**That no waiter misses an edge is [proved](../crates/ritsu-core-proto/proofs/readiness.rs)** for any number of threads.
Verus reads readiness.rs as it is compiled, 63 items.

| Part | State |
| --- | --- |
| Whenever the lock is free, a side with a waiter is not ready, unless an edge has yet to take the lock. It then takes all waiters | Proved |
| The sign for waiters is set exactly if there is one, whenever the lock is free | Proved |
| "Nothing left" does not clear a newer edge | Proved, with fewer than 2^27 edges during one operation |
| Wrong rules | [readiness-proof.py](../scripts/readiness-proof.py) puts 19 of them into readiness.rs. All are refused |
| The table of the waiters | Replaced by the number of waiters. A test compares the real one with plain sequences |
| That a woken one is woken, the mutex | Assumed. The compiler warns if the woken ones are ignored |
| That source.rs tries again after a refused wait, and that the kernel reports an edge for new data | Not covered. Loom, Shuttle and real sockets test it |

#### One accepted connection

A client connects, ends its side at once and waits for the close, every 2 ms. Two workers, medians of five
differences on Linux, runs [52276699986](https://github.com/mkusaka/ritsu/actions/runs/52276699986) and
[52278348933](https://github.com/mkusaka/ritsu/actions/runs/52278348933). The new core is `lazy-role`, before and after an
operation was tried first.

| Call | Tokio | `ritsu` | New core before | After | Why |
| --- | ---: | ---: | ---: | ---: | --- |
| accept4 | 2.00 | 3.00 | 2.00 | 2.00 | The last one finds nothing. Only it shows that the queue is empty |
| fcntl | | 2.00 | | | `ritsu` sets nonblocking mode afterwards, the others with accept4 |
| epoll_ctl to add | 1.00 | 1.00 | 1.00 | 0 | Not needed if data or the end is there already |
| recvfrom | 1.00 | 1.00 | 1.00 | 1.00 | |
| epoll_ctl to delete | 1.00 | 1.00 | 0 | 0 | Closing is enough if nobody can have a duplicate |
| close | 1.00 | 1.00 | 1.00 | 1.00 | No shutdown before it |
| **The connection itself** | **6.00** | **9.00** | **5.00** | **4.00** | |
| epoll_wait | 1.03 | 2.75 | 3.67 | 3.00 | One is needed |
| futex | | 1.00 | 5.10 | 3.50 | Wakes and sleeps of the other worker |
| **All** | **7.03** | **12.75** | **13.81** | **10.50** | |

- **The connection now costs less than in Tokio.** What is left is how workers sleep: the event of the listener wakes
  the second worker before the first one accepts, and then sleeps with a limit of 1 ms end for nothing.
- **An operation runs before its source is registered.** If it would block, the source is added, and the kernel
  reports its present state. So a connection without a request yet costs one failed read more. Tokio reads as
  early, after its registration.
- **Who pays for the deletion:** the kernel watches open files and not descriptors. A duplicate of a dropped source
  that was still open caused 104 sleeps for 20 messages. A source of a user, or one whose descriptor was given out,
  is therefore deleted. An accepted stream gives no access to its descriptor.

#### Halves of a stream

`split` borrows a TCP or Unix stream, and `into_split` gives two halves for different tasks. The names and the
meaning are those of `ritsu`: dropping the owned write half sends the end, `forget` prevents that, and `reunite`
puts the stream together again. [Tests](../crates/ritsu-core-proto/tests/split.rs) of `ritsu` that need no trait
pass here as well.

- Each side has one half, and its operations need `&mut`. So they wait alone and need no place in a row.
- The futures are made by hand. Nested async functions keep a copy of each argument at each level, and a waiting
  connection holds one of them:

| Future of `TcpStream`, bytes | Before | Now |
| --- | ---: | ---: |
| `read` | 56 | 24 |
| `read_exact` | 120 | 32 |
| `write_all` | 88 | 24 |

**Traits.** Streams and halves implement `AsyncRead`, `AsyncWrite`, `PollRead` and `PollWrite` of `ritsu`, so
`BufReader`, `CopyState` and `Transfer` work as they are. [HTTP, TLS and WebSocket](../crates/ritsu-compat/tests/new_core.rs)
of this repository run on them without a change, also WebSocket over TLS.

- `read_append` allocates nothing before data arrives, as in `ritsu`. Its space can be smaller than the limit, and a
  read that fills this space says nothing about what is left. With the limit as the size, the test never ends.
- A half waits alone, so a `PollState` stays empty. After it is dropped, the task can be woken once for nothing.
- `ritsu::time` still runs on the timers of `ritsu` there, not on those of the new core.

#### A source that outlives its runtime

As in `ritsu`, a socket can go on in another runtime once its own has ended. The end wakes everything that waits. The
next operation that would block then registers the socket in the runtime where it is polled.

- **The old place stays, and the driver of the ended runtime knows the next one.** Another task can still use the old one, so
  replacing it would need a lock for every operation. Each runtime that ended costs an entry in a table and one more try of
  the kernel for each poll, until the socket is dropped. The socket also keeps the memory of that runtime, as before.
- The normal path is the same: only a try that would block asks whether the runtime has ended, and it did so before.
- A source takes no more bytes, and the future of a shared operation 8. A first version kept the next place in the source, which
  took 16 bytes for each socket.
- A [test](../crates/ritsu-core-proto/tests/sockets.rs) lets two operations begin on one runtime, wait in two more and end in a fourth.

### Signals and child processes

`ritsu_core_proto::signal` and `process` are the files of `ritsu`, compiled here by their paths. They reach the driver
only through `Async`, for which [io.rs](../crates/ritsu-core-proto/src/io.rs) has the few methods that they use. Their tests
in [cases](../crates/ritsu/tests/cases) run on both cores, except two that ask whether the thread of the old driver ends.

| Part | Source in the driver |
| --- | --- |
| Signal | The read end of a socket pair for each listener. The handler writes a byte to the other end |
| Exit of a child | A pidfd on Linux, and the signal SIGCHLD where there is none |
| Pipes of a child | Each end |

- **A source belongs to the runtime in which it first waited** until that has ended. See
  [below](#a-source-that-outlives-its-runtime). Outside of any runtime an operation that would block is an error.
- An end of a pipe can go to another child. So the driver tells the kernel to forget it.

### Blocking jobs, files and io_uring

They run on threads that are not workers and need only a waker. So the new core uses those of `ritsu` without a change,
and gets no lock, allocation or byte for them. io_uring keeps its thread. The tests of `ritsu` for the pool, files, names, standard streams and
io_uring run on the new core as well, in [threads.rs](../crates/ritsu-core-proto/tests/threads.rs). Two more cover a job that nobody
waits for any more, and one that ends after its runtime.

System calls for each operation of one task on two workers, medians of five differences on Linux, run
[52288869153](https://github.com/mkusaka/ritsu/actions/runs/52288869153). The new core is `lazy-role`. Tokio runs without its I/O driver, so
it sleeps with a futex alone:

| Operation | Pause before it | Tokio | `ritsu` | New core |
| --- | ---: | ---: | ---: | ---: |
| None | 2 ms | 1.03 | 2.21 | 5.70 |
| An empty job | 2 ms | 7.43 | 5.63 | 11.12 |
| Read a small file by its name | 2 ms | 12.86 | 11.22 | 18.27 |
| Read at an offset with io_uring | 2 ms | | 9.22 | 16.11 |
| An empty job | 0 | 6.25 | 2.01 | 2.37 |
| Read a small file by its name | 0 | 11.70 | 9.76 | 9.79 |
| Read at an offset with io_uring | 0 | | 7.01 | 7.04 |

- **Without a pause the new core needs fewer calls than Tokio**, and about as many as `ritsu`.
- **With a pause it needs the most.** Most of the difference is there without any operation: 5.70 calls for the pause alone. The rest is the
  sleep during the job. Both are how workers sleep, as for an accepted connection, and not the pool.

### A fault in the first version

macOS CI showed it once: a task that was queued during a long turn waited for the end of
that turn. The first worker to sleep was the watcher, and all others slept without a limit.
If the watcher itself got the long turn, nobody was left to look. Loom and the
simulation missed it, because a condition variable never times out there, so no test
could use the watcher.

- **Checks:** in the simulation, workers now sleep by its clock. The first seed of the
  new test finds the old fault.
- **Sockets as well:** in driver A the watcher also serves the events of a stuck worker, so
  `a_blocked_worker_does_not_hold_up_the_sockets` hung once on Linux for the same reason.
  The simulation repeats this with the old protocol at seed 3. Driver B was not affected,
  because a worker that leaves its queue gives the role on.
- **General property:** the random trees of tasks now contain polls that wait for a task
  which they have just queued. With one worker free, everything has to end. This finds
  the old fault at seed 15.
- **Protocol:** every sleep starts with a limit, the last one that has a limit keeps it, and
  whoever leaves its sleep when nobody has one wakes a sleeper.

The second version was still wrong with three or more workers. A sleeper that was woken to
watch could find work itself and get a long turn, and then nobody was left again. That
came up while the rules were written down for a proof, and a test with several long turns
found it at seed 1. The third version had a race in which two sleepers both took
themselves for the last one with a limit. The simulation found that at seed 23.

**The rules are now [proved](../crates/ritsu-core-proto/proofs/watch.rs)** for any number
of workers. Verus reads [duty.rs](../crates/ritsu-core-proto/src/duty.rs) as it is compiled.

| Part | State |
| --- | --- |
| Order of the steps of a sleeper | Proved on the production text. Each worker has a value that carries its place in the rules, and a step from a wrong place does not verify |
| Each atomic operation is a step of the rules | Proved for a replacement of [marks.rs](../crates/ritsu-core-proto/src/marks.rs) with the same operations. That each production function is this operation is trusted |
| No wake is lost: a sleeping worker with a task in its queue has its token set, or somebody still has to look at its bit or to set the token | Proved for every sleep. In duty.rs a worker can only sleep after its bit was set and its queue was empty |
| Whoever queues a task tells the worker | `Locked::push` returns a value that only `tell`, or the worker itself, uses up. Taking a bit returns one that has to be used to wake. The compiler warns if one is ignored, and CI refuses warnings. An explicit `drop` would pass |
| Earlier and other wrong rules | [duty-proof.py](../scripts/duty-proof.py) puts 44 of them into duty.rs. All are refused |
| What runtime.rs does in one step: look into a queue, wait, deliver | Assumed, as contracts of `Sleeper`. The order of the steps is proved, also inside of `park` |
| Events are noticed: if there are sources or timers and nobody waits for them, then a worker still looks, is told, or whoever added one will look | Proved on the production text of duty.rs, including `used` passing through zero. That driver.rs calls its functions in this order is assumed |
| A worker counts as searching only while it is awake, is about to be woken, or the call for it is not over | Proved. The order that was wrong cannot be written any more, because only the mark gives the value that takes the bit |
| Condition variables, the kernel queue, clocks, fairness of the system | Assumed: a limited sleep ends, and a worker on its way gets the processor |

**Not proved**, so no number should rely on it:

| Open | Consequence |
| --- | --- |
| That a limit ends, and that a worker on its way gets the processor | Left to the clock and the system |
| That the look after the limit takes the task that waits | `patrol` and `steal` are not in the model. Histories and simulation cover them |
| A bound in milliseconds | Only measured |
| How long it takes while the duty changes hands | It can be more than one limit |
| Anything about a long turn in a runtime without a watcher | There only the call of another worker helps |

**Why the proof has to read the production text.** The transcript before it ended a sleep in one
step: the token was taken and the bit in `deep` cleared together. The code does the former in
`park` and the latter afterwards. In between, the claim of the transcript was false, because such a
worker neither had a limit nor counted as on its way to one. It is on its way, so the code was
right. But nothing had compared the two, and a fault would have looked the same.

There was a second difference. The transcript never took the token of a sleeper with a limit. A
stale token could then count as a wake that was on its way, although in the code it was used up.
The rules now take it, and the claim still holds.

- **A runtime without a watcher** is there for tests, because a watcher would hide a lost wake. It
  uses the same functions. No wake is lost there either, but nobody helps a long turn. It goes when the prototype is adopted, unless the tests still need it.
- **A worker that ends** sleeps by the same rules as in a runtime without a watcher. Nobody can be
  stranded by it. It registers, looks and sleeps in the same order, so the proof that no wake is lost
  covers its own sleep. And it hands on its duties like any other, so a sleeper that needs a limit or a
  watcher that rests is told. What it waits for are its pinned tasks, and only their wakes matter.

### The look before a sleep

A worker that fell asleep took the lock of every other queue, to see spare work whose owner had looked
at the sleepers just before. So the locks grew with the workers. Now one shared word has a bit for each queue
that may have spare work.

| Rule | Reason |
| --- | --- |
| Work is spare if two or more movable tasks wait, or one behind a turn that has begun | There were two meanings before, and one of them read a number that changes without a lock |
| Whoever makes work spare sets the bit, if it is not set, and then looks at the sleepers | A worker that falls asleep sets its own bit first and reads the word after it. So one of them sees the other |
| Only a looker that finds the queue empty clears the bit, under the lock of the queue | A bit can be out of date, but none is missing. While a queue keeps its work, further pushes do not write the shared word |
| A worker that falls asleep looks only into the queues whose bit is set, and so does the search for work | One read if nothing waits. Each lock beyond that finds work, or clears a bit that one push has set |

**One call after a delivery.** While a worker calls the wakers of its events, each task that makes its queue spare
sets the bit at once, but the look at the sleepers comes once, with the offer of the next turn. A burst of five
requests called a sleeper at its second task. In half of the batches that one took a task, slept again in the event queue, and was called again
before the last waker. Counted for each reply of `burst-5000-64` in an ARM64 container: 0.30 calls before and 0.20 after, 0.10
writes to the event queue before and none after, 3.84 system calls before and 3.63 after. CPU time was 0.95 (quartiles 0.88 and 1.03) in
13 pairs, for orientation; the screen decides.

**The p99 of `single-5000-64` is not shown to be unchanged.** All container runs, each against the code before. Runs 4 to 6 count only rounds
whose client was at most 100 µs late at p99, and have a rule and a limit of 1.10 that were written before the run:

| Run | Compared | Quiet rounds | p99 after / before | Reading |
| --- | --- | ---: | --- | --- |
| 3 | trial switch in one binary | 8 pairs | 1.95 (quartiles 1.6 and 9.6) | unsettled |
| 4 | the same, two controls | 40 of 90 | 0.81 (0.45 and 1.12) of the mean of the controls; 1.00 and 0.92 of each | within the limit |
| 5 | the real change against the older trial binary | 40 of 47 | 1.17 (0.61 and 2.12) of the mean; 1.06 and 1.22 of each | **miss** |
| 6, deciding | the real change, otherwise equal sources | 100 of 260 | 1.09 (95% 0.90 to 1.39) of the geometric mean | within the limit, narrowly |

In run 6 the two controls differed by 0.96 (0.79 to 1.09), p50 was 1.00 (0.99 to 1.02) and p99.9 1.16 (0.90 to 1.46). It was planned
with 120 quiet rounds and stopped at its cap of 260. **It was close, and a p99 loss of up to 39% is not excluded.**
So stage 1 of the screens [judges the p99 of this cell](task-core-swap-checks.md#rule-of-the-free-runners) on both architectures. If it misses there, the single call is taken
out and the cell repeated. Runs 1 and 2 tried other forms and had no such comparison.

**The place of the call matters.** Dropped forms, for each reply of `burst-5000-64`; the count before is 0.30 calls:

| Form | Result | Why dropped |
| --- | --- | --- |
| Call only if two tasks wait besides the next one, or three, or five | Calls 0.19 with two, 0.01 with five | p99 beside a blocked worker 7.1 to 7.4 ms instead of 0.8: a single waiting task is left to the clock of 10 ms |
| A thief does not call for the one task behind its own | Calls 0.301 instead of 0.302 | It never applied, because a thief nearly always takes one task |
| At most one call within a delivery | Calls 0.302 | The second call only moves to the first turn |
| The call at the end of the delivery | Calls 0.20, CPU time 1.01 (0.98 and 1.05) | The sleeper takes half of the batch before the worker has taken its own task: 0.82 tasks moved instead of 0.50 |
| A call of its own just before the offer of the turn | Calls 0.33, CPU time 1.00 (0.96 and 1.08) | That offer then set the bit of a queue that was empty already |

So the call and the offer of the turn are one, and a worker that finds no task, or ends, makes the call as well.

The price: if a waker of the program blocks, then what was woken before it in the same delivery is not called for at once. A
worker that is awake finds it by its bit. If all others sleep, the look at the others finds it: with the
adaptive lookout after two looks in the same turn, so within about 20 ms after quiet, as in
[condition 4](task-core.md#conditions-for-replacing-the-present-core), and otherwise within the interval of `Builder::watch`. A lone task that was woken before such a waker
already waited for that. Without a watch each call comes at once, as before. Both are in
[blocking_wakers.rs](../crates/ritsu-core-proto/tests/blocking_wakers.rs). The proof covers that two duties to call become one, and
[offer_shuttle.rs](../crates/ritsu-core-proto/tests/offer_shuttle.rs) runs all orders of a delivery beside a worker that falls asleep; without the
last call it fails.

Two visible changes: a lone movable task that is woken during a turn is spare when the next turn begins, also if pinned
tasks wait. And a sleeper that is called for a lone task at a busy worker takes it now. Before, it went back to sleep.

Counts for each reply on a Mac with ten cores and a load near 100, medians of five rounds that alternate. The variant
is `lazy-role`. The client sends in bursts, because its timer has steps of 1 ms: about five requests at once at 5,000
requests/s, and twenty at 20,000. Single requests were not measured:

| Load | Workers | Locks before | Locks after | Sleeps | Calls | Tasks moved |
| --- | ---: | ---: | ---: | --- | --- | --- |
| 5,000 requests/s | 2 | 5.6 | 4.9 | 0.87 and 0.83 | 0.17 and 0.18 | 0.20 and 0.29 |
| 5,000 requests/s | 64 | 56.9 | 5.6 | 1.04 and 1.02 | 0.21 and 0.21 | 0.25 and 0.32 |
| 20,000 requests/s | 2 | 3.7 | 3.6 | 0.39 and 0.45 | 0.06 and 0.07 | 0.25 and 0.30 |
| 20,000 requests/s | 64 | 36.9 | 4.3 | 0.58 and 0.59 | 0.11 and 0.11 | 0.34 and 0.34 |

One round with 4 and 16 workers gave 7.3 to 6.6 and 15.7 to 5.7 locks at 5,000 requests/s. Somebody else had the lock in
0.036 cases for each reply with 64 workers at 20,000 requests/s before, and now in 0.007.

**With many busy workers the word is written now and then.** On 32 whole cores with 1,000 busy connections, 8 and 12
workers wrote it for 1.7% to 4.0% of the replies, without a sleep or a call (run
[52300935664](https://github.com/mkusaka/ritsu/actions/runs/52300935664)). This page had expected no write while all are busy.
That was wrong. The likely reason, not measured: a worker whose queue runs empty steals, and a thief that empties a queue
clears its bit. The rule stays correct, because the proof lets anybody clear the bit of an empty queue at any time. What
the writes cost is open.

**The rule stays for now, and that departs from a limit set in advance.** By [the plan](multicore.md) of that measurement the
rule changes at 1% of the replies or more.

| Reason to keep it | Evidence |
| --- | --- |
| The limit of 1% came from the author's expectation that there are almost no writes | It was wrong, see above |
| No lock was near its limit of 5% of the replies | A queue was found held for at most 0.8%, the table of sources for 0.01%. What the cache line of the word costs was not measured, and the counters of that build can hide some waiting |
| The queues are uneven with many workers, and work on that changes how often one is emptied by a thief | p99 there is 1.7 to 1.9 times that of Tokio |

After that work it is measured again. Then the cycles for each reply with and without the word decide, not the share of writes.

The proof covers the race, and [offer_shuttle.rs](../crates/ritsu-core-proto/tests/offer_shuttle.rs) runs all 33,000 orders of
one push and one sleeper. Loom cannot do it, because it treats SeqCst loads as acquire loads and so lets both miss each other.

### A call that muted all later ones

While one worker searches for spare work, no other is called. `call` took the bit of a sleeper and
then marked it as searching. If the sleeper woke up by itself in between, found nothing and slept
again, then the mark came too late: it counted as searching while it slept. From then on every
call found somebody who searches and called nobody. If all slept, a new timer or socket of a thread
outside was not noticed any more. This was found while `searching` was written into the rules.

- **The mark comes first now.** A worker that sleeps again clears it. If the bit is gone when the
  call wants to take it, then the call clears the mark and looks for another sleeper. If two calls
  chose the same one, the mark can be gone too early, and then one worker more is called.
- **Loom** refuses the old order in 0.03 s, with one worker and one caller, in
  [call_loom.rs](../crates/ritsu-core-proto/tests/call_loom.rs).
- **The simulation missed it** with 150 seeds of 25 orders. The window between the two operations is
  one step, and a random order rarely leaves a thread alone long enough for a whole wake and sleep of
  another. With [orders that hold up one thread](checking.md#a-whole-scheduler-from-one-seed) it finds
  the old order at seed 35, without any change of the code under test.

### A source that comes while the role is given up

A thread adds a source, sees that somebody has the role, and calls nobody. The one with the role gives
it up at that moment. **What rules a loss out is the read of `used` before the next sleep.** The thread
has counted its source before it looked at the role, and the holder is awake when it gives the role up. So
when it parks again, it reads a count above zero and tries to take the role. If it gets a long turn
first, then the watcher takes the role after its limit.

The count may pass through zero in between. A worker that reads zero waits for its bell without the role. Its
bit was set before, so a thread that counts a source later and finds no role finds that bit.
Both are in the proof and in two simulations:

| Fault that was put in | Found by | Seed |
| --- | --- | ---: |
| Nobody looks after the role when something was added | `sources_and_timers_come_and_go_while_workers_park` | 2 |
| A thread looks at the role before it counts its timer, and tells nobody because the role is held | `a_timer_is_added_while_the_last_one_ends` | 13 |

The second fault needs one worker and no watcher. A watcher hides it, because a sleeper with a limit reads
`used` again after a millisecond, and a second worker hides it by taking the role.

### Who helps a long poll

| Option | Result |
| --- | --- |
| A | Every task that is queued during a turn wakes a sleeper. Wait 28 µs at p99, but a spawn takes 640 ns in place of 247, and a message 85 ns in place of 29. Removed |
| B | Workers look at each other once in a millisecond. Wait 1.06 ms at p99. In use |
| C | The owner tells a sleeper once its turn has lasted long. Ruled out, because a stuck owner cannot tell anyone |

#### Cost of looking

Events for each second, driver A, counted on a Mac with ten cores and a load average near
290. So the clock ticks late, and the rates are lower than on a quiet machine. The
[program](../crates/ritsu-core-proto/examples/watching.rs) runs on Linux in the workflow.

| Workers | Load | Timed wakes | Reads of another worker |
| ---: | --- | ---: | ---: |
| 2, 8, 64 | None | 0 | 0 |
| 2 / 8 / 64 | One turn that does not end | 576 / 589 / 603 | 576 / 589 / 603 |
| 2 / 8 / 64 | One worker with turns of 20 µs | 562 / 600 / 641 | 562 / 600 / 641 |
| 2 / 8 / 64 | 1,000 short tasks a second from outside | 904 / 1,940 / 2,336 | 150 / 818 / 1,086 |
| 2 / 8 / 64 | All busy with turns of 20 µs | 0 | 476 / 3,342 / 17,103 |

- With one busy worker the cost is the same for 2 and 64 workers.
- The light load rises, because tasks from outside go to all workers in turn, and each
  one that falls asleep has one timed period first. It stays below three wakes for each task.
- If all are busy, each worker makes its own look. With 64 threads on ten cores many of them
  are not running and look stuck, so a look goes past about three of them.

| Looks every | Wait at p99 | System calls per ms beside a busy worker | CPU per reply at 5,000 requests/s |
| --- | ---: | ---: | ---: |
| 1 ms | 1.06 ms | 0.92 | 16.9 µs |
| 2 ms | 2.07 ms, over the limit | 0.48 | 16.6 µs |
| 5 ms | 5.07 ms, over the limit | 0.19 | 16.2 µs |

Calling a sleeper only for work that is left after one more turn changed nothing in B, so
that variant is removed as well.

### Checks

| Check | Covers |
| --- | --- |
| Shuttle with `ritsu_check::sim` | Trees of tasks, the end of the workers, echo with late and repeated events and spurious returns, timers with a clock that jumps, a socket of a blocked worker |
| Loom | One or two workers that go to sleep during a spawn or a wake, a spawn during the end |
| Real sockets and threads, on Linux and macOS | The same with the kernel, stuck workers and shutdown |

Faults that were injected and found: no second look before the sleep, no wake from
outside, a task lost when it is queued again, a spawn or wake accepted by an ended worker,
a short read trusted after the end, READY cleared without the counter, a waker stored
without a second look.

## Size and proofs against the present core

Lines without comments, blank lines and unit tests. The prototype contains the code of
all its variants. It has no JoinSet, no bounded admission with waiting, no TLS
and no diagnostics, so the difference will shrink.

| Part | Present core | Prototype |
| --- | ---: | ---: |
| Tasks, scheduler, shutdown | 2,264 | 1,746 |
| Driver on Linux with timers | 1,393 | 761 |

| Proofs of the present core | With this core |
| --- | --- |
| Return handshake, credits and vacancy ([returns](../crates/ritsu/proofs/returns.rs), [vacancy](../crates/ritsu/proofs/vacancy.rs), worker_returns and worker_credits in iRC11) | Lost. There is no limit for each worker, and no task returns to an owner |
| Fleet, worker, stealing, remote and rights in [verus-async](../crates/verus-async/proofs) | Lost as they are. Their claim, one owner for each task from its first poll on, is replaced by the proof of the word |
| Token of a sleeping worker ([script](../scripts/driver-token.py), [iRC11](../crates/verus-memory/irc11/driver_token.rs)) | Kept in substance. The token has the same three states and operations. The script reads other files and needs new paths |
| Registry of descriptors, moves of a registration | Moves are lost, because a source stays where it is. Tokens with numbers stay, on a simpler table. A number repeats after 2^40 others |
| Watchdog and announcement | Lost with the watchdog |
| Shutdown | New. Workers end in another order |
| Channels, locks, files, ring, HTTP | Not touched |

| New proofs, in order | Assessment |
| --- | --- |
| The word, with contracts on the production bodies | The proof exists, moving the contracts was tried on one function |
| Sleep bit and queue: a worker sleeps without a limit only if its queue is empty or somebody has to wake it | Done on the production text, with the lock of the queue as one assumed step |
| At least one sleeper has a limit while a worker is awake | Done on the production text, with the assumptions [above](#a-fault-in-the-first-version) |
| READY with its counter | Provable. One word and one lock |
| A short transfer means that nothing is left | An assumption about the kernel. Not provable |
| Service within a bound | Only with assumptions about the clock and the system scheduler |

## Final comparison

**All loads with a fixed rate on this page are bursts,** one each millisecond, because of the timer of the client. See the
[correction](task-core-report.md).

**List, fixed on 2026-12-28 before the two runs:** ritsu, tokio, and five builds of the
prototype. All look every millisecond.

| Name | Difference |
| --- | --- |
| proto | The worker that leaves the event queue calls another one to wait there |
| proto-lazy | It calls nobody. The base of the next three |
| proto-lazy-checked | One unsafe operation |
| proto-lazy-boxed | No unsafe code for tasks, a box for each future |
| proto-lazy-slot | A slot for the latest wake, which others can steal |

Rule for the lazy role, also fixed before: the wait of a socket just after the waiter left
stays under 2 ms at p99, for one byte and for the last one of eight. **Met:** 0.48 and 0.52 ms,
against 0.03 and 0.10 ms if somebody is woken. A first version of this probe let both workers rest
before, which is the easy case, and showed 0.04 ms for both variants.

The results and the open decisions are in the [report](task-core-report.md).

## Next runs

**Fixed on 2026-12-28, before any of them started.** The limits stay as they were. No round is added
or left out afterwards. A run that fails for a technical reason is repeated as a whole.
The [evaluation](../perf/judge-prototype.py) was written before any result was read.

| Run | Runtimes | Scenarios | Size |
| --- | --- | --- | --- |
| Latency, once | ritsu, tokio, proto-lazy, with `@h32`, `@l1` and `@b8` | 64 and 1,000 busy connections, 64 bytes and 16 KiB | 8 hosts, 6 rounds |
| Complete, twice | ritsu, tokio, proto-lazy, proto-lazy-plain, proto-lazy-guards, proto-lazy-checked | All | 3 hosts for each group, 5 rounds |

- **A host counts with** the median of the ratios within its rounds, a scenario with the median of its hosts.
- **A miss is removed** if this value is at most 1.05 in the latency run and in both complete runs,
  or in both complete runs if the latency run does not cover it.
- **`@l1`**, which evens out two busy queues, stays only if p99 with 1,000 connections is at least 3%
  lower than without it in both payloads. The same holds for `@b8`, eight events at a time, with 64.
- **Half without a limit** stays if it is not worse than `@h32` with 1,000 connections in both payloads.
- **Unsafe code:** typed rights against `plain-cells`, with the old rule: less than 3% in the server load and
  less than 10% in spawn and join.

### Results

All three runs measured `a1b4fe43`: latency [52156994881](https://github.com/mkusaka/ritsu/actions/runs/52156994881)
and complete [52157004712](https://github.com/mkusaka/ritsu/actions/runs/52157004712) and
[52157018132](https://github.com/mkusaka/ritsu/actions/runs/52157018132). They were read only after every job of
Checks had passed at that commit, the last one, macOS, in [52162231409](https://github.com/mkusaka/ritsu/actions/runs/52162231409).
Files: [latency](../perf/prototype-52156994881.csv), [first](../perf/prototype-52157004712.csv),
[second](../perf/prototype-52157018132.csv). Ratios to Ritsu, and a miss is removed at 1.05 or less in every column.

| Limit | Latency run | Complete runs | By the rule |
| --- | ---: | ---: | --- |
| p99, 1,000 connections, 16 KiB | 0.94 | 1.02 / 1.02 | **Removed** |
| p99, 1,000 connections, 64 bytes | 1.07 | 1.02 / 1.02 | Not removed. It was 1.23 / 1.32 |
| p99, 64 connections, 64 bytes | 1.31 | 1.00 / 1.02 | Not removed |
| p99, 64 connections, 16 KiB | 1.29 | 1.03 / 1.00 | Not removed |
| CPU per reply at 5,000 requests/s | | 1.07 / 1.16 | Not removed. It was 1.11 / 1.13 |
| CPU per reply at 20,000 requests/s, 1,000 connections | | 1.09 / 1.07 | Not removed |
| p99, 5,000 connections, 64 bytes | | 1.03 / 1.08 | Not removed |
| Spawn and join of a local task | | 1.58 / 1.30 | Not removed. It was 1.66 / 1.39 |

- **The p99 depends on the host.** Five of the eight latency hosts are an AMD EPYC 7763. The only such host for
  these scenarios in the complete runs is over the limit as well: 1.23, 0.99, 1.48 and 1.40 for 64
  connections and 1,000, each with 64 bytes and 16 KiB. The latency run also traces the kernel, and how much
  that adds is not known.
- **64 connections:** Tokio has the same distance there. The prototype has 0.94 and 0.91 of its p99 in the
  latency run and 0.79 to 0.95 in the complete ones. That fits the price of one shared event queue, but
  no test separates it from other causes.
- **5,000 requests/s:** the extra wakes to watch are gone, 0.001 for each reply in place of 0.18. The limits that
  run out are not, 0.33 in place of 0.25, and 0.20 sleepers are called. The CPU did not improve
  clearly. A look every 5 ms in place of 1 saved only 0.7 µs in an earlier run.

| Rule | Result |
| --- | --- |
| Typed rights against `plain-cells` | **Pass.** Server load within 1.6%, spawn and join on a worker 0.98 / 0.96, local 1.03 / 1.05 |
| `held-guards`, `checked-cells` | Fail with 1.03 / 1.15 and 1.13 / 1.29 for spawn and join on a worker |
| `@l1`, even queues | **Stays.** p99 with 1,000 connections 0.95 and 0.90 of that without it |
| `@b8`, eight events | Goes. 1.01 and 1.01 with 64 connections |
| Half without a limit | Not met in both payloads: 0.95 with 64 bytes, 1.03 with 16 KiB against `@h32`, hosts from 0.88 to 1.20 |

System calls: 8.0 for a lone request (9.0 before, Ritsu 6.2) and 4.2 for a wake from outside (5.1 before,
Ritsu 2.1). Two of the 8 are a futex call on each side, because the first worker that leaves its sleep wakes the
one that watches.

**A fault in the measured version**, found later: a sleeper could stay marked as searching, and then
nobody was called any more. The simulation needs a widened window to show it. The runs show no sign of it, but
they did not look for it.

**Evening out busy queues, seen afterwards and not part of the rules:** with `@l1` the p99 to Ritsu is 1.00 and 0.88
with 1,000 connections in the latency run, and it does not change that with 64.

## Third round

**Fixed on 2026-12-28, before any of these runs started.** A host counts with the median of the ratios within
its rounds, a scenario with the median of its hosts. No round is added or left out.

| Run | Runtimes | Scenarios | Size |
| --- | --- | --- | --- |
| Threads, traced | ritsu, tokio, proto-lazy, with `@2000` and `@1000000` | One lone connection, 5,000 requests/s, 20,000 with 1,000 connections and with all on one worker | 3 hosts, 3 rounds |
| Price of the watch, not traced | The same | Everything paced, and 64 busy connections | 6 hosts, 5 rounds |
| Four cells, not traced | tokio, proto-lazy with `@h32:l0`, `@h32`, `@l0` and as it is | 1,000 busy connections, all skew scenarios | 8 hosts, 6 rounds |

**Attribution. These explain, and change nothing.**

- **The promise of a millisecond** costs what `@1000000` saves, a look once in a second. It explains the CPU at 5,000
  requests/s if that arm is at most 1.05 of Ritsu. The reading to refute: a timed wake costs about 5 µs, so
  1,000 a second are 1 µs or 7% for each reply.
- **A second reading:** the watcher rests after two looks that find all asleep, even if requests ran between
  them. Then each request wakes it. The futex calls of the second thread for each reply show that.
- **All connections on one worker:** the reading is that Ritsu is cheap because its second worker never wakes. It is
  refuted if the second thread of the prototype has less than a tenth of the sleeps of both threads, or if
  both runtimes have the same number of sleeps for each reply within 10%.
- **64 connections:** the p99 depends on the EPYC 7763 if all hosts of that type are above 1.05 and the median of the
  others is not. Without at least two hosts of each kind there is no answer.

**Four cells.** The value is p99 with 1,000 connections, for each payload.

- **No limit wins** over 32, both with even queues, if it is at most 0.97 in one payload and at most 1.02 in the other.
- **If both are within 0.97 and 1.03,** the limit does not matter and goes, because that is less code.
- **Otherwise the limit is 32.**
- Even queues stay by the same first rule against `l0`, with the limit that was chosen.
- Whatever wins keeps at least 90% of Tokio's replies/s with all connections on one worker, and is at most
  1.05 of `@h32:l0` in the p99 of the other skew scenarios.

### Local tasks: instructions

Callgrind on one Linux host at `e3b3bc9b`, [run](https://github.com/mkusaka/ritsu/actions/runs/52173308410). User code only,
and an atomic operation counts as one instruction, although it takes longer.

| Spawn and join of a local task | Ritsu | Tokio | Prototype |
| --- | ---: | ---: | ---: |
| One at a time | 1,357 | 2,686 | 2,092 |
| 1,000 at a time | 1,630 | 1,929 | 1,587 |
| Allocator, one at a time | 139 | | 294 |

- **The second allocation is not the main part.** It explains 155 of the 735 additional instructions.
- **A turn of a task is.** With 1,000 at a time the parent gets one turn for many tasks, and the difference is gone.
  One at a time it gets a turn for each, which costs the prototype about 500 instructions more. They are spread
  over the queue without a lock, the table of local futures, the word of the task and the loop of the worker.
- So reusing allocations could save at most 7% of the instructions. It is not built.

### Results of the third round

All at `87bdc45b`, after a [complete run of Checks](https://github.com/mkusaka/ritsu/actions/runs/52175800177) there:
[threads](https://github.com/mkusaka/ritsu/actions/runs/52179400166),
[watch](https://github.com/mkusaka/ritsu/actions/runs/52180863417) and
[four cells](https://github.com/mkusaka/ritsu/actions/runs/52187456791).
Files: [watch](../perf/prototype-52180863417.csv), [cells](../perf/prototype-52187456791.csv).

**Price of the watch.** Ratios to Ritsu, six hosts:

| | Look each 1 ms | 2 ms | 1 s | Tokio |
| --- | ---: | ---: | ---: | ---: |
| CPU, 5,000 requests/s | 1.10 | 1.08 | **1.04** | 1.04 |
| CPU, 20,000 requests/s, 64 connections | 1.04 | 1.02 | 0.98 | 0.99 |
| CPU, 20,000 requests/s, 1,000 connections | 1.04 | 1.03 | 1.00 | 1.04 |
| CPU, the same, all on one worker of Ritsu | 1.41 | 1.39 | 1.35 | 1.39 |
| p99, 64 busy connections, 64 bytes | 1.10 | 1.08 | 1.05 | 1.22 |
| p99, 64 busy connections, 16 KiB | 1.06 | 1.07 | 1.06 | 1.24 |
| p99, 5,000 requests/s | 1.10 | 1.09 | 1.11 | 1.19 |

- **The promise of a millisecond explains the CPU at 5,000 requests/s,** by the rule. It costs 1.1 µs of 15.6 for each
  reply. Looking each 2 ms saves 0.5 µs, but then a task waits up to 2.07 ms at p99, over the limit.
- **All connections on one worker:** the prototype costs the same as Tokio. Traced, its two workers sleep 0.24 times for
  each reply and the one of Ritsu 0.08 times. So the reading is not refuted that spreading a small load costs
  sleeps. It is not proved to be the whole difference.
- **64 connections:** still missed without tracing. On the three Intel hosts it is 1.17 to 1.28 with 64 bytes, on the
  three AMD hosts 0.95 to 1.02. No host was an EPYC 7763, so the question about that type stays open. Tokio is
  at 1.18 to 1.26 on all six.
- **The second reading is refuted** as a cause at 5,000 requests/s. The watcher can rest once in two looks at most, and a
  lone busy connection has 0.07 futex calls for each reply. The 8 calls of a lone request come from `strace`, which
  makes each request slow enough for a rest in between. With requests that far apart they are real.

**Four cells.** p99 with 1,000 connections, eight hosts:

| | 64 bytes | 16 KiB | By the rule |
| --- | ---: | ---: | --- |
| No limit to 32, both with even queues | 0.99 | 1.04 | No win, and not without effect: **the limit is 32** |
| Even to uneven queues, both with 32 | 0.96 | 0.94 | **Even queues stay** |

With both, all connections on one worker of Ritsu reach the replies/s of Tokio, and no p99 of the skew scenarios
is more than 1.02 of that before.

**The check that failed in the second run** was a probe that waits for a look in each round. With a look once in a second
2,000 rounds take over half an hour, and its limit is 300 s. That it is no lost wake was counted, with two workers:

| 100 rounds, a look each second | Ran on the other worker | A limit ended | A call | Longest wait |
| --- | ---: | ---: | ---: | ---: |
| One task behind a blocked one, the case of the probe | 100 | 100 | 0 | 1,005 ms |
| Two tasks behind a blocked one | 100 | 0 | 100 | 1.0 ms |
| A spawn from outside | | 0 | 0 | 3.2 ms |
| A timer | | 1 | 100 | 3.5 ms |

Only the first case relies on a patrol. A test runs the others with a look after an hour.
The 100 sleep limits above are an observation, not a requirement. In `proto` the worker handling
the timer can call its peer for the event queue before the probe takes its first snapshot.
If the peer leaves sleep with a patrol due, it can take the child then, without another wait.
`proto-lazy` skips this handover when the watch is enabled. The probe checks one move per round
and counts rounds with a patrol (`looks`, not just `limits`) and with a call between snapshots.
A patrol already in progress can predate the snapshot. These counts do not bound elapsed time.
