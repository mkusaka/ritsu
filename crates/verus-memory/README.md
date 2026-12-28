# verus-memory

Ritsu uses the single-use publication transitions under its own lock.

| Operation | Empty | Full | Closed |
| --- | --- | --- | --- |
| Publish | Commit and become full | Unreachable | Return payload |
| Abandon unused publisher | Close | Unreachable | No change |
| Try take | Report empty | Return payload and close | Report closed |
| Drop receiver | Close | Close and discard payload outside lock | No change |

## Proof boundary

Run `verus proofs/publication.rs` from this directory with Verus and its
matching vstd. The proof harness checks the same generic Rust bodies for
publish, take and close used by the mutex-backed slot. Each operation has
an exact postcondition for its result and resulting slot. The refinement
lemmas turn these postconditions into transitions of an abstract history
that retains the original committed value and counts takes and discards.

The proof assumes exclusive access while updating the slot. It does not
verify Arc, Mutex, endpoint wiring, destructor execution, liveness or
relaxed atomics.

See [memory experiments](../../docs/memory.md) for the Loom and iRC11 message-passing checks.
