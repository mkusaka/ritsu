# Memory verification experiments

The production baseline uses a mutex. Its [contract](../crates/verus-memory/README.md)
and [conservation proof](../crates/verus-memory/proofs/publication.rs) concern
single-use publication. The two-location experiment below investigates one
possible future implementation technique. It does not change the runtime.

## Executable refinement

Run `bash scripts/check.sh proofs`. The stock verifier checks the same
[generic functions](../crates/verus-memory/src/transitions.rs) as the stable
build, including the mutable slot and the returned payload. The harness
matches their signatures and adds postconditions. Closing swaps the slot
with Closed using vstd's specification of `std::mem::swap`. Taking reuses
close, restoring Empty only if no payload was available.

The representation relation links an empty, full or closed slot to a valid
history. Refinement lemmas produce a successor history for each operation.
Failure returns the rejected value unchanged. A successful take returns the
committed value, while a close of a full slot transfers it to the caller
for disposal. Conservation excludes any second successful take or discard.
The history holds a logical value and allocates no runtime storage.

The proof begins at an exclusive mutable reference. The endpoint wrappers
must lock the correct slot, consume the unique publication right, invoke the
appropriate operation, and release the guard before dropping a retired
payload. These obligations remain outside the proof.

## Loom

Run `bash scripts/memory.sh` with stable Rust, rustfmt, Clippy and nextest.
The isolated [Loom workspace](../crates/verus-memory/loom) pins dependencies
in its own lockfile and compiles the actual slot source against Loom's Arc
and Mutex. It checks publish versus take, two concurrent takes, abandonment versus
take, and close versus publish with a counted destructor. This covers small executions
under Loom's model and leaves the behavior of std synchronization trusted.

Two additional tests share a message-passing scenario. The writer stores 42
to an initially zero atomic payload with Relaxed ordering and sets a flag
with Release. The reader tests the flag before joining the writer and loads
the payload with Relaxed ordering only when the flag is true. Acquire on the
flag must prevent a stale zero. Changing only the flag load to Relaxed must
expose a stale read in Loom. The negative test matches that specific panic.

## Optional iRC11 run

Use a separate checkout of [Verus at d2b273e](https://github.com/verus-lang/verus/tree/d2b273e8d5831a607c144597d57e885f8050d34a).
The stock verifier used by `scripts/check.sh` lacks `vstd::atomic_weak`.
Follow the checkout's build prerequisites and use its Rust toolchain.
From the Ritsu root, with `IRC11_DIR` pointing to the checkout, run

```bash
(
  cd "$IRC11_DIR/source"
  ./tools/get-z3.sh
  source ../tools/activate
  vargo build --vstd-weak-memory
)
IRC11_VERUS="$IRC11_DIR/source/target-verus/debug/verus" bash scripts/memory.sh
```

The [lemma](../crates/verus-memory/irc11/message_passing.rs) takes vstd's
store and load relations as premises. It assumes singleton initial histories for
zero and false, and a writer view that sees the initial data timestamp.
It derives that observing true reads the release message and that no data
read can see a timestamp greater than the single writer's store.
Release carries the writer's view. Acquire includes that view in the reader's
current view, so timestamp monotonicity rules out every earlier data write.
The control switches the flag read to Relaxed and requires verification to
fail on the payload postcondition. Proof failure alone supplies no execution
witness. Loom supplies an independent stale-read example.

This experiment trusts the branch's view axioms, history model and external
atomic specifications. It does not construct permissions for Rust threads,
establish the premises from runtime code, verify the compiler mapping to
hardware, or justify replacing the mutex. A future optimization needs a
refinement proof for ownership, abandonment and destruction as well.

## Mutation check

Run `bash scripts/slot-control.sh`. In a temporary copy the script removes
the assignment that restores Empty after an unsuccessful take. It requires
the unmodified proof to pass and the modified proof to fail at the take
postcondition. The temporal CI suite runs this check alongside the wake control.

### Weak-memory automation

The regular models job checks Loom without building the experimental
verifier. The [dedicated workflow](../.github/workflows/weak-memory.yml)
builds the pinned Verus archive with its weak vstd and reuses the same
Z3 binary as the stock checks. A successful run must execute both
scripts/memory.sh and crates/verus-memory/check-controls.sh with
IRC11_VERUS set. The separate queue allows a running check to finish
while main advances. Verify the actual revision in each result.

[First weak-memory job on 1df282db](https://github.com/mkusaka/ritsu/actions/runs/51984835065/job/160729405513)
passed the pinned build, 44 Loom cases, the worker history checks and
retirement controls through the weak-atomic finalization witness. Later
gate bounds and worker retry checks require separate runs.

### Reproducing weak CI

Run `bash scripts/weak-parallel.sh` with IRC11_VERUS set to the
pinned weak verifier. The default runs visibility, ordinary storage
and all weak storage guards. CI assigns even zero-based guard indices
and visibility through worker rollback to one job, odd indices and
visibility from worker owner onward to the other. The first also runs
Loom and the second runs ordinary storage. Standalone memory.sh runs
both visibility partitions by default.
Both jobs must pass. Each parses the full guard list before selecting
its half. Set RITSU_WEAK_SHARD to even or odd to reproduce one job.

The [earlier run](https://github.com/mkusaka/ritsu/actions/runs/52051324463/job/160942953122)
spent 570 s in the combined script. The sums of individual guard times
were 561 and 576 seconds for the two halves, measured with overlapping
workers. They are scheduling estimates, not independent elapsed times.
Each runner uses two concurrent guard processes unless RITSU_STORAGE_JOBS
is set. Each needs the same pinned build. A cache miss may build twice.
RUST_MIN_STACK defaults to 64 MiB for the debug weak storage checks.
The negative controls must still fail with the expected diagnostic.

### Skipping a vacant private reactor

[Driver occupancy](../crates/verus-memory/irc11/driver_occupancy.rs)
uses a different argument from the advisory channel hint. Only the
owner inserts in its private queue. The owner's latest insertion
publishes a count after all earlier locked changes. Each subsequent
foreign removal publishes a count no larger than its predecessor.
Every observation at or after the owner publication therefore bounds
the live count from above. The Relaxed load can be stale and nonzero
after the last removal. Zero is safe at the modeled read cut.

The proof assumes serialized publication order at insertion, owner
program order, and that the table count changes as specified. The
Linux and kqueue source controls check lock placement, current-worker
routing and Relaxed operations. The proof does not apply to a shared
queue with foreign registrations. Removing the owner view premise
must admit a stale zero from before insertion.
