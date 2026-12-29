# Project record

These pages say what was tried, measured or proved at the time. For current
behavior, use the [specifications](../README.md).

- [Progress, in full](../progress.md). Every entry is historical. The log
  keeps its original path so dated citations and links within it still work.
- [Worker placement, shutdown and blocking work](runtime.md)
- [Native waiters, permits and channels](primitives.md)
- [Retry reservations and conditional service](fair-queue.md)
- [I/O drivers, transfers and cancellation](io.md)
- [Waiting spawn verification](vacancy-proof.md)
- [Decisions](../decisions.md)

## Earlier sources cited by the progress log

Four citations refer to material no longer in the current tree. To read the
files as they stood before removal, run these commands from the repository:

```sh
git show 2aa0a1c3:crates/verus-memory/proofs/index_lifetime.rs
git show 2aa0a1c3:crates/verus-memory/proofs/index_progress.rs
git show 2aa0a1c3:docs/atomic-slot.md
git show 2ee2e8b0:docs/time.md
```

The timer comparison is under “Jump and overflow measurement” in that last
revision. The atomic slot scheduler described in the log is not a current
backend.
