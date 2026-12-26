# E1 handoff and cleanup

Run `bash scripts/e2e.sh` and `cargo +stable nextest run --locked -p ritsu --test e2e`.
The [witness](../crates/ritsu/proofs/e2e.rs) is an executable Verus client of
the same generic transition bodies used in the Rust runtime. Its item count
includes imported proofs. Do not sum it with the standalone harness totals.

## Path theorem

For an arbitrary payload type T, one producer supplies Some(value) or abandons
the channel (None). A child forwards the receive result unchanged. The witness
checks the parent observes that exact result even if cancellation is requested
during the completing poll. A second resolution from sender destruction cannot
replace it. The parent replaces its observer before completion and consumes
the committed result. Terminal wake attempts cannot schedule a new poll.

The theorem quantifies over four representative serialized schedules. Publish
before registration, after registration before inspection, after an empty
check before Pending, or after parking. In both pending cases one ticket is
owed, a duplicate wake creates none, and the next poll consumes the result.
The withdrawal theorem covers queued abort, idle abort, deferred cancellation,
shutdown of an idle owner and retirement during poll unwind before publication
of a join result. It establishes a cancelled join and terminal wake exclusion.
The missing-registration mutant must fail the delivery precondition.
A second control deletes pending restoration in a private copy of the actual
runtime step. It must fail the finish_pending postcondition. A syntax or
dependency error fails the check.

## Queue and owner lease

The [production executor](../crates/ritsu/src/executor.rs) and this witness
expand the same [dispatch bodies](../crates/ritsu/src/dispatch_steps.rs).
Verus checks generic Rust VecDeque, Option and Vec operations against vstd
collection contracts. For arbitrary element types, enqueue appends the exact
signal. A ready root preserves the entire queue. A task turn removes exactly
the front and preserves the suffix. Identity rejection leaves a job untouched.
A matched dispatch takes the job, leaving an empty slot. A returning pending
poll restores the job unless cancellation requires disposal. In that case
the caller receives the job for destruction outside the registry borrow.
Lease release appends an index to the free vector only for a vacant slot.

The composed trace projects one generation to an index-zero token. It starts
with an empty deque and free list, exercises root priority, and follows the
actual dequeue and lease steps across poll, wake and cancellation. Successful
completion, abort and modeled panic leave no queued signal and exactly one
returned index. Shutdown destroys the idle registry without recycling.
Tests also exercise a nested tick during a cancelled destructor and growth
by 128 tasks while the first job has an outstanding lease.

## Transition ledger

| Edge | Checked code or theorem | Remaining assumption |
| --- | --- | --- |
| Publication to take | [Generic slot](../crates/verus-memory/src/transitions.rs) through the publication harness | Endpoint wiring, lock synchronization and correct choice of slot |
| Register, claim and deliver | [Observer transfers](../crates/verus-async/src/waiter.rs) called by [one-shot](../crates/ritsu/src/oneshot.rs) and the witness | Exclusive access, identifier stands for a live waker, callbacks run outside guards |
| Wake, turn and Begin | [Machine](../crates/verus-async/src/machine.rs), [turn](../crates/ritsu/src/turn.rs), enqueue_task, next_turn and lease | Mutex serialization, queue selection, parking and eventual publication |
| Slot to job and back | take_job, finish_pending, release_index and return_pending | Arc pointer identity, index bounds, exclusive reservation during reentry, invocation of Drop and the collection contracts |
| Return and consume | [Join operations](../crates/verus-async/src/join.rs) under the rights harness | The caller supplies the actual receive result and invokes callbacks correctly |
| Abort, panic and shutdown | Shared retire, withdrawal and [owner cleanup](join.md) | Owner withdrawal, unwinding, destructor order, external effects and final deallocation |

The [integration tests](../crates/ritsu/tests/e2e.rs) exercise actual Rust
threads, pending polls and reference counts. They also check withdrawal after
a remote send and panic after taking a payload. The Verus client is a finite
composition proof. It does not quantify over all runtime interleavings or
prove the production executor refines this schedule. Its parent observations
are normalized around the result transfer and do not model reentrant
callbacks. The [separate temporal theorem](temporal.md) requires explicit
fairness. No liveness follows merely from the executable witness.

## Second client with bounded delivery and cancellation

`admitted_delivery` composes three executable checks for any byte. The
shared FIFO steps accept it in an empty queue, close admission, drain
the same byte and establish empty closure. A single permit passes to
a waiting child, optionally through a cancelled grant. The child returns
the permit before the one-shot witness forwards the byte to the parent.
The integration test `selected_permit_withdrawal_then_mailbox_to_parent`
exercises this trace with a remote sender and a real mailbox.

The FIFO proof abstracts the mailbox payload by its byte value. In Rust
the ticket indexes a separate array. The slot correspondence, mutex
serialization, ticket removal in the waiter map and waker invocation
remain assumptions. The composition covers one serialized delivery,
not arbitrary interleavings, weak memory or total correctness.

## Ticket dispatch, retirement and replacement

The executable `ticket_delivery<T>` witness connects a typed one-shot
response to the [ticket handoff](../crates/ritsu/proofs/ticket_handoff.rs).
It checks a single generation of an arbitrary slot. The surrounding
[executor](../crates/ritsu/src/ticket_executor.rs) and Verus expand
the same [gate decisions and owner operations](../crates/ritsu/src/ticket_owner.rs),
routing, FIFO mutation and channel bodies.

1. Admission pops the free-list tail. Given an open shard whose committed
   entries are distinct local bytes in 0 through 6 excluding this slot,
   cardinality proves there is room for the claimed wake. The trace
   coalesces a second wake, services the preceding entries without new
   appends, and recovers the exact slot identity.
2. After begin, the poll returns a value or the sender is withdrawn.
   Three schedules cover no intervening wake, a committed wake, or a wake
   claimed before retirement but published afterward. A live count drops by
   one. The slot remains unavailable while a ticket is outstanding. The
   final dequeue discards the stale ticket and returns the index once.
3. Replacement reuses the index with a fresh gate. A retained old signal
   cannot claim a new publication. The observer still consumes precisely
   the original result or closure after reuse.

The third negative control releases a quarantined slot early. It must
fail the production `finish_slot` postcondition. The other two controls
exercise the reference executor.

The witness assumes linearizable fetch-or, swap and CAS, a distinct Arc
per generation, exclusive owner access and correct invocation of guards.
It models the previous byte at the atomic operation and checks its
publication and quarantine decisions. It assumes the distinct-peer
invariant at publication and projects away unrelated work and peer
callbacks. It does not prove preservation across unrestricted concurrent
histories, memory visibility, allocation reclamation, eventual publication
or service. Cancellation models the terminal channel state after cleanup
and does not specify callback order relative to draining. Work stealing
before local admission is a separate boundary.

## Finite cooperative service

The shared [budget](../crates/verus-async/src/budget.rs) charges each
checkpoint. The owner restores a 64-unit thread-local quota at every
poll and restores its caller's context on unwind. Exhaustion self-wakes
and returns Pending before the operation. A CPU loop without checkpoints
is unrestricted. Native channel send and receive, Linux readiness, buffer
acquisition, bounded reading and JoinSet observation cooperate.

