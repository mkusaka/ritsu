# Worker ownership under interleaving

## Verification decision

An inductive safety claim is feasible for the fixed-placement and locked
stealing workers. The existing Verus inbox lemmas describe each admitted
identity, and the shared local state transitions account for ticket,
poll and destruction rights. Quantifying over a map of workers and one
record per job avoids fixing a particular pair or order of actions.
The proof can check the exact serialized state changes after successful
admission, claim, transfer, cancellation, polling and shutdown.

At every cut a held reservation belongs to exactly one inbox. Unclaimed
jobs are queued at their home worker. A local claim or steal installs
one owner and consumes that queue entry. The owner is fixed from then
on. Cancel requests can race queued, claimed and running work. A closed
worker cannot accept new reservations. Destruction invalidates all poll
rights and releases the reservation. Consumed identities cannot reenter
the system. Pending returns are counted at logical release, before the
next protected capacity check.

The assumptions are linearization by the existing ordered mutex pair,
identity-preserving queue removal, generation freshness, exclusive owner
callbacks and Rust destruction semantics. Progress requires returning
polls, destructor completion and fair worker and wake service. An atomic
lane has separate reservation and publication points. Its intermediate
states require a different refinement.

## Checked obligations

[The fleet proof](../crates/verus-async/proofs/fleet.rs) checks an empty
fleet, preservation for an enabled step and induction over every prefix
of a finite enabled trace. Each action gives its own preconditions.
A close changes one worker. A transfer changes two inboxes and one record.
All other jobs must remain associated with the right queues. Unsuccessful
attempts and unrelated program steps can be omitted from this projection.

`move_credit` calls the production `transfer_live` and checks both physical
counts against the updated worker map. `abort` calls `disarm` and returns
the displaced registration. `no_reuse` rules out duplicate admissions
and repeated release, preserves the owner of a started job, and makes
destruction, publication and consumption monotone. A request suppresses
a later user Begin. A poll already authorized can finish. Local steps
use the existing task rights proof, including a separate retirement
transition during shutdown. No new runtime transitions or proof axioms
are needed.

The theorem assumes that physical operations refine the stated actions.
It covers all interleavings of those actions. It does not prove every
Rust instruction implements an action or give a liveness guarantee.

```sh
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs --verify-only-module execution --verify-function preserve --cfg forget_thief_control
```

The second invocation must reject a transfer that leaves the source
in the job record. It fails when checking queue and owner agreement.

## Atomic lanes verification decision

The single-lane partition and checked CAS clients support a separate
inductive proof at atomic cuts. Each lane is identified by worker and
lane number. Unconfigured tail positions are permanently reserved.
A speculative destination consumes capacity without owning a job.
An occupied physical cell has one logical job. After extraction the
empty cell can still carry a live lease while an owner polls the job.
Transfer swaps the lease before releasing the displaced source bit.
Returning any bit requires absence of a job on that seat. Identity
freshness is global even when positions are reused.

This layer can prove disjoint ownership and capacity exclusion across
lanes, conditional on successful physical operations matching their
recorded cuts. It cannot identify a Rust Arc with a logical identity or
guarantee shutdown progress for a stuck poll.

[The atomic fleet proof](../crates/ritsu/proofs/atomic_fleet.rs) uses a
map keyed by worker and lane with a separate job map keyed by physical
seat. Each issued identity occurs at most once. Fresh staging requires
a new identity. An unconfigured tail position never has a job. Polling
and suspended jobs keep their credit while no longer occupying the
transfer cell. Abort precludes another Begin, including after Pending.
Closing a row cannot reopen it.

The proof lifts reservation CAS, packed publication and claim CAS, both
steal directions, close CAS and release fetch-or to this invariant.
Failed attempts leave the corresponding word alone. The real
`transfer_credit` swaps two leases. The source remains unavailable until
its bit is returned. A separate inline exit client uses the production
poll and cleanup selectors, typed body permission, returned mask bit
and result publication under the same ownership map. Returning Pending
preserves the physical mask. Rejected publication cannot authorize a poll.

The finite-prefix theorem permits any ordering of these logical cuts.
For ownership safety it overapproximates which claimed job the scheduler
may choose. Matching a specific thief to its claim, thread delivery and
complete implementation refinement are additional obligations. In
particular, the SC atomic clients and separate iRC11 histories are
distinct checks. This is not a complete weak-memory execution proof.

```sh
.tools/verus-x86-linux/verus crates/ritsu/proofs/atomic_fleet.rs
.tools/verus-x86-linux/verus crates/ritsu/proofs/atomic_fleet.rs --cfg duplicate_lease_control --verify-root --verify-function installation
```

The control keeps both jobs after a transfer. The uniqueness assertion
must fail.
