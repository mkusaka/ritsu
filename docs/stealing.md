# Work stealing and admission bounds

The algorithm and measurements here concern the fixed core. On the [switch rehearsal](task-core-stage2.md), started Send tasks can resume on another worker.

Run `.tools/verus-x86-linux/verus crates/verus-async/proofs/stealing.rs` or
`bash scripts/check.sh proofs` with the configured toolchain. Run the worker
tests with `cargo +stable nextest run -p ritsu --locked -E 'binary(runtime)'`.

[The Verus model](../crates/verus-async/proofs/stealing.rs) treats a reservation
as membership in a worker's set of held jobs. The queued set contains
unclaimed inbox entries. Held jobs outside that set include jobs between
claim and first poll, blocked futures and executing tasks. Each job carries
an immutable ghost serial, original admission worker and mobility policy.

## Invariants and transitions

Each worker's live count equals the cardinality of its held set and stays
within its positive capacity. Different workers hold disjoint sets. Every
queued job belongs to its admission worker. A pinned job remains there for
its entire reservation.

| Action | Reservation effect |
| --- | --- |
| Submit to one worker | Closed or full leaves the worker unchanged. Otherwise add a fresh job to both sets and increment live. |
| Local claim | Remove only from the queue. The job is now ineligible for stealing. |
| Steal | Remove a movable inbox job from an open source. Add it directly to the held set of an open peer with room and an empty inbox. |
| Release or discard | Remove one held job and decrement its current owner's count. |
| Close | Preserve outstanding counts and prevent new admissions and transfers involving that worker. |

For an arbitrary worker pair the transfer proof preserves the union of held
identities, both capacity bounds, the sum of live counts and disjointness
with a third worker. Only the selected job changes ownership. A subsequent
release without intervening actions restores the destination's previous
state. The source no longer has the reservation needed to release that job.

In [the runtime](../crates/ritsu/src/runtime.rs), `spawn_on` sets mobility to
false. With stealing enabled, `spawn_preferred` fixes the admission worker
and permits a peer to claim the job. Once claimed, a job stays on that worker
even if its first user poll has yet to occur.

## Assumptions and limits

This is a state model of successful operations and admission failures.
It assumes fresh job identities, faithful mobility flags, serialized inbox
updates and an atomic two-worker transfer that retargets the reservation.
Sets abstract away queue order and victim selection. The proof does not
verify the Rust mutex implementation, lock acquisition, weak pointer upgrades,
destructor execution, wake delivery, fairness or eventual shutdown. Release
is modeled while the corresponding inbox exists.