The [client](../crates/ritsu/proofs/e2e.rs) finite_service composes
the executable charge, wake coalescing, queue pop, owner slot take and
restore, terminal release and typed one-shot delivery. For any finite
work count and positive quota, it returns the original value on completion
or closes the reply on cancellation at an exhausted checkpoint. Both
paths return exactly one free index. The lexicographic measure decreases
on each unit of work or on service of an exhausted poll. This witness
explicitly runs the next lease. It assumes service, serialized transitions
and one generation. It does not prove arbitrary executor traces, wake
delivery, physical allocation release or OS fairness. The separate TLA
FIFO and permit models reason about conditional service.

Remote submission now stores the input future inline in the pinned
submission. A generational [JoinSet](join-set.md) probes queued keys and removes
the selected key only after observing Ready. Dropping a pending join_next
retains the task. A split abort handle retains only a weak reference.
These paths have [runtime tests](../crates/ritsu/tests/cooperative.rs).
The compact executor uses a boxed local body. Default remote submission
keeps separate scheduling and join state. Inline admission is opt-in.

## Shared publication storage

The synchronous memory slot accepts an optional observer. Ritsu stores
an AtomicWaker in the same Arc and removes its second allocation. The
publisher releases the slot lock before calling the observer, including
on abandonment. The receiver registers before checking and unregisters
on terminal observation or drop.

The observer_race client verifies typed payload and registration ownership
for two orders after resolution. Either the publisher claims the new waker
or receiver cleanup removes it. The old waker returns at replacement.
Loom compiles the actual memory wrapper with its lock and races take against
publication or abandonment. The Verus client assumes lock cuts and normal
callbacks. It does not prove Arc internals or notification delivery.

The release perf binary publication instruments the system allocator
around channel construction, publication and receiver drop. With inline
payloads of 0, 8 and 4,096 bytes the [original](../perf/publication-before.csv)
two allocations took 64, 72 and 4,160 bytes respectively. The
[combined](../perf/publication.csv) allocation took 48, 56 and 4,144.
The CI check requires exactly one allocation and a matching free. Runtime
setup, job storage, registration and payload-owned allocations are excluded.

## Interference during remote cleanup

The [remote witness](../crates/verus-async/proofs/remote.rs) uses the
production transfer and release arithmetic, registration, cancellation,
withdrawal, finish and observation. It allows the original worker to
refill immediately and a destination peer to finish before the stolen
task. Early cancellation prevents polling. A later abort can lose to an
in-flight Ready. A withdrawn result is returned for disposal rather than
published. The client checks destination capacity and the rescan decision.
The stolen_ticket witness composes this with one physical slot's retirement,
drain and reuse, including a preexisting wake. The ticket trace is a separate
projection. It assumes valid peer indices, serialized inbox transactions,
normal callbacks, matching destructor order and accurate Arc lifetimes.

The memory one-shot proofs above still apply to standalone channels and
direct ticket results. Remote submission now uses the [paired worker
control](runtime.md). Loom runs [the shared operations](../crates/ritsu/loom/tests/remote.rs)
with competing disarm, replacement, withdrawal and completion. These
bounded checks do not prove arbitrary interleavings, the relation between
all peer slots or progress of blocked workers. Run the remote and E2E
proof files independently. Counts of 28 and 113 include imported items.

## Inline worker lifetime

The [inline harness](../crates/ritsu/proofs/inline.rs) uses the production
settle_inline, arm, disarm, withdraw and finish operations. An arbitrary
finite pending prefix keeps a linear PPtr permission and the same identity.
A terminal step consumes the worker credit, retires the identity once and
routes a ready result to the joiner or the worker after withdrawal. A
mutation taking the credit on Pending fails the postcondition. The pointer
represents worker ownership. Verus does not discharge the Rust pin
projection, Arc erasure, foreign panic behavior or eventual execution.

The remote Loom suite races worker resolution against withdrawal. Run
the [actual worker cases](../crates/ritsu/tests/inline.rs) with
`MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test inline`.
They include stealing, a pinned Send-only future, cross-thread wake,
abort, a retained weak handle and panicking destruction.

## Atomic steal through resolution

The [atomic worker harness](../crates/ritsu/proofs/atomic_pool.rs)
composes the verus-memory partition, reservation CAS, publication
CAS, successful thief CAS and release with the production stage,
take and inline settlement bodies. For a fresh source lane and any
nonempty destination mask, it checks that the unique stolen payload is
handed to the worker, that the source credit is restored, and that
terminal processing restores the exact destination mask. A cancelled
task supplies no value. After withdrawal the owner receives an unobserved
ready value for destruction. Both cases allow arbitrary finite pending
prefixes. A worker that observes destination closure after winning a
steal releases the replacement lease and cancels without polling. A
mutation admitting work after observed closure fails the postcondition.
The separate index_atomic harness covers arbitrary CAS interference.

The [Loom tests](../crates/ritsu/loom/tests/atomic_pool.rs) exercise the
production lease and IndexQueue under competing reservation, closure,
owner and thief actions. The regular atomic_pool and ticket_pool tests
exercise the actual worker threads under Miri. The composed proof uses
SC atomics with one transfer. It does not yet prove arbitrary weak-memory
histories, actual Arc deallocation or fairness of the park and scan loop.

## Repeated service under peer interference

The [worker history](../crates/ritsu/proofs/worker_history.rs) verifies
arbitrary finite sequences of slot reuse. Each generation runs any finite
number of pending turns and a terminal turn. The previous retired signal
cannot claim a publication on the replacement. Every service uses a fresh
claim and a coalesced wake followed by the owner's swap to idle. Every
peer in front can immediately append itself. The target rank decreases
on each successful dequeue, so at most seven dequeues on this shard
suffice even with six continuously runnable peers.

The selected slot may now occupy any byte of any physical shard. Before
each target-shard dequeue, the [cursor proof](../crates/ritsu/proofs/ticket_route.rs)
uses the production advance step until the target is reached. A neighboring
success may end the current tick but the subsequent tick resumes at the
advanced cursor. The combined bound is seven times the shard count in
word inspections after successful publication. The terminal stale dequeue
uses the same bound and returns the restored global slot identity. The
ticket_executor regression exercises 63 self-waking tasks across nine
full shards, including a block boundary, and then drains all 63 stale
tickets without another poll.

The inline witness invokes these service operations on the pending and
terminal path. A wake claimed during a terminal poll may arrive after the
admission credit has already been returned and the reply resolved. The
executor's slot remains unavailable until the stale dequeue. The
atomic_pool test retains real wakers across alternating cancellation and
completion behind six self-waking peers. The rank argument assumes a
successful publication, completed queue operations and continued owner
ticks. It gives no bound on time to win a CAS, user polling or OS scheduling.

## Allocation retirement after a steal

The [atomic worker witness](../crates/ritsu/proofs/atomic_pool.rs)
places a [tracked control allocation](../crates/ritsu/proofs/control.rs)
in the admitted slot. The pointer permission travels through the physical
handoff. Both the early-close and terminal paths return the same identity,
using the shared receipt-release step on observation and explicit transfer
on abandonment. The worker marker tracks the payload lifetime independently
from the control allocation.

The allocation starts with worker and observer strong rights and one
implicit weak right plus any finite number of external cancellation
rights below counter overflow. A representative upgrade either obtains
a temporary strong right or loses a stale CAS after the two releases.
Payload retirement precedes destruction of the control header. External
rights can keep storage alive but cannot upgrade from zero. The final weak
release consumes the linear vstd pointer permission and frees the cell.
The proof serializes the count effects of the worker and observer after
both rights have been accounted for. It reuses verus-memory's checked
reference-count decisions with SC vstd atomics. Standard Arc internals,
its weaker orderings, arbitrary overlapping upgrades, actual destructor
code and OS scheduling remain trusted or unmodeled.

