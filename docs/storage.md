# Storage used by the runtime

## Worker admission

The [worker inbox](../crates/ritsu/src/runtime.rs) holds unstarted jobs,
not all runnable tasks. Its [AdmissionDeque](../crates/verus-memory/src/admission_links.rs)
links entries by index in one vector. The owner takes the oldest job,
pinned or movable. A thief takes the newest movable job without changing
the order of the others. Classification and removal use the same reservation
lock. An empty inbox does not imply a free place: started tasks still count
against [capacity](runtime.md#admission-and-wakeups).

The [mailbox](../crates/ritsu/src/mailbox.rs) uses `tickets::Word` for its
own operations. It is not another worker queue.

## Arena and JoinSet

An [Arena key](../crates/verus-memory/src/arena_layout.rs) identifies the
arena, slot and generation. Lookup rejects foreign and removed keys. Reuse
does not revive a key: an exhausted generation retires the slot. Creating
an [arena](../crates/verus-memory/src/storage.rs) panics if process-wide
identities run out. Iterating `values()` scans even the vacant slots.

[JoinSet](../crates/ritsu/src/runtime/join_set.rs) counts children whose
results have not been returned. A completed child can still be in the set
without using a worker place. Rejection returns the future without inserting
a child. Dropping a pending `spawn_wait` drops the future without inserting it.
At the public boundary both cores wrap the arena key in `runtime::JoinKey`;
callers do not need the storage crate or the `internals` feature.

The [member table](../crates/ritsu/src/runtime/children.rs) queues each new
key for a first probe. A queued key invites a poll, not removal. A pending
member can signal through the [ready queue](../crates/ritsu/src/runtime/ready.rs).
`join_next` removes a finished member and returns its key and result, or
returns `None` for an empty set. Simultaneous completions have no promised
order. Dropping a pending join preserves members and results.

`abort_handle` returns `None` for a retired or unknown key. `abort_all`
requests cancellation without removing results. Dropping the set aborts
remaining children. Neither action interrupts a blocked poll.

## Proof and test boundaries

The [arena checker](../crates/verus-memory/check-arena.py) and
[JoinSet tests](../crates/ritsu/tests/join_set.rs) address different
questions. Key validity alone cannot establish worker progress or wake
delivery. See the [proof steps and controls](record/storage.md#arena-and-joinset)
and [admission and scan refinements](record/storage.md#admission-and-joinset-refinements).

## Storage and admission comparisons

[Measurements, including scanning versus linked removal](record/storage.md#storage-and-admission-comparisons).

### Admission and JoinSet refinements

[See the original entry](record/storage.md#admission-and-joinset-refinements).
