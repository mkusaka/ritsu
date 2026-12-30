# Borrowed concurrency

The [future module](../crates/ritsu/src/future.rs) drives futures on
the caller's task. Inputs can borrow local data. There is no background
task to join after cancellation.

| Operation | Selection | Cleanup |
| --- | --- | --- |
| race | Poll left first, return the first ready value | Drop loser before returning |
| join | Wait for both, keep output order | Drop each child as soon as it completes |
| try_join | First observed error | Drop each child as soon as it completes, on error also the sibling and any value |
| either | race for different output types | Drop loser before returning |
| select | Poll left first, return the winner and the unfinished loser | Caller owns the loser |
| race_all | First output of a collection, None if empty | Drop losers in input order before returning |
| join_all | Wait for all, keep input order | Drop children and collected outputs with the parent |
| try_join_all | First observed error | Drop siblings and collected values before returning |
| fuse | Stay pending after completion | Drop the inner future as soon as it completes |
| shared | Any clone drives one future, outputs are cloned | Last clone drops the future |
| FutureSet | Yield outputs in completion order | Drop children in insertion order |
| OrderedSet | Yield outputs in insertion order under a limit | Drop children, then waiting outputs |
| buffered | Admit up to a nonzero active limit from a finite iterator | Return in input order, drop active children and buffered values with the parent |

A [FutureSet](../crates/ritsu/src/future/set.rs) gives each child its own
waker. A wake puts that child in a ready queue, and a poll of the set visits
queued children only. Lookup is a tree operation, so the cost per wake is
logarithmic in the set size. Children are boxed. Each child poll spends one
unit of the cooperative budget. One poll of the set visits at most as many
children as it holds, which also bounds a child that wakes itself under an
executor without a budget. A panicking child is removed and dropped. Its
siblings stay usable.

buffered and OrderedSet differ in what they bound. buffered limits running
children only, so a blocked first item does not stop later admissions and
outputs can grow with the input. OrderedSet also counts outputs waiting for
an earlier child. It returns a rejected future to the caller.

The [window proof](../crates/ritsu/proofs/window.rs) covers the single-write
slot transition and commutativity of distinct result positions. Iterator,
pinning, drop glue and fairness are outside that guarantee.

Cancellation cannot undo an operation already dispatched to a kernel or
blocking worker. A race loser may have completed an external side effect.

## Shared futures

A clone registers its waker and polls the future only if it was woken since
the last poll. A wake selects one waiting clone, preferably the last driver,
so progress costs one task wake for any number of clones. Completion wakes
all of them. If the selected clone is dropped before it polls, the turn
passes to another waiting clone. A selected clone that is kept but neither
polled nor dropped delays the others, as with any place in a queue. The
future runs outside the lock. If it panics, the polling clone sees the
original panic and every other clone panics with a fixed message.

## Macros

join! returns a flat tuple. join, try_join and join! rotate which branch is
polled first, so a branch that spends the cooperative budget cannot starve the
others. `biased;` turns this off for join!. race, either, select and select!
keep a fixed order. There, a branch that spends every budget without completing
belongs last. Both macros are plain macro_rules over futures in this module.

select! follows the rules of Tokio for conditions, patterns and else. All
conditions run first, then all future expressions. A false condition or an
output that does not match its pattern disables a branch. else runs when all
branches are disabled, and a select without else panics in that case. The
differences are small.

| | select! here | Tokio |
| --- | --- | --- |
| Order | Always top to bottom | Random unless biased |
| mut, ref or & inside a pattern | Only for Copy values | Any value |
| Branches | Limited by the recursion limit | 64 |

Every future is dropped before the handler or else starts. Use a condition or
Fuse for a branch that is finished.

## Streams

The [stream module](../crates/ritsu/src/stream.rs) defines its own trait
with the signature used by futures-core. This keeps the core crate and its
four lock files free of another dependency. stream::poll_fn adapts a foreign
stream in one line. Combinators are methods of the trait: map, filter, then,
take, chunks, buffered, buffer_unordered, for_each_concurrent, timeout and
collect.

All partial progress lives in the stream. Dropping a pending next loses no
element, group or running future. Dropping the stream drops running futures
in admission order. iter, filter, chunks, collect and the buffers spend the
cooperative budget, so a source that is always ready still yields to peers.

timeout limits the wait for one element. The wait starts at the first poll
for it. Expiry yields an error, keeps the source and starts a new wait at the
next poll. timeout_with takes a [clock](../crates/ritsu/src/time.rs), which
is either the system clock or the simulated one at one tick per nanosecond.