## Peer admission and competing notifications

The stolen-task witness now starts the peer's final scan before or after
the actual publication CAS. Registration may precede publication, follow
it, or follow both notification checks. If the scan saw no movable ticket,
one publisher must claim the unpark obligation. A competing owner or peer
can take the obligation between the eligibility read and the thief's CAS.
Two publishers cannot claim the same registration. On resumption the
production victim selection finds the same source word before the steal
and receipt-lifetime proof continues.

The witness uses SC cuts, a destination with physical and admission room,
a movable job with no intervening claimant and no preferred local work.
Loom exercises the production fences in the competing case. The proof
still assumes delivery of claimed park tokens and scheduling of awakened
workers. An additional busy-worker branch allows continuous local
arrivals. After at most 33 ticks it must offer a peer scan, assuming
room remains and each tick returns. The final scan before parking
always retains local priority. The bound concerns the scan opportunity
and leaves actual claim success to the queue and service assumptions.

## Publication racing shutdown

The `close_overlap` witness in `proofs/atomic_pool.rs` starts with one
reserved bit in an otherwise empty lane. A publisher and closer read the
same initial word. Their losing CAS must fail and the retry observes the
winning word. If close wins, the publisher takes back its own staged
payload and withdraws its private receipt. If publication wins, the
closed lane still admits an owner drain. A thief observing closure
cannot take that job. Both paths consume the same staged control object,
retire the worker credit without polling, restore the mask and finish
the reference-count witness. Both affinity modes and both storage modes
are covered. The control model allows extra weak references even though
a rejected submission does not expose a public handle.

The SC witness considers one competing operation at a time. The Loom
test `publication_vs_thief_vs_shutdown` explores a concurrent publisher,
thief and closing owner using the real lease, queue and slot steps. The
Rust test `source_close_chooses_exactly_one_cleanup_path` also checks
strong payload references across three lanes with a short final lane.
The Rust destructors, arbitrary mixed traces and termination of user
drops remain outside the proof.

## Priority lanes

The [victim cursor](../crates/ritsu/proofs/victim.rs) advances before
a successful steal returns. The priority lane changes on wrapping the
victim ring. Every peer and lane pair becomes first within one circuit,
including visits that skip the thief itself. A second check covers the
fallback scan permutation.

For a continuously published movable occurrence at position `p`, let
`N` be worker count times lane count and `d` the cyclic distance to
the target pair. The rank `p * N + d + 1` is at most `7 * N`. Off-target
visits reduce distance. At the target, an oldest-movable claim takes the
job or removes an earlier movable occurrence, reducing the rank even
after cursor wrap. [The SC witness](../crates/ritsu/proofs/atomic_pool.rs)
checks this step with the actual queue CAS and ticket partition.
Appends and removals of other tickets cannot increase the position of
a surviving occurrence. Reusing the same byte starts a new occurrence.

The bound counts victim visits of a continuing thief. It assumes the
lane stays open, eligibility and capacity persist, the worker continues
to reach peer scans, and the priority CAS eventually takes effect if
the occurrence survives interference. It provides no wall-clock
deadline or guarantee under permanent local saturation.

## Cancellation after publication

The [sticky cancellation temporal proof](../crates/verus-async/temporal/cancellation.rs)
starts after the winning swap. A subscriber may still hold the listener
lock after reading the old flag. Its insertion completes before the winner
can detach the map. Duplicate swaps cannot detach another batch.
While the listener remains interested, detachment and each earlier
callback reduce a finite rank. The selected callback makes the listener
eligible for a final repoll. A spurious repoll can finish earlier.

The argument assumes the registering thread eventually releases its
guard, the winner obtains that guard and dispatches callbacks, callbacks
return or unwind to the handler, and the notified parent is eventually
repolled. It abstracts the detached ordered iterator by repeated minimum
extraction. Physical observer permissions survive an early repoll at the
last representable ticket. A blocked-callback test checks the corresponding
Rust ordering. Loom checks the weaker publication orderings separately.
Replacing predecessor removal with a stutter fails both the temporal
rank step and the executable map refinement.

## Captured abort wake and packed ticket delivery

The [inline cancellation path](../crates/ritsu/proofs/inline.rs)
records the armed byte after every pending poll. Before the first poll
there is no callback and the admission wake is required. A later abort
can supply the only wake, coalesce with a previous claim, or be delayed
past the gate reset. The last case creates a stale publication obligation
and prevents physical slot reuse until that ticket drains.

The [worker history](../crates/ritsu/proofs/worker_history.rs) retains
a single SC 64-bit FIFO word and its permission through repeated polls,
peer rotations, final debt and reuse. Every send and receive in this path
now goes through the packed word transition, compare-exchange and reply
checks. Each successful CAS uses the current suffix as its history.
The separate [word model](../crates/verus-memory/proofs/word_cas.rs)
covers failed CAS and history changes. Progress through the composed
path assumes eventual successful commits and owner service. It covers
one selected word with peer re-enqueue and abstracts other word visits.
The [Loom race](../crates/ritsu/loom/tests/ticket_words.rs) checks
cancellation against a previously published wake with the production
gate, worker registration and packed FIFO orderings.

## Embedded signal retention

The [physical header model](../crates/ritsu/proofs/control.rs) now
includes an optional worker self-registration and a finite number of
escaped strong references below counter overflow. The disarm transition
returns the registration once. The worker and join release their rights
after payload destruction. Direct weak upgrades can still succeed while
a stale waker exists, but cannot see an armed worker. The final escaped
release permits destruction of the header once weak rights also drain.
The stolen-task witness selects this path only if the worker has started.

This checks terminal accounting in a serialized SC history. The model
summarizes earlier clones and refreshes by their surviving references.
It assumes correct Arc and OnceLock behavior. Loom checks a self-reference
racing cancellation and gate retirement. Strict Miri tests cover a pinned
Send-only stolen payload, slot reuse with stale wakers and the last strong
release after normal return, abort, withdrawal and shutdown.

## Worker registration across pending polls

An owner with a matching stored worker waker now keeps it without
cloning on every poll. A closed worker skips the poll without cloning.
Only private Arc-backed scheduler wakers pass through this check.
Cloning an arbitrary parent waker still takes place outside the lock.
The [inline proof](../crates/ritsu/proofs/inline.rs) uses the same
registration decision through an arbitrary finite pending prefix.
The replacement witness permits false negatives from `will_wake`.
The abort temporal client and Loom ticket race both exercise the
closed-worker branch.

With release `sparse_ticks`, the [eight alternating process pairs](../perf/worker-reuse-pairs.csv)
on CPU 6 measured 44.11 to 40.25 ns per worker poll at capacity 7
and 90.67 to 77.62 ns at 4,096. Each process discarded one warmup and
took the median of eight rounds. The local control ranged from 24.05
to 25.24 ns. This workload reuses a worker registration repeatedly.
It does not measure isolated ready jobs or contention.

## Weak-memory visibility of merged ticket wakes

