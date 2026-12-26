# Worker cleanup and remote results

The unit of reasoning is a single job identity in a pair of distinct bounded
inboxes. The job is already admitted to its home inbox. A transfer is allowed
only before the first poll and only for a movable job. The two inboxes may
contain unrelated jobs.

| Boundary | Evidence | Remaining assumption |
| --- | --- | --- |
| Admission and transfer | `stealing.rs` proves admission, local claim, transfer and disjoint ownership | The paired locks and reservation pointer change implement the transfer atomically |
| Completion | `worker.rs::discharge` proves a release by the current owner removes exactly one identity and decrements total live count by one, even after closure | A live reservation in `Submitted` names its actual owner |
| Result | `worker.rs::result::resolve` executes production resolve_pair, withdraw_pair and two observe calls | The remote receipt mutex serializes access and wakes reach their destination |
| Composition | `worker.rs::terminal` combines claim or steal, discharge and result observation | Rust field destruction and the explicit success path release capacity before signaling |

The composed client checks the home and destination sets at return. Neither
worker can release or steal the same identity again without a new admission.
A cancellation already observed by the poll, a caught panic or a shutdown
discard publishes an error. If cancellation arrives during a successful poll,
the value can still win. Receiver withdrawal may precede or follow publication.
Either way the abandoned result is returned for disposal, and a second
observation finds the receipt consumed. The proof keeps the error type
generic. It checks ownership without assuming an error representation.

The composition treats pending polls as stutters and projects away other jobs'
actions during this trace. The discharge lemma also applies independently to
any later valid pair with the same exclusive owner. This does not establish
scheduler fairness, concrete lock or destructor correctness, or progress when
a user poll blocks. The model assumes destruction finishes normally.

## Reproduce

```sh
.tools/verus-x86-linux/verus crates/verus-async/proofs/worker.rs
cargo +stable nextest run --locked -p ritsu --test runtime --test worker_cleanup
```

The worker tests block the home worker, saturate the thief, and synchronize
with the stolen poll through channels. They check source reuse during the
poll, destination reuse after completion or failure, and the thread that
destroys a withdrawn output. The existing runtime suite exercises pending
cancellation, pinned work and shutdown. These are concrete schedules.

## Group withdrawal

The [group proof](../crates/verus-async/proofs/group.rs) uses induction
on a finite set of live jobs distributed across two workers. Removing the
selected reservations in any order preserves unrelated jobs, reduces
live counts by the exact number removed and leaves no selected job.
It assumes every selected terminal release runs. Requesting cancellation
alone does not establish this premise.
