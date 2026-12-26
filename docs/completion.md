# Simulated completion ownership

Run `.tools/verus-x86-linux/verus crates/verus-async/proofs/completion.rs`
with the configured toolchain, or run `bash scripts/check.sh proofs`.

[The model](../crates/verus-async/proofs/completion.rs) follows one arbitrary
operation ID in one [simulated driver](../crates/ritsu/src/sim.rs). The driver
serializes calls through exclusive access. A cancellation race therefore has
two possible orders.

| Starting state | Event | Buffer owner after the event |
| --- | --- | --- |
| Prepared | Cancel | Reply with cancellation recorded |
| Prepared | Submit | Driver with an in-flight operation |
| In flight | Cancel | Driver until completion or quiescence |
| In flight | Complete | Reply with the cancellation flag at completion |
| Reply | Cancel or duplicate completion | Same reply |
| Reply | Receive or discard | Caller or disposal path, outside the protocol |
| Prepared or in flight | Quiescent teardown | Disposal path |

A reply includes the value in transit after removal from the map. If the
receiver has closed, the failed send followed by disposal counts as reply
creation followed by release. Reclamation means the protocol relinquished
ownership. A caller may continue to use a received buffer.

## What the proof establishes

The initial state satisfies the invariant and every modeled action preserves
it. Finish and release counters never decrease or exceed one. A submitted
operation survives cancellation, including repeated requests. Completion
before cancellation preserves the original result. A reply can be released
once and quiescent teardown can release a held buffer without a reply.

The checked allocator never wraps. Successful allocation changes only the
previously unallocated ID at the global counter. Allocation by another driver
marks that ID foreign forever. Wrong IDs and operations on removed entries
cannot submit, cancel or complete the tracked buffer. Exhaustion represents
the unchanged map before the simulator panics.

## Assumptions and open work

This is a separate state model. It assumes serialized allocation, exclusive
driver access, an ownership-preserving oneshot handoff and quiescence before
teardown. It does not verify Rust map operations, atomic lowering, destructor
behavior, eventual completion or a kernel's use of a buffer. A kernel backend
would need independent evidence that no device or kernel access survives the
chosen completion or teardown boundary.