The [ticket gate client](../crates/verus-memory/irc11/ticket_gate.rs)
imports both production ordering tables, the gate publication predicate
and the retirement debt predicate. It connects two iRC11 modification
orders. The FIFO carries the first notification's view through intervening
queue updates. The gate swap observes every coalesced notification, even
one that rewrites the same byte and appends nothing. Retirement records
the pending byte and the sticky retired gate rejects later publications.

The witness assumes successful RMW histories and a matching FIFO
publication and removal. FIFO identity and physical slot reuse are
checked separately in the SC worker proof. It does not model OS wakeups
or prove that an owner returns from parking. The negative control
`--cfg ticket_relaxed_control` weakens the owner swap and fails the
merged visibility postcondition. The Loom check reads a relaxed marker
before joining the competing notifier and requires a second ticket
or visibility of its store.

### Matching a reused byte to its producer

The [worker route client](../crates/verus-memory/irc11/worker_route.rs)
takes a successful pop and reconstructs its unique matching publication
in the RMW history. A prior generation may have had the same byte and
identical packed word. The proof checks the packed Rust send, receive
and close operations against the byte projection. It derives queue
uniqueness from an initially empty queue and absence at each push.
The final witness then feeds the recovered publication to the abort
proof. The caller need not supply an append index.

The gate and slot protocol still has to justify absence before a push.
The trace must supply successful queue transitions, the tag of each
notification, and the program order from the selected pop to the
correct generation's owner swap and flag load. These premises exclude
pairing the old receipt with a new occupant. A negative control permitting
duplicate outstanding bytes fails the prefix preservation step.

### Gate and slot histories

The [worker cut proof](../crates/verus-memory/irc11/worker_cut.rs)
discharges the preceding absence requirement for a history of seven
physical seats. Between successful FIFO updates it allows any finite
sequence of gate claims, owner swaps, retirements and reuse. It tracks a
publication obligation before the byte appears in the FIFO, then the
resident byte or owner selection. Quarantine covers unpaid and published
wakes. Every push requires a publication right, which implies absence
of that byte. Other queue operations and gate activity preserve both
the stored publisher RMW and generation while its byte is resident.
The final cancellation theorem uses the resulting unique source and
the abort history to suppress polling after a merged wake.

The client assumes a consistent projection of Rust operations to these
histories, including exact gate operands, owner program order, generation
reset under exclusive access and successful queue updates. It does not
derive such a projection for arbitrary CPU executions. The negative
control `--cfg early_reuse_control` allows reuse during quarantine and
fails the gate invariant before the next queue operation.

### Why a subsequent wake cannot see an obsolete full word

Logical occupancy alone does not justify the unreachable Full branch.
A notifier could read an older full word. The [capacity proof](../crates/verus-memory/irc11/worker_capacity.rs)
checks the reverse synchronization edge. After popping the byte, the
owner resets the gate with a release. The next successful wake acquires
that reset. The initial FIFO load and subsequent failed CAS observations
must then read a timestamp at least as recent as the dequeue.
No later snapshot in the pre-append interval contains the selected
byte. The remaining distinct byte values cannot fill all seven places.
The shared send reply therefore permits success or closure.

This result concerns rearming after a pop, assuming an initial latest
FIFO entry, a reset following that pop, and no intervening append of
this slot. The Loom test starts with seven occupied places and races
the new claim against owner reset. A private mutation replacing
`AcqRel` with `Release` on the gate claim reproduced `Full(0)`.
The iRC11 control `--cfg stale_full_control` independently fails the
reset visibility postcondition.

### First publication and reused slots

The [admission proof](../crates/verus-memory/irc11/worker_admit.rs)
removes the explicit no-intervening-append premise. A slot owing an
append cannot already be resident. Given any candidate read, the proof
walks backwards through successful FIFO updates to its timestamp.
Observing a removal of the same slot excludes preceding snapshots.
Any other operation preserves absence in the backward direction.
This handles fresh words, first use of a previously untouched slot,
slot reuse, a remote wake and individual failed CAS observations.

The initial empty word and the owner's program order after prior pops
of that slot remain premises. For a remote notifier, the owner transfers
that view through its gate reset. Ignoring an intervening pop in the
backward proof fails the negative control `--cfg forgot_pop_control`.
The runtime test keeps the word full, recycles every slot three times
and invokes all earlier generations' wakers after each replacement.

### Capacity under repeated failed publication

The [retry proof](../crates/verus-memory/irc11/worker_retry.rs) follows
one claimant across arbitrary finite changes to its FIFO, including
closure and successful peer operations. Until this particular claim
publishes, its append right survives other gate events. No different
claim can publish the same byte, and the owner cannot pop that byte.
An earlier dequeue therefore remains visible throughout the attempt.

For a sequence of strong CAS misses it derives timestamp retention
from the queue RMW histories, checks that every actual observation
avoids Full and bounds consecutive losses by the timestamp interval.
The executable replay uses the same refresh branch as `Word::apply`.
Ignoring a refresh fails the `--cfg ignore_refresh_control` check.
This excludes unlimited failures in a bounded history. It does not
imply starvation freedom with unlimited competing writes. The failed
CAS relation assumes the actual value returned by Rust and the owner
view at the start of the retry interval.

### Final offer and reply

The [commit client](../crates/verus-memory/irc11/worker_commit.rs)
checks the packed send body, comparison branch, refresh and response
from either an initial observation or a finite losing prefix. An
unchanged offer requires no CAS and returns Closed. A successful offer
appends the original slot byte and its RMW acquires the notification
view. The terminal event must use the same FIFO history as the earlier
probes. A repeated numeric snapshot is allowed.

The client takes the actual final CAS result and its iRC11 relation
as input. It does not force eventual success or inspect a machine
instruction. The negative control `--cfg misroute_control` changes the
offered byte and fails the response contract.

### Owner observation after notification

The [receive client](../crates/verus-memory/irc11/worker_receive.rs)
follows an outstanding publication through unrelated appends, pops and
closure. An owner snapshot that carries the publishing thread's view
cannot report Empty or Closed before consuming that byte. A failed
receive CAS also retains that bound in the refreshed snapshot. The
negative control `--cfg empty_after_wake_control` removes the matching
view and loses the timestamp bound.

This assumes synchronization with a matching unpark or another edge
carrying that view. It says nothing about the timing of that edge or
spurious park returns. Loom exercises the real word under a single
publisher's notification, a racing append and closure.

### Matching the winning dequeue

[The packed dequeue](../crates/verus-memory/irc11/worker_dequeue.rs)
checks the real receive, comparison, refresh and status decisions. For
a trace starting with zero whose RMWs follow the packed operations, it
derives the header bound by induction. The byte returned on a winning
compare identifies one publication and the same physical generation.
The owner acquires that publication's gate view. Reading the head from
the replacement word instead fails `--cfg wrong_head_control`.

The trace supplies the successful RMW, the Rust comparison result and
worker frame transitions. This result covers the local byte within one
shard and does not certify every driver iteration.

### Returning a quarantined slot

[The recycle client](../crates/verus-memory/irc11/worker_recycle.rs)
composes the receive result with the production shard mapping and
`discard_stale`. The owner either selects the live generation and
preserves the free vector or clears the quarantine and appends the
restored physical index. Both cases discharge the byte and preserve
uniqueness of the free vector. This takes owner bookkeeping at the
start of the operation as a premise, including capacity, absence of the
occupied index from the free vector and agreement on the draining bit.
The negative control `--cfg lost_drain_control` skips the release.

