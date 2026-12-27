# Requirements for a task core with tasks that move

Written before the prototype, so that the invariants choose the layout and not the
other way round. Two reviews contributed. Nothing here is implemented yet. See the
[direction](plan.md#direction-from-2026-12-27) and the
[security policy](plan.md#security-policy).

## Four separate questions

| Question | Answer |
| --- | --- |
| Who owns the memory of a task? | Reference counting. The allocation is never reused while an old waker can reach it |
| Where does it run next? | A preference only: the worker that woke it. An idle worker may take it. A wake from outside a worker goes to the shared entry |
| Who pays for it? | The scope in which it was spawned, on whatever worker it runs |
| When is its memory free? | The payload goes at the end of the task, the header with the last reference |

## Invariants

| Number | Invariant | Evidence |
| --- | --- | --- |
| 1 | At most one execution right exists per task. It is needed to poll **and to destroy** the future. Cancellation is only a request to its holder | Verus, inductive over any number of workers |
| 2 | A wake that is accepted leads to a later poll or the end of the task, across moves and merged wakes. The poll sees everything written before the wake | Verus for the state, iRC11 and Loom for visibility |
| 3 | The end is final. One result, one destruction, one return of the charge to the scope | Verus with linear resources |
| 4 | Moving a task changes neither its scope, deadline, budget nor its task-local values. Detaching a handle does not leave the scope | Verus for the accounting, property tests |
| 5 | A worker that stops hands over every queued task and every pending wake first | Verus, Loom |
| 6 | An operation keeps its buffer and driver entry until the kernel is done, wherever the task is | Present ring and registry proofs, extended to moves |
| 7 | A runnable task that can move gets service while some worker is not blocked. A pinned task depends on its worker | Temporal proof with stated fairness |

If invariant 1 is found broken at run time, the process ends. Memory may be damaged,
and catching a panic does not repair that.

## Shape of the first version

- One allocation for a task that can move, `Arc<Task<F>>` with the standard `Wake`.
  No own reference count and no raw waker. The standard library then also guards
  against overflow of the count. Replace it only if a measurement asks for it.
- The unsafe code is one private module: storage of the pinned future, exclusive
  projection, destruction in place and the `Sync` implementation. Queues, policy,
  join and scopes stay safe. Address stability and aliasing are checked by Miri and
  review, because Verus does not model them.
- A future that is not Send stays in storage of its worker behind a header that is
  Send. It may take a second allocation.
- A socket stays registered with the driver that has it. A task that moved is
  normally woken there and so returns. Compare this with the present move of the
  registration.

## Limits for clients

The runtime cannot know who a client is. The application opens a scope for each one.

- A scope can limit live tasks, blocking jobs and time. Bytes are charged by the
  protocol crates. A child inherits the scope.
- Inside a limited scope `try_spawn` fails and an asynchronous form waits. A plain
  `spawn` without a scope does not fail.
- The charge comes before the work is built and ends when the resource is gone.
- Without a limit there is no atomic operation for it. No poll walks a chain of scopes.
- Blocking work has classes with a reserved share each, below one limit for the process.

## Known traps

| Trap | Consequence |
| --- | --- |
| A stale waker keeps the whole allocation, including the space of a large future | Measure retained bytes. Large futures get their own box |
| Thread-local values differ after an await | Document it. Never use the worker or a thread-local value for authorization |
| A task-local scope dropped inside `with` of the same key shows its destructors the outer value, see [task_local](../crates/ritsu/src/task_local.rs) | Do not base authorization on task-local values in destructors |
| A blocking poll or destructor cannot be interrupted | Hostile code needs a process of its own |

## Tests that exist before the first benchmark

Generated histories of wake, poll, move, cancel, join, panic and drop, compared with
a simple model for invariants 1 to 5. The same histories run under Miri. Loom covers
the short races. Benchmarks count only for a version that passes these.
