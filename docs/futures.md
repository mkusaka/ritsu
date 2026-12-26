# Borrowed concurrency

The [future module](../crates/ritsu/src/future.rs) drives futures on
the caller's task. Inputs can borrow local data. There is no background
task to join after cancellation.

| Operation | Selection | Cleanup |
| --- | --- | --- |
| race | Poll left first, return the first ready value | Drop loser before returning |
| join | Wait for both, keep input order | Never poll a completed child again |
| try_join | First observed error, left first on ties | Drop sibling and any completed value |
| buffered | Admit up to a nonzero active limit from a finite iterator | Return in input order, drop active children and buffered values with the parent |

Buffered work scans the active window. Each admitted child is pinned in
a box. A blocked first item does not stop later admissions when another
child completes. The bound applies to admitted children, excluding any
work the iterator already started. Collected outputs can grow with input
size. A checkpoint after each productive pass gives peers a chance to run.
The [window proof](../crates/ritsu/proofs/window.rs) covers the single-write
slot transition and commutativity of distinct result positions. Iterator,
pinning, drop glue and fairness are outside that guarantee.

Cancellation cannot undo an operation already dispatched to a kernel or
blocking worker. A race loser may have completed an external side effect.