### Preserving regional occupancy

[The sparse-owner client](../crates/verus-memory/irc11/worker_region.rs)
starts with the complement of the free vector in a 56-slot block. It
uses the packed receipt, generation selection and actual stale discard
to re-establish the count after dequeue. A live receipt remains a
member and a stale receipt removes exactly its own slot. The proof also
covers a short final block. Dropping the count adjustment fails the
`--cfg lost_region_control` postcondition.

The entry invariant still depends on correct bookkeeping at admission
and at the end of an owner poll. This client covers the dequeue edge
and leaves the scheduling of other threads unconstrained.

### Finishing a worker poll

[The retirement client](../crates/verus-memory/irc11/worker_poll.rs)
starts from the owner swap and its iRC11 relation. A queued prior byte
means there is either a publication still owed or a resident ticket.
The exact quarantine decision and `finish_slot` decrease the live count
once, returning the physical slot only when neither kind of debt exists.
The block membership and free vector agree after both branches.
Replacing the returned gate byte by Idle fails `--cfg ignore_swap_control`.
The proof assumes the poll guard invokes this path once on terminal
exit. Rust unwinding and user destructors remain outside that model.

### Admission from an empty word

[The install client](../crates/verus-memory/irc11/worker_install.rs)
checks the free stack pop, global slot split, live and regional counts.
The free-vector complement gives the 56-member bound, including a short
tail, so successful admission always has a spare regional count. The
initial publication client takes a fresh singleton FIFO history, a gate
claim and a winning compare. It derives the observed zero word, then
the exact singleton byte and owner gate view using the shared offer
path. A zero-length free vector rejects without touching either count.
`--cfg ignored_claim_control` breaks the admission count postcondition.

### First owner round

[The owner round](../crates/verus-memory/irc11/worker_round.rs)
composes admission, the first packed send, the matching winning receive,
a live gate begin and terminal cleanup. It returns the same physical id
and restores the entire free vector in its original order, the regional
count and the live count. The retirement sees the initial gate view.
Uniqueness of the source follows from the intervening FIFO history,
including competing appends, and the first matching pop.

This is a finite terminal branch with no new wake between begin and
retirement. The trace provides the atomic operations, frame transitions,
and the begin and retire events for the selected gate under its
protocol. No intervening owner operation changes the bookkeeping in this
client. Rust poll internals and allocation destruction remain separate.
`--cfg round_slot_control` swaps the returned slot's low bit.

### Cancellation and typed ownership

[The cancellation client](../crates/verus-memory/irc11/worker_cancel.rs)
follows a sticky abort store coalesced into the initial notification.
The post-begin flag observation is ordered before retirement. The
production negation suppresses polling, and the owner uses the same
`take_job` branch on exit as the Rust guard. The returned handle is
the original typed owner and the slot is empty. The negative control
`--cfg orphan_job_control` discards the obligation to take the job.

A linear PPtr permission witnesses storage for the owning handle from
installation through extraction and deallocation. The witness models
a movable owner such as a pinned box handle. Rust stores that handle
directly in the slot. There is no additional runtime allocation. This
case covers the ticket AbortHandle, a matching coalesced wake and no
new post-begin notification. It does not verify the destructor, Arc
internals or the separate cancellation path for remote receipts.

### Late publication after retirement

[The late-wake client](../crates/verus-memory/irc11/worker_late.rs)
checks the complementary terminal branch. A claimant has acquired the
gate and still owes a send when the owner retires the job. The typed
owner leaves the slot once. The free stack and block count stay unchanged.
The delayed append and the first subsequent pop of its byte match the
same generation, even through other notifications, unrelated FIFO
updates and peer closure. Only that stale pop frees the physical id,
decrements occupancy and clears quarantine. It never selects a poll.

This finite trace requires a successful append and subsequent pop.
It does not assume a publication deadline or cover shutdown that
prevents either event. The bookkeeping projection excludes intervening
owner edits to its free vector. The existing lost-drain, premature-reuse
and region-count controls exercise its component contracts. Loom forces
the gap between claim and publication, then races an old wake against
reuse of the first slot in a partial block.

### First inline receipt on a worker

[The remote client](../crates/verus-memory/irc11/worker_remote.rs)
places the inline worker transitions after the winning receipt and
before the slot guard retires. Disarming remote control before the first
registration leaves no captured waker and suppresses the user poll. The
initial ticket still delivers service. The client returns the admission
credit and consumes the receipt once, preserving the selected parent.
A successful payload goes to the observer or to disposal on abandonment
or cleanup failure. The [shared outcome](../crates/verus-async/proofs/shared/remote_outcome.rs)
checks publication, withdrawal, observation and receipt transfer for
generic result, handle and parent types.

The projected mutex operations are serialized. This case takes the
poll outcome and in-place destruction status as inputs, with withdrawal
after publication, and excludes a pending poll or a new wake during
cleanup. It models removal of the admission credit separately from the
atomic side effects of dropping it.

### Reusing admission credits

The [lease client](../crates/verus-memory/irc11/worker_lease.rs)
uses the worker's actual ordering constants, mask selection and bit
release. A successful reservation identifies its lane and index.
Given exclusive return rights, that bit stays clear until retirement
through unrelated successful RMWs. The release restores exactly that
bit. A subsequent matching claim acquires cleanup visibility across
intervening mask updates. A shared origin lemma recovers the most
recent matching transition. Weakening the worker's Acquire to Relaxed
fails `--cfg weak_lease_control`.

The owner task slot and admission lease can have different physical
indices. The mask trace assumes no other producer releases the owned
bit. It does not prove that every Rust execution supplies such a trace.

### Atomic lease inside remote completion

[The atomic round](../crates/verus-memory/irc11/worker_transfer.rs)
now splits settlement and result publication at the same point as
`Inline::step`. It consumes the claimed lease after settlement and
checks the released bit before publishing the typed result. The owner
returns its independent ticket slot later. A matching next reservation
sees both cleanup and the earlier admission even if that reservation
precedes ticket retirement.

The claim, cleanup and release views must describe this dispatch.
The proof supplies no timing guarantee that a next matching reservation
exists. Its lane may differ from the ticket shard.

### AtomicSlot on a stolen route

[The steal client](../crates/verus-memory/irc11/worker_steal.rs)
connects the latest matching packed queue grant to a thief's strong
AtomicSlot compare. The claimant has reserved a destination credit.
It clears the source cell before releasing its old credit. The next
source reservation sees that clearing and the original initialization.
The worker's initial signal inherits the destination reservation and
the same initialization.

[The typed transfer](../crates/verus-memory/irc11/worker_cell.rs)
checks the production tag choice and replacement arguments with a
linear PCell permission. Both the producer and thief must win under
the acquired views and exclusive tag history. The same typed value
reaches the owner and the source cell returns to empty. This takes
the matching exclusive permission and history projection as input.
The unsafe raw replacement remains a representation boundary.

### Stolen task to remote receipt

[The combined result client](../crates/verus-memory/irc11/worker_result.rs)
checks one accepted transfer all the way through a first terminal
poll. The typed packet uses the same lease exchange as `Inline::transfer`.
The displaced source credit returns after the source cell is cleared.
The replacement destination credit persists through settlement and
returns before result publication. The free stack, live count and
destination block count recover, with the result assigned to observation
or disposal. The two inbox masks must be distinct. Equal numeric lease
positions are allowed.