Adapters exist for MPMC, SPSC, MPSC, priority, rendezvous, broadcast and
watch receivers and for real and virtual intervals. 
A value in an MPMC channel wakes one waiting receiver. Dropping a receive
that was woken passes the wake on, so a plain receive in select! is safe. A
stream outlives an abandoned next, so dropping the future alone is not
enough. An element is no sign either that a buffer has stopped waiting for
its source. Dropping a polled next therefore calls Stream::release, which adapters
forward to their source, and the MPMC adapter leaves the line. Code that calls
poll_next directly must call release or drop the stream before it goes idle.

One case is inherent. A receive or send future that is kept pending, neither
polled nor dropped, can hold the only wake for a queued value. No queue of
futures can detect this. SPSC and MPSC have no competing receiver, and
priority, broadcast and watch channels wake every waiting receiver. A
rendezvous stream leaves the line in the same way.

## Task-local values

[task_local!](../crates/ritsu/src/task_local.rs) declares a key. KEY.scope
binds a value to a future, and with, try_with and get read the innermost one.
The value is stored in the scope and swapped into thread-local storage for
each poll. This supports migration at await points without unsafe code.
Sending the scope to another thread requires a sendable value.

The previous value returns after every poll, including one that panics. The
future is dropped with its value bound, on completion, on cancellation and
after a panic. The value is dropped after the future. Spawned tasks inherit
nothing. Entering a scope from inside a with closure of the same key panics
without changing either value.

## Supervision

[supervise](../crates/ritsu/src/supervisor.rs) keeps one child running. The
caller provides a start function that returns a future of Result. The future
can do the work inline or await a spawned task, and the caller maps the join
error to its own type. A panic in the start function, the child or its
destructor counts as a failure and its payload is kept in the report.

| Policy | Restart after success | Restart after failure |
| --- | --- | --- |
| Never | no | no |
| OnFailure | no | yes |
| Always | yes | yes |

The restart limit counts restarts within a sliding window. The backoff
counts consecutive restarts and resets after a run of at least healthy_after.
A window shorter than the capped delays never fills, so choose both together.

There is no limit unless you set one. Giving up affects more than the child: a
Supervisor then stops all siblings, since it cannot provide what was asked of
it. That is right for a child the program cannot work without, and wrong for a
periodic cleanup. `ChildSpec::give_up_after(max, window)` asks for it. A child
without a limit that always fails is started again every 10 seconds with the
default backoff. Supervisor::on_restart reports each failed run while the
supervisor continues, so log or count it there.

A Supervisor runs several children as one scope. Children must be Send.

| Strategy | Restarted with a failing child |
| --- | --- |
| OneForOne | nothing else |
| OneForAll | all children |
| RestForOne | children added after it |

Siblings are cancelled in reverse order but stop concurrently. The group
starts again in order, after the last member has stopped and the longest delay
of the group has passed. Limits are kept per child, and a restart with a
sibling does not count against them. A sibling with the policy Never is not
restarted and ends as Stopped. If a child fails for good, all children are
stopped.

A SupervisorHandle adds children before and during the run. run ends when all
children have ended and no handle is left, or after shutdown. It keeps every
report, so use run_with for a long-lived supervisor.

Children stop through a CancellationToken. ChildSpec::grace limits the time
they may take. add_abortable and supervise_abortable take a hook for each run,
for example the abort handle of a runtime task. add_spawned does this for
children that should run on a worker. It waits for capacity, reports a panic of
the task as a panic of the child, and needs an error type that implements
From<JoinError>, as io::Error does. The hook is called once after the grace
period. The supervisor then waits for the run for at most ChildSpec::cleanup, 5
seconds by default. A shutdown leaves a run behind that has not ended by then,
which should only happen to a task that blocks its worker. A group restart keeps
waiting for it. Without a hook the run is dropped, which
ends inline work but not work it spawned. The grace period is one minute by
default. With None a child that ignores its token delays the end without a limit.
A supervisor does not limit the number of its children. Dropping run cancels the
tokens and drops the children without waiting or calling hooks.

The [supervised example](../crates/ritsu/examples/supervised.rs) restarts a
crashing runtime task and drains it.

## Rate limits and retries

[RateLimiter](../crates/ritsu/src/time/rate.rs) is a token bucket with
integer accounting. The front waiter holds a FIFO turn while it sleeps, so a
large request is not starved by small ones. Its tokens count from the time
they accrued, even if its task runs late. Tokens are taken only when an
acquire completes. A cancelled acquire takes none and passes its turn on.
try_acquire fails instead of overtaking a waiter.

[Retry](../crates/ritsu/src/time/retry.rs) repeats an operation with
exponential backoff and jitter. It stops on success, after a number of
attempts, on an error the predicate rejects, or at a total deadline. An
attempt running at the deadline is dropped, and a delay that would reach it
is skipped. The error keeps the last failure. Randomness comes from the
caller or from a small internal generator that is not meant for secrets.

Both take a Clock. The tests run them on simulated time.
