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
matching vstd. The standalone model uses integer identities for payloads.
Its open flag denotes eligibility to publish. Failed calls and empty reads
are stuttering steps. The base and induction obligations target conservation
of committed values, at most one take, stable committed identity, and
terminal closure. The model assumes the event relation, including the value
returned on a successful take.

No refinement proof connects these events to Rust yet. The model does not
verify Arc, Mutex, destructor execution, liveness, or relaxed atomics.
The next implementation should preserve this contract and justify each
publication and acquisition against the selected memory model.

See [memory experiments](../../docs/memory.md) for Loom checks on this slot
and the separate iRC11 message-passing lemma.