The typed value is a witness for the future's terminal outcome, supplied
as input. The proof assumes a valid eligible steal and corresponding
atomic histories. It does not model arbitrary user code or prove that
a running task terminates. Loom checks the real exchange with equal
positions. `--cfg keep_source_control` retains the source lease and loses
the transfer postcondition.

### Closing the destination after transfer

[The rejected transfer](../crates/verus-memory/irc11/worker_reject.rs)
follows the alternative where the destination's close probe sees the
closed bit after taking a stolen task. It requires neither a live
worker dispatch nor a subsequent reservation. The shared acceptance
branch rejects the typed task. Settlement removes the destination
credit, returns its mask bit and publishes cancellation without a poll.
The unstarted payload remains accounted for at the destruction boundary.
Ignoring closure fails `--cfg reopen_worker_control`.

An integration test fills a destination lane, forces a transfer to a
partial second lane, immediately reuses the old source position, and
closes before installation. At notification it checks both masks.
The replacement still completes with the expected result. Strict Miri
checks the case with both embedded and separate wake storage.

### Peer admission under packed CAS interference

`worker_pick.rs` reuses the physical index board, lane projection and
both oldest and newest movable policies. A successful peer response
must come from an open word with an unpinned ticket. The returned
index is present in the matched observation and absent from the
committed replacement. The actual `index_attempt!` branch returns no
grant on a CAS miss. The `miss_grants_control` mutation bypasses this
check and violates the response contract.

For a matching winning cut in the supplied history, this derives the
removal used by the transfer proof and connects it to the acquired
slot and both admission views. This step still takes a valid board at
the observed cut and the publication side of the transfer as inputs.

`worker_offer.rs` checks the other half using the production packed
offer and compare-exchange decision. A committed send creates a rising
edge for its seat. Closure leaves that seat unpublished. The
`silent_offer_control` mutation misreports a committed publication.

For a pair of successful cuts the replay compares both computed words
and responses against the supplied history. The producer ledger labels
same-seat posts with distinct reservations in the source lease
interval. The mask proof excludes a second reservation, recovering the
latest rising edge and the acquired slot. The board at each cut and
the unique booking of labels are still premises of this replay.

`worker_affinity.rs` excludes the transfer of a local-only post.
Across the intermediate cuts the source ticket stays present. Each
offer adds one lane for a previously absent ID, each drain or steal
deletes one lane, and closure preserves the lanes. None can introduce
an untagged copy of the pending local ticket. The worker proof checks
these edit classes against the packed bodies and derives that a
successful peer transfer began as a movable submission. The
`unpin_offer_control` mutation loses the local bit at submission and
fails the raw-byte postcondition.

### Priority service across peer history

`worker_priority.rs` bounds progress for one movable occurrence in
a lane. The packed updates project onto `priority_rows.rs` as seal,
append or indexed removal. The first-probe policy must select the
oldest movable entry. Before the tracked occurrence is taken, every
successful priority claim removes one predecessor. Other claims may
remove a successor, but they cannot increase its position. Arrivals
append behind it. Seven successful priority claims in this lane imply
that the occurrence was taken, possibly by an ordinary claim earlier
in the history. No assumption of unique IDs across time is needed.

The bound requires successful priority claims. A closed lane or a
thief unable to obtain destination credit need not provide them.
Counting newest-first claims toward the same bound fails the single
step proof under `count_newest_control`.

### Withdrawal while a stolen task is still running

The remote outcome proof distinguishes dropping a ready result from
withdrawing before the worker publishes. In the earlier case the
handle takes the registered observer for disposal and the armed worker
wake, if any. A subsequent disarm cannot repeat the wake. Publication
returns the intact late value to the worker for destruction. Accepted
and rejected thefts both carry this distinction through the two lease
returns. The proof separates the obligation to invoke the worker wake
from its effect on the ticket gate. The `miss_worker_control` mutation
loses that obligation.

The worker cleanup test blocks a transferred poll, registers a real
parent, drops the handle, then allows the worker to complete. It checks
observer release before resumption, no parent wake, destruction on the
destination, and immediate capacity reuse on the source. The test runs
on the gated backend and all three atomic variants.

`worker_withdraw.rs` follows the case where the captured worker wake
wins the gate but its producer is delayed until after retirement. The
claim is recovered from the stale byte's publisher. The gate RMW
reaches retirement and the producer view reaches the actual stale
receipt. The two worker masks can be returned independently of
quarantine. The result is destroyed, the registered parent is removed
without notification, and the physical seat returns once with no
poll of the stale generation. This composition begins at a running
worker seat and takes a matching delayed publication history as input.
The `withdrawn_gate_control` mutation substitutes a retired observation.
The ticket-word Loom test races withdrawal, output publication and
retirement with the production word, gate and receipt operations.

### Escaped wake after immediate reuse

`worker_escape.rs` composes stale drain with the actual free stack
reservation and region count. Reinstalling at the same physical seat
returns the old typed job, increments the generation and leaves the new
job in place. The old gate's modification order may include any number
of further notifications. Only the new gate can issue the matching
byte. The proof requires distinct live gate locations, as provided by
the retained and fresh Arc allocations. `alias_gate_control` feeds
the fresh observation to the retired signal and breaks this separation.

`worker_horizon.rs` removes the need to identify a delayed ticket's
matching receipt in advance. At every history prefix the ticket is
pending exactly while completed pops since publication are fewer than
its original position plus one. At that threshold the proof recovers
the actual stale receipt, its acquired wake view, and permission to
reuse at the next generation. The threshold is at most seven removals
on this word. Counting the predecessors alone omits the stale pop and
fails `one_short_control`.

### Producer rollback after closure

A source inbox can close after a producer takes a lease. In
`worker_rollback.rs` the producer stages a typed task, observes a
sealed word and runs the packed offer. The unchanged branch issues
no ticket. The second strong cell claim sees the producer's own
publication. `worker_reclaimed.rs` takes the exact typed packet from
that proof, detaches the lease, checks `never_started` and calls
`reclaim_body` before returning the lease. It recovers the original
future for retry and leaves the unpublished handle with the submitter.
The `release_before_move_control` mutation fails the empty-body check.
The release view covers both initialization and cell clearing. The
`skip_rollback_control` mutation leaves the payload behind and fails
the cell and return contracts.

The runtime test closes a partial last lane after reservation. It
checks fixed and movable offers with embedded and separate signals,
including the live mask seen by the body destructor and the final
empty queue. Strict Miri covers these paths. Loom also races a
publisher against closure. The separate
`refused_publication_recovers_the_future_and_its_seat` test exercises
the retry path for atomic and locked cells, checking payload identity
and credit return on both wake layouts.

### Owner drain after admission

`worker_owner.rs` covers the complementary close ordering. An entry
was published before closure. The owner uses the head and the shifted
word, with either a local marker or a movable byte. The successful
pop acquires the source cell, removes the exact unstarted body and
returns the sole lease. The proof checks parent withdrawal on either
side of cancellation publication. It needs no thief or destination
lease. `drop_pinned_control` incorrectly treats a local head as empty.
The close-overlap test mixes signal storage strategies, checks both
thief policies after closure, and requires cancellation of every
unstarted join, including entries in a partial last lane.

### Closed inbox sweep bound

