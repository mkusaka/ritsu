# Waiting spawn verification

## Feasibility

The locked waiting map, ticket identity, separate cancellation and
forwarding cuts, and ownership of a generic future across poll attempts
are checkable. Project the production closures with the mutex already
held, and treat successful submission as an ownership transfer. A
pending poll must return the original unstarted value to the waiting
future. A released waiter owns no capacity. On cancellation a missing
map entry obliges a fresh oldest selection, which must account for
intervening queue changes. A close detaches the current map. Later
registrations recheck admission after registering.

The pinned weak-memory verifier does not support sequentially consistent
fences. State their total-order and coherence requirements explicitly and
derive the two-party no-miss property from them. Keep the production Loom
tests for both fences and for multi-waiter interactions. BTreeMap and
mutex semantics, the finite ticket counter, callback delivery, OS
scheduling and the runtime's actual allocation and cancellation behavior
remain boundaries. FIFO selection by ticket is not a starvation bound
against new synchronous arrivals.

## Verified cuts

`scripts/vacancy-proof.py` reads the production registration, cancellation
and waiting retry closures and the error accessors. It expands the lazy
ticket insertion and replaces calls to the submitter with an arbitrary
outcome. Success transfers F to runtime ownership. Full puts exactly F
back into the poll state. Other rejections return F. The model does not
inspect or clone F. Re-registration keeps the same ticket, replaces
only its waker and reports the exact map length while locked. Cancellation
removes a parked waker or issues a forwarding obligation. A subsequent
oldest selection uses a fresh map after arbitrary interference. Closing
returns all current wakers and empties the map. The proof models
`pop_first` by the minimum-key contract and removal and `mem::take` by
swapping with an empty map. The script checks these call sites, lease
release, shutdown order and the two fence placements for source drift.

For the two-atomic handshake `no_double_miss` uses a separate modification
order per location. A read seeing a value strictly before a write in
that order constrains the enclosing fences. Both reads cannot miss
while the waiter remains registered and a valid slot remains available.
A later removal or capacity claim may change that result. This is a
conditional coherence argument, not an iRC11 verification of SeqCst
fences. The four Loom tests compile the real vacancy logic. The spawn
integration suite checks rejected ownership, queue position, shutdown,
cancellation, concurrent submissions and detach across backends.

```sh
python3 scripts/vacancy-proof.py
cargo nextest run -p ritsu --test spawn
cargo nextest run --manifest-path crates/ritsu/loom/Cargo.toml --test vacancy
```

The controls remove forwarding after a wake, discard a full submission
and omit one fence-order constraint. Each must fail its own postcondition.

## Rejected publication decision

A producer can lose a race with close after taking a physical lease.
The typed cell rollback proof is composable with the inline runner's
unstarted check and body move. Only successful recovery of an empty
allocation and a live future should allow the bit to be returned.
The unused join is never exposed. The subsequent target search can
retry with the original value. Trait-object dispatch, downcast to the
type passed at submission, mutex exclusivity and Drop remain Rust
premises.

`worker_reclaimed.rs` now runs this cut using the original body type
and an affine permission for the physical cell. The mutation that
returns the seat while the body is still in the runner fails the
release precondition. See [producer rollback](e2e.md#producer-rollback-after-closure).

## Multi-worker retries

The SC client `atomic_fleet::submit_cut` separates producer recovery
from cancellation after acceptance. On a failed publication the
producer gets F, this serial leaves the live map, the bit becomes
free and no Begin or accepted-task cleanup is allowed. It uses the
same inline recovery bodies as the weak-memory client.

The waiting proof projects the atomic target loop over a finite list
of attempts. A target may be closed, full, successfully reserved but
closed at publication, or accepting. The per-target publication outcome
is the interface to the two separate cell clients. A raced closure
recovers F and continues. Accepting transfers F once. Exhaustion
returns exactly F with Full if any capacity attempt failed, otherwise
Closed. The retry and registration checks use this scan directly.
The mutation returning immediately after a raced closure must fail.
This does not verify the scheduling hints, the outer target iterator
or the implementation behind the locked backend.
