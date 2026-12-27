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

**In use: typed rights.** Who may touch a cell of a task is a value,
[rights.rs](../crates/ritsu-core-proto/src/task/rights.rs). Three unsafe places remain:

| Place | What it relies on | Covered by |
| --- | --- | --- |
| The access in `Owned::with` | No second `Owned` for the cell | Verus for the protocol, not yet for the text of rights.rs |
| `Sync` for a cell | The same | The same |
| The projection of the pin in `run` | The future never moves, and nobody makes a shared reference to it | Miri and review. Verus has no model of pinning, aliasing, unwinding or leaks |

**Three unsafe places are not three trusted places.** The six functions that make an `Owned`
are trusted like unsafe code until the proof covers them: `begin`, `finish`, `reclaim`, `arm`,
`detach` and, for the one side of the handle, `place`. The macro of pin-project-lite contains unsafe
code as well and belongs to the trusted base. It serves the table of local tasks. The error
that Miri found was one of aliasing, so no proof would have found it.

| Variant | Unsafe places for tasks | Trusted functions | Cost of the check |
| --- | ---: | ---: | --- |
| `plain-cells`, the first default | 13 blocks, one `Sync` | | None |
| Typed rights | 3 | 6 | An exchange in place of an addition, and one comparison |
| `held-guards`: a right holds the guard of a mutex | 1, the pin | | 4 lock pairs for a spawn and join |
| `checked-cells`: a mutex at each access | 1, the pin | | 7 lock pairs |
| `boxed-futures` | 0 | | The same, and a second allocation |

- **What the types rule out** is tested by programs that must not compile, in
  [tests/rights.rs](../crates/ritsu-core-proto/tests/rights.rs). `pause`, `finish` and `arm` take the right and
  end the access before they touch the word. The access is in a private field. Otherwise
  `mem::swap` could exchange the futures of two running tasks, and pausing one would leave access
  in the other.
- **What they cannot rule out** ends the process: `begin` in a wrong state, and a side of a handle
  used on another task. The latter is a comparison of addresses. Only a fault of this crate can
  cause it, because users never see a side. It can become a debug check once the proof covers it.
- **Why `begin` is an exchange.** Its loop tries again when a wake, an abort or the handle changed
  another bit in between, so each retry means that one such operation succeeded. Nobody else can
  change QUEUED, RUNNING or DONE meanwhile, so a correct program is never stopped. A plain
  addition would do for a correct program. In a wrong state it would turn QUEUED and RUNNING into
  DONE, and others could take the output before the old value is checked.
- Machine code, arm64: 627 instructions for a spawn and join against 598 with plain cells.
  `finish` is the same, no path runs more atomic operations.

Local tasks keep their future in a table of the thread, with 2 allocations and no unsafe code of ours.

## Scheduler

Each worker has one mutex around a FIFO of movable tasks, a FIFO of pinned ones and the
list of the tasks that were spawned there. See the rules at the top of
[runtime.rs](../crates/ritsu-core-proto/src/runtime.rs).

| Question | Choice |
| --- | --- |
| Spawn or wake on a worker | It stays there. A sleeper is called only if a task waits behind another one |
| Wake from outside | The workers in turn. The chosen one is woken if it sleeps |
| Search | Half of a queue, at most 32. While one worker searches, no other is called |
| Long poll | Every worker looks at the others once in a millisecond. An idle one takes any waiting task, a busy one helps only a worker that is still in the same turn. At least one sleeper has this limit while anyone is awake, see `Shared::watch` |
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
| Runtime dropped by its own task | All tasks end once that task returns |
| Stuck worker at shutdown | Reported by number. Its tasks end when it comes back |
| Thread-local values | They can change at each await of a movable task. Libraries that keep one across an await need `spawn_local` |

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
| No end of the stream reported so far | Data and end can come in one edge. The simulation fails without this condition |
| No urgent data reported so far | tcp(7): a read stops at the mark |

Everything else reads until the kernel would block.

**Known gap:** on Linux a sleep that is limited by a timer is rounded up to a
millisecond. The present driver has a timerfd for that.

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
of workers, including who waits for events. The proof refuses all earlier versions. It is a
transcript and shares no text with the code, see [the requirements](task-core.md#scheduler-first-version).
It assumes that a limited sleep ends and that a worker on its way gets the processor.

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
all its variants. It has no JoinSet, no bounded admission with waiting, no TLS or Unix
sockets, no precise timer on Linux and no diagnostics, so the difference will shrink.

| Part | Present core | Prototype |
| --- | ---: | ---: |
| Tasks, scheduler, shutdown | 2,264 | 1,746 |
| Driver on Linux with timers | 1,393 | 761 |

| Proofs of the present core | With this core |
| --- | --- |
| Return handshake, credits and vacancy ([returns](../crates/ritsu/proofs/returns.rs), [vacancy](../crates/ritsu/proofs/vacancy.rs), worker_returns and worker_credits in iRC11) | Lost. There is no limit for each worker, and no task returns to an owner |
| Fleet, worker, stealing, remote and rights in [verus-async](../crates/verus-async/proofs) | Lost as they are. Their claim, one owner for each task from its first poll on, is replaced by the proof of the word |
| Token of a sleeping worker ([script](../scripts/driver-token.py), [iRC11](../crates/verus-memory/irc11/driver_token.rs)) | Kept in substance. The token has the same three states and operations. The script reads other files and needs new paths |
| Registry of descriptors, moves of a registration | Moves are lost, because a source stays where it is. Tokens with numbers that never repeat stay, on a simpler table |
| Watchdog and announcement | Lost with the watchdog |
| Shutdown | New. Workers end in another order |
| Channels, locks, files, ring, HTTP | Not touched |

| New proofs, in order | Assessment |
| --- | --- |
| The word, with contracts on the production bodies | The proof exists, moving the contracts was tried on one function |
| Sleep bit and queue: a worker sleeps without a limit only if its queue is empty or somebody has to wake it | Provable. One lock and one read-modify-write on each side |
| At least one sleeper has a limit while a worker is awake | Done for the rules, not for the production text |
| READY with its counter | Provable. One word and one lock |
| A short transfer means that nothing is left | An assumption about the kernel. Not provable |
| Service within a bound | Only with assumptions about the clock and the system scheduler |

## Final comparison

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