For an inbox with N lanes, `worker_sweep.rs` bounds the number of
completed lane probes until every published entry has been removed by
7N. One final empty scan costs at most N additional probes. The proof
combines the production cursor advance with sealed owner pop. For
each lane it counts the distance to the next visit plus the full
rotations needed by the remaining entries. A partial final lane and
empty peers require no special case. Restarting the cursor after each
removal fails `restart_sweep_control`. This bound excludes time spent
in destructors and waiting to run.

`worker_snapshot.rs` validates the sealed probe at the iRC11 load
and failed-CAS boundary. Given an owner view covering the last close
or pop, the load returns the precise committed word. If the modification
history stays unchanged until the matching strong compare-exchange,
the owner cannot enter the retry path. The proof uses the production
snapshot and refresh orders. `stale_compare_control` substitutes an
unrelated expected word and admits a failure.

`worker_seal.rs` covers a concurrent close won by another thread.
Starting from the empty lane and open prehistory it identifies the
first sealed update. Either a direct acquire or the refresh returned
by a failed close CAS carries that update's view to the next owner
probe. Retrying a sealed word leaves it unchanged. The
`missed_seal_control` mutation retries the old candidate rather than
the failure's actual word. Loom races priority theft and two close
calls before the final owner drain, including a pinned head.

### Withdrawal after the retirement cut

`worker_reopen.rs` covers a withdrawal that took the worker signal
during the poll and calls it only after the worker retired. The
stolen task returns both leases, routes its abandoned result to
disposal and restores the ticket slot with no outstanding byte. A
replacement can reserve that exact slot and post on the same open
FIFO. For an adjacent successful publication, the preceding pop
establishes room, the append preserves uniqueness, and the new
publication carries the retirement view. This case assumes a distinct
new gate while the old waker survives. Allowing the old signal to post
again breaks `post_again`. The Loom withdrawal race now permits the
fresh publication before the withdrawing thread joins.

The lock-held worker and observer transitions are shared executable
bodies in `verus_async::remote::{resolve_pair, withdraw_pair}`.
`resolve` and `Handle::take_withdrawal` call them under the same
control lock. The iRC11 composition invokes the same operations in
both withdrawal orders, including publication to a previously taken
slot. The operations return callbacks and rejected values to their
caller. The lock implementation and invocation of those callbacks
remain outside this refinement. Loom runs the shared pair operations
with the real receipt and gate decisions.

### From a user poll to credit disposition

`settle_poll` consumes the actual isolated poll outcome. Only
`Some(Ok(Poll::Pending))` keeps the admission lease. A skipped poll,
a caught panic, and a successful Ready result all release it. The
Verus worker, temporal repoll projection and Loom receipt race run
the same decision as the inline task. The older pinned iRC11 vstd
requires a transparent external type declaration for the standard
`Poll` enum. This adds no assumed method contracts. User polling,
panic containment, and in-place destruction remain separate boundaries.

### A transferred future retains its initialized address

`worker_payload.rs` instantiates the exchange with an initialized
`PPtr<Option<F>>` and its unique tracked permission. The source cell
returns the address-bearing job to the destination worker. Its user
result enters separately at the poll decision. The worker clears the
option through an exclusive borrow at the same address before
releasing the destination lease. It returns the empty storage right
after removing the terminal job. Only that empty right can be passed
to the reclamation helper. Skipping the clear fails the postcondition.

This witness covers a non-unwinding in-place clear and immediate
retirement without queue debt. It does not verify the unsafe pin
projection, foreign poll code or standard Arc allocation. The Miri
pinned payload check now includes atomic slots with separate signals,
as well as embedded wakes and the ticket stealing path.

### Last strong and weak fences

`worker_arc.rs` consumes the empty payload permission after two
release sequences. Every prior release, even across Relaxed increments,
reaches the last releaser through the standard acquire fence. The
implicit weak release carries that view to the final weak fence, so
reclamation sees the worker cleanup. Neither zero count admits another
adjacent successful reference operation. Omitting the acquire fence
fails to establish the view. The reusable lemma lives in
`verus-memory/proofs/support/release_fence.rs`.

This is conditional on well-formed Arc-style counter histories with
positive counts before each operation and no overflow. The implicit
weak release must follow the strong fence. The argument does not
model uniqueness sentinels, prove the Rust standard library's Arc
implementation or require external holders to release their handles.

`worker_count.rs` also executes the vstd weak-memory
`fetch_sub_wrapping(1, Release)` and acquire fence. Dense modification
history fixes the returned count, so a stale positive count cannot
justify a second release. Nonfinal drops extend that history without
acquiring storage rights. When the worker holds both last rights, the
actual strong fence feeds the implicit weak release directly. If weak
handles survive, the empty storage stays with a deferred right recording
the implicit release. Its eventual last weak drop must contain that
release in its history and acquires the cleanup view before reclamation.
This projection assumes exactly one owned count for each drop and
retains the Arc implementation boundary above.

`worker_rights.rs` ties the counter to an authoritative map and a
nonduplicable right for each holder. It starts from a fresh singleton
atomic history, issues a new key through Relaxed fetch-add and consumes
one returned key through the Release decrement. Exactly the transition
to an empty map yields a last-release permission. A witness exercises
two escaped clones, a return to the same numerical count, and delayed
reclamation after the last explicit weak reference.

`worker_upgrade.rs` models a weak registration as one weak count
right and the strong map identity. A successful Acquire CAS creates
exactly one new handle. After the last release, a retry with a stale
positive count cannot restore a right. Removing the zero-count check
invalidates the proof. Failed weak CAS attempts are treated only as
leaving the modification history unchanged. No observation value,
retry progress or uniqueness sentinel protocol is inferred here.

### Cancellation after Pending

`worker_pending.rs` follows two actual receives around a Pending
decision. The first leaves the initialized job and lease in place.
Disarming the remote receipt captures the registered byte. If it wins
the gate claim, the packed publication reaches the next matching pop
in at most seven successful removals. The owner skips the user poll
on resumption, clears the same body address, releases the lease,
publishes cancellation and restores one free seat. Both retirement
and the next admission on the same lease observe the cancellation.
Forgetting to return the captured wake breaks the shared decision.

This slice requires a history containing the matching pop, no fresh
wake debt on the final poll and the roster at the terminal owner cut.
It does not assume other jobs leave all worker bookkeeping unchanged
between the two receives.

The executable `abort_pending` postcondition also constructs a
transition trace for `verus-async/proofs/shared/task_progress.rs`.
This is the same task relation and rank imported by the temporal
repoll theorem. The trace starts at a claimed poll, records Pending
and capture, follows the winning post and every receipt, and ends
with cleanup, resolution and observation. It starts at rank 15 and
ends at zero. Exactly those intervening queue operations that do not
remove a byte preserve the rank. The unbounded-Pending mutation fails
both the temporal decrease and the worker trace check.

`worker_scan::scan_win` joins the scan and the physical pop when the
target probe commits. A stale predecessor releases a free-list entry
and a live predecessor selects a poll. In either case the target stays
pending and its service rank decreases by exactly one. Popping the
target itself reaches Claimed.

