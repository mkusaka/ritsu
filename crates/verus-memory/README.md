# verus-memory

The first baseline is a synchronous, mutex-backed one-shot slot. The lock
serializes decisions. Neither endpoint waits for a message or a reader.
A receiver may share its reference across scoped threads when the payload
is Send. A successful publish does not promise delivery.

| Operation | Empty | Full | Closed |
| --- | --- | --- | --- |
| Publish | Commit and become full | Unreachable | Return payload |
| Abandon unused publisher | Close | Unreachable | No change |
| Try take | Report empty | Return payload and close | Report closed |
| Drop receiver | Close | Close and discard payload outside lock | No change |

The publisher consumes its sole publication right even on failure. The slot
never reopens. No user code runs under the mutex. Poisoning indicates an
internal failure and is not recovered.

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

See [memory experiments](../../docs/memory.md) for Loom checks on this slot
and the separate iRC11 message-passing lemma.