`abort_pending` now binds the original payload pointer to distinct
worker and join keys before the first receive. A weak registration
attempt can add a separate observer key. After cleanup, the same
pointer and its empty storage permission reach
`worker_upgrade::observer_lifetime`. A successful upgrade racing
the last strong release delays that release. A stale positive sample
after the last release cannot resurrect the job. The implicit weak
survives through the final strong fence, and any issued observer key
is consumed before reclaiming the empty pointer. This witness uses
one registration attempt, a single observer and eventual release.
The counters project Arc ownership independently of the worker's
synchronization history. The allocator layout, OS and std Arc remain
trusted.

The lifetime check also allows either worker or join to release
first. An optional third key represents one escaped embedded waker.
The payload is already empty when the waker outlives both primary
handles. A successful observer can hold the final strong credit
across that wake's release. The runtime test retains this upgrade
through shutdown and checks the Arc count before and after the wake.
`leak_observer_control` skips the explicit weak release and fails
the zero-count condition at reclamation.

### Worker attempts through join

The [service proof](../crates/verus-async/temporal/worker_service.rs)
couples the finite-Pending task phase with the
[physical scan](ticket-executor.md#finite-service-under-racing-publishers).
The number of predecessors agrees with the task's published position.
One task rank unit outweighs the entire scan bound. An advance past a
different shard or a failed CAS can therefore lower the combined rank
while leaving the task phase unchanged. A successful predecessor pop
or target claim reduces the coarse rank. Ignoring the scan component
fails `ignore_visit_control`.

The executable cancellation witness now lives in
[worker_service.rs](../crates/verus-memory/irc11/worker_service.rs).
It establishes the shared relation for each commit cut using the
executor's allocated word count. The word-local projection uses zero
distance at those cuts. A separate lift handles physical visits at any
distance. The projection covers a finite history under the existing
resume and ownership premises. The temporal theorem assumes fair
service of the currently enabled stage, including capture, publication,
worker attempts, cleanup, and observation. It does not establish OS
fairness or require every future to terminate.

### Recurrent polls and cancellation

[Worker turns](../crates/verus-async/temporal/worker_turn.rs) count a
new epoch only when Pending leads to another requested poll. For every
natural number, a fair execution starting in the service relation
eventually reaches that epoch or has already delivered its result.
No bound on total Pending returns is needed. This excludes dormant
futures with no wake request and non-returning polls. The
[receipt projection](../crates/verus-memory/irc11/worker_turn.rs)
erases the finite budget, retains physical scan progress, and advances
the epoch exactly once on the witnessed cancellation after Pending.

[Cancellation](../crates/verus-async/temporal/worker_stop.rs) assumes
an epoch where the owner suppresses polling at claim. Prior epochs
may rearm. That one restriction bounds the reachable epochs, so the
recurrent theorem gives eventual observation on the retained join.
Allowing a stale epoch or another poll at the suppression point breaks
the respective control. This remains conditional on service fairness
and the ownership and visibility hypotheses of each receipt.

The [worker stop bridge](../crates/verus-memory/irc11/worker_stop.rs)
checks the packed receive, observed abort flag and removal of the typed
job for a direct cancellation. A separate proof checks the stop rule
on every cut of the remote disarm trace. The Loom ticket-word test
races the last self-wake against the abort store and drains any stale
byte. The Miri executor test uses three full words and eight Pending
turns before cancelling the tail during its poll, both before and
after its final self-wake. Both orders must return the slot without a
ninth poll while all six predecessors and both neighboring words
continue to make progress.

### Progress without a waiting parent

[Worker resolution](../crates/verus-async/temporal/worker_resolution.rs)
separates fairness of the publisher from fairness of the worker.
During a pending turn, only the role responsible for the current
phase must take a useful step. With the fixed word count, the entire
physical scan fits below the rank of an outstanding publication.
Moving that boundary one phase later fails `skip_post_control`.
For every requested epoch the worker eventually reaches that epoch
or resolves the task, and this disjunction remains true. Under the
stop rule resolution follows even if the parent never polls again.
Only the additional retained-observer premise gives stable join
observation. Resolution alone does not free escaped waker storage.

### Cloning after retirement

[Late clone accounting](../crates/verus-memory/irc11/worker_fanout.rs)
starts after the worker and join have released their strong credits.
An escaped embedded waker can issue any finite number of clones below
the counter overflow limit. Each clone gets a fresh map point through
the relaxed increment. Releasing the original and all but one clone
leaves exactly one handle for the weak-upgrade race. The zero-copy
case retains the original. Omitting a decrement fails
`abandon_clone_control`. The Miri test clones one, two and 31 handles
after shutdown, checks that the user payload is already gone and
races the last wake against a weak upgrade. The proof covers the
specified release order and models reference counting separately
from the Rust standard library's physical allocation.

### Disposal while the worker seat is reused

[Stolen disposal](../crates/verus-memory/irc11/worker_disposal.rs)
begins with a fresh typed payload and an empty staging cell. It checks
both admission returns, the result disposition and the empty cell
before destroying the cleared payload. The ghost receipt records its
address and the terminal strong and weak histories. Neither history
can accept another legitimate count operation at its terminal cut.
The Pending cancellation path returns the same kind of receipt.

[Replacement](../crates/verus-memory/irc11/worker_replacement.rs)
handles the captured worker wake separately. While the old permission
is still live, the destination installs a new payload and registers
its own counts on the just-returned seat. For nonzero storage sizes
the permissions give distinct addresses. Only the new gate posts.
Releasing the old allocation leaves the replacement's live permission
and registry intact. Both proofs still assume well-formed transfer
and worker histories. The lifted count operations and task pointers
model separate locations, with no claim of verifying std Arc layout.

### Inline poll exit

The worker and [projection](../crates/ritsu/proofs/shared/inline_exit.rs)
expand the same [exit sequence](../crates/ritsu/src/runtime/reply/exit_steps.rs).
Pending unlocks the body and keeps both initialized payload and
reservation. Every terminal decision runs in-place cleanup, unlocks,
returns the reservation, publishes and accounts for a rejected result.
A failed cleanup replaces the outcome with cancellation and routes the
original outcome to separate disposal. Skipping unlock fails both the
Pending postcondition and the terminal release precondition.
The Rust hooks contain the actual pin operation, guard drop, credit
drop, publication and destructor isolation. The proof uses an exclusive
typed permission, an explicit lock bit and an ownership receipt for
those hooks. It takes the poll and cleanup outcomes as inputs.

[Destination release](../crates/verus-memory/irc11/worker_lane_exit.rs)
instantiates the terminal hooks with the stolen job's initialized
permission, the destination mask history and the actual remote slot
decisions. Credit return runs after unlock and before publication.
The cleared permission survives through the two counter histories.
Both the cancellation witness and stolen disposal use this sequence.
A caught cleanup failure routes a successful user value to rejection
even when the join is still waiting. The ownership proof ends at the
disposition of the returned values and callback rights. Running user
destructors and reacting to arbitrary callback code remain assumptions.

### No outstanding wake

[Suspension](../crates/verus-memory/irc11/worker_suspension.rs)
checks the same exit path across any finite list of dispatched Pending
polls. It preserves the initialized permission and reservation without
assuming a later release, matching wake or terminal poll.
[Demand-based service](../crates/verus-async/temporal/worker_idle.rs)
requires publisher and worker fairness only for active work. Each
requested epoch reaches resolution, a later epoch, or a parked state
with no current request. While parked, neither action is enabled.
A notification can create a new request and shutdown can initiate
cleanup. The theorem permits indefinite dormancy and makes no claim
of progress for a future which never returns from a poll.
