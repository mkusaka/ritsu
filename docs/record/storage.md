# Storage used by the runtime

`AdmissionDeque` stores ready jobs, `Arena` identifies JoinSet members, and
`tickets::Word` orders mailbox tickets. The runtime also uses the
[single-use publication transitions](../memory.md) and implements `Observer`.

## Proof and test boundaries

The mailbox proof includes `word_cas.rs`, which reaches `words`, `packed`,
`index`, `partition`, `box_queue` and `tickets`. Those filenames describe
proof layers, not additional runtime queues. The ordering table and packed
operations are still production inputs. The linked admission proof includes
`storage.rs`; task control uses `strong.rs`, and the vacancy checker uses
`links.rs` and `support/raw_box.rs`. Keep those proof inputs with their clients.

Run `python3 crates/verus-memory/check-arena.py --show` to inspect the Arena
and JoinSet projection. Without `--show` it verifies the generated root and
checks the negative controls. See [proof coverage](../proof-coverage.md#children-of-a-joinset)
for the assumptions on handles. Run `bash scripts/check.sh storage-controls`
for the full set of ordinary storage controls, `bash scripts/memory.sh` for
Loom and `bash scripts/check.sh miri-memory` for Miri.

## Storage and admission comparisons

[Raw results](../../perf/storage.csv) alternate test order,
discard the first pair and report medians and ranges for eleven pairs,
in microseconds. Each trial performs 512 batches of 64 operations per
container in one thread. The standard controls do not provide identical
generation guarantees.

| Operation | Ritsu | Standard control |
| --- | ---: | ---: |
| Newest eligible steals and owner drain vs VecDeque | 181 (181–195) | 207 (205–276) |
| Arena insert/remove vs HashMap | 353 (349–393) | 687 (669–738) |

The [original predicate-based scan](../../perf/storage-before.csv) measured
506 microseconds vs 227 for VecDeque at one movable job in four. The
worker now uses AdmissionDeque. Push records the movable flag at admission.
Each transfer reuses the same index storage and removes a link without
shifting payloads. A backward link at the bottom of the chain can refer
to a reused index. [after_removal](../../crates/verus-memory/proofs/admission.rs)
ignores that link when the movable count reaches zero. There are no
sequence numbers to wrap. Extra link fields increase bytes per entry.
These figures exclude the worker mutex, executor dispatch and wake costs.

### Intrusive admission order

The admission proof tracks three ordered sequences of vector indices.
The first names live payloads in FIFO order. The second names all
vacancies reachable from the free head. The third contains precisely
the movable indices, in the order they occur in the FIFO. Both forward
and backward FIFO links are checked. In the movable chain only the first
entry may have an obsolete predecessor, which is ignored when the count
falls to zero. The proof covers reuse of that predecessor's slot.

The production push, owner pop, theft and unlink bodies instantiate the
same macro as the verifier. The owner returns the first payload. A theft
returns a movable payload and proves every later payload is pinned.
Other payloads stay in order. Removing the tail repair fails the unlink
contract. These results assume successful vector growth below the
sentinel index and serialized changes by the caller.

### Inline byte tickets

`tickets::Word` stores the seven-byte FIFO directly, so many words can
share one scheduler allocation. The channel constructor wraps a single
word in Arc for independent endpoints. The [packed transition proof](../../crates/verus-memory/proofs/words.rs)
checks send, receive and close against the original byte-array transition
for all 256 inputs. This FIFO returns the
complete first byte from the successful pre-state. Concurrent consumers
race on the same word and can drain after close.

The [comparison](../../perf/src/bin/ticket_word.rs) times 8,192 publish/drain
batches of width one or seven with capacity seven. It validates every
returned byte. Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin ticket_word`.
Each row gives median nanoseconds per ticket across 12 alternating rounds
after a warmup in each run. Construction is excluded.

| Width | [Original](../../perf/ticket_word_unpacked.csv) | [Packed](../../perf/ticket_word.csv) | concurrent-queue in packed run |
| --- | ---: | ---: | ---: |
| 1 | 15.96 | 8.20 | 5.15 |
| 7 | 15.49 | 7.63 | 6.88 |

The packed word reduced single-thread costs. The preallocated comparison
still completed sooner at both widths. Neither case measures wakeup,
allocator overhead or contention between workers.

[The inline CAS proof](../../crates/verus-memory/proofs/word_cas.rs) checks
the commit branch of the ticket word. It allows arbitrary valid
interference after observation. A failed compare-exchange yields the new
word for retry. An unchanged candidate reports rejection at the earlier
observation. A successful update extends the current accepted or delivered
sequence, even if the raw word has repeated since observation. The receive
contract identifies the exact next byte from the accepted history. The
reply functions distinguish full, temporarily empty and drained after
close. The negative control checks for a retry after terminal drain.
The retry harness also checks a finite schedule with prefix-preserving
histories supplied at the SC observations. Unused ticket lanes remain
zero. Each failed CAS therefore witnesses an actual acceptance, delivery
or closure between observations. A mutation permitting an arbitrary
first unused byte breaks that argument. An eventual quiet attempt
suffices for termination. A particular worker can still starve under
unbounded interference.

## Arena and JoinSet

### B301. Arena identity retry and exhaustion

The arena CAS proof already establishes a strict increase on loss.
The production loop can therefore be projected with a decreasing
rank equal to the remaining ID space. The SC client uses a finite
sequence of intervening allocation frontiers. It only advances the
counter and shares the production retry assignment and return value.
The bound does not depend on the number of supplied frontiers. At
MAX the caller gets no ID, and a successful caller receives exactly
the old counter value. The projection checks the relaxed ordering
tokens. The separate weak history supplies the monotone counter
assumption. No eventual CPU service is inferred.

### B519. Feasibility of joining public Arena and completion keys

JoinSet stores remote handles in the public generational Arena. Its
`join_next` lookup requires a live key after the ready queue has already
removed it. The existing completion proof reasons about a generic key,
and the Arena gate proves lookup and removal separately. They can share
one concrete key by importing the production completion queue operations
and `verus-async/src/join.rs` in a generated Arena client. The intended
check covers publication before observation and callback publication
after registration, followed by stale lookup after removal and reuse.
A serialized client cannot establish the executor's scheduling or native
mutex behavior. Keep those premises explicit and exercise them separately.

### B520. Consume one JoinSet key through the public Arena

The owner gate now imports the native completion queue, receipt and
checked join Slot into a public Arena client. It binds the source order
of spawn, notification, member polling and join_next. The completion
can precede the initial probe or follow parent registration. The receipt
survives the pending probe and a finished result consumes it. The client
removes the exact exhausted member, checks the queue is empty, rejects
its stale key and preserves all older expired keys. An extra callback
publication must fail at the empty-queue check.

This client serializes a single completion against arbitrary existing
Arena occupancy. Other tasks, the worker scheduling policy and Waker
execution remain outside the proof.

### B521. Withdraw the parent before or after child publication

The Arena composition now uses the same observer claim as `Next::drop`.
Dropping the registered parent first removes its observer and the callback
publishes a key without a wake. In the other order publication transfers
the observer and withdrawal sees no remaining registration. Both orders
leave exactly one consumable child. An omitted withdrawal is rejected.

### B522. Check stale cancellation lookup after actual reuse

After returning one result, the client inserts the next receipt. Both
shared and mutable abort lookups for the old key must fail without
changing the successor. Reusable generations force the same index and
a strictly greater generation. Exhaustion cannot resurrect the old key.
The control substitutes the current key for the stale one.

### B523. Bind the native reply member polling sequence

The owner checker now projects the actual `Handle::poll_member` body
rather than only checking its shape. The result guard becomes an
exclusive Slot borrow, and the generated code keeps the original
observe call and match on the returned state. The receipt must remain
owned while pending and its release must follow guard withdrawal.
The new mutation holds the projected guard through that release.

### B524. Project parent registration, withdrawal and completion publication

The JoinSet client now extracts `Next::poll`, `Next::drop` and
`Ready::push`. It verifies the registered flag against the selected key
and the exact disposition of displaced and notified observers. Queue
access uses an exclusive borrow. Wake and discard return their tokens to
the checker. No mutable task borrow remains across the simulated wait.
The completion and resumed consumer each look up the task again by key.

### B525. Preserve rejected submissions before publishing a JoinSet key

The synchronous and waiting spawn methods are checked for a common
post-admission path. The generated client now verifies that an error
returns unchanged with no insertion, queue update or parent notification.
A successful submission inserts its receipt and publishes exactly the
returned key. The completion client starts with this checked path.
The additional control clears a registered observer on rejection.
Worker admission before this point remains a separate proof.

### B526. Keep every other ready child valid while probing one member

The public Arena contracts expose untouched cells on insertion and
removal. A ready-queue invariant requires distinct live slot indices
and a pending member without a callback or a finished member at each
key. Admission preserves that invariant. Removing one arbitrary front
key now checks that every remaining probe still resolves, a pending
member keeps its receipt and callback, and a returned result belongs
to exactly the selected key.

### B527. Complete a child among unrelated ready keys

The finishing worker preserves an already queued probe or spends
the stored callback to append a new one. The checked `finish` and
projected ready publication preserve the entire valid queue and
publish the exact child result. The new control drops the callback
instead of inserting its key. This is the serialized publication
step, with fairness and actual wake execution outside the proof.

### B528. Preserve the native join_next selection and removal order

The arbitrary queue probe now projects the production loop iteration
after its cooperative checkpoint. It covers a fast pop and the case
where the initial empty observation races a publication before
`Next::poll`. Both must consume exactly the first key and preserve the
entire remaining queue. The cancellation-only pending path retains its
separate registration proof. The new control consumes an extra key
during the recheck.

### B530. Derive a pending child beside an unpolled peer

The Arena client starts with empty storage and an empty ready deque.
Two accepted submissions create distinct live keys, then the projected
join loop consumes the first probe. Its observer names the first key
and the second receipt remains unobserved at the only queued key.
Admission, completion and dequeue expose a frame for every other
physical slot. Insertion grows storage by at most one, establishing
space for the second admission. Worker acceptance is still an input.

### B531. Targeted cancellation with a ready peer

The new client uses both admissions, selects the pending child's
actual Arena receipt and applies an error reported by its worker.
The callback appends exactly one probe behind the peer. Successful
peer settlement preserves that order and both owners, with the error
and success stored in their respective slots. A control redirects
the cancellation lookup to the unpolled peer. Cancellation winning
the worker race is conditional. An abort request can lose to a
running poll, and the lookup does not prove weak upgrade or dispatch.

### B532. Deliver each peer's own outcome and retire both keys

Two projected join iterations consume the queue derived by B531.
The queued peer returns its successful result with its own receipt,
then the registered child returns the error with its own receipt.
The deque and live set are empty. Neither key resolves through Arena
lookup, and the caller receives the post-removal free-chain witness.
The client verifies this serialized interleaving, including concrete
queue and storage operations. General worker liveness remains separate.

### B534. Retire worker signals in the actual peer slots

The JoinSet projection reuses the checked remote transition macro and
its publication relation. Each accepted child owns an independent
worker field in its receipt. The projected Mutex cancellation request
returns the registered worker signal and disarms just the selected
member. Publication via the native resolve prefix and resolve_pair
returns no second signal for that child and returns the peer's own
signal on success. Both joins see disarmed receipts. The projection
maps guarded Pair access to exclusive borrows and represents the
signals as returned values. Weak upgrade, mutex implementation,
callback execution and scheduling remain separate obligations.

### B535. Negative controls for worker teardown

Dropping the cancellation disarm must fail the empty-worker assertion.
Returning publication signals before the projected unlock must fail
the separate Pair guard check. Both controls verify the corresponding
function in isolation and require a diagnostic at the intended site.

### B536. Preserve physical owner identity through JoinSet

The drain client now carries two distinct SC Control allocations
through both admissions and both removals. Their actual returned
receipts feed the existing retire_observer verifier, including
direct weak references and the optional compact relay. Successful peer
finalization consumes only the peer's rights. The cancelled receipt still identifies the selected allocation
and is consumed with its original weak counts. This composition uses
the runtime proof's Arc contract and atomic lifetime model. It does
not verify std::sync::Arc internals or connect every wake event to a
concrete decrement.

### B537. Late successful upgrade after real Arena reuse

A second client keeps an abort call that upgraded before the pair
drain and has not returned, and a direct abort handle. A third admitted child takes the exact retired
index with a higher generation. The stale Arena lookup fails while
the old Control still accepts an upgrade. The SC request returns no
worker callback, consumes the paused call and weak tail, and cannot
take the successor's worker signal. The new child returns its own
successful result before its control is released. Arena index reuse
is explicit here. Reuse of the allocator address is not assumed.

### B538. Exercise an escaped child waker against a live successor

The native JoinSet test retains a worker waker and both direct and
compact abort handles before cancelling the original child. It then
submits a replacement blocked on a one-shot and replays the stale
aborts and wakes before authorizing its successful result. The test
uses messages for synchronization and requires no timing sleeps.
The public key is opaque, so exact index reuse is checked by B537.

### B539. Reject stale cancellation redirected to the new owner

The new negative control deliberately disarms the current key after
a late abort-handle upgrade succeeds against the old allocation.
The verifier must reject this extra request at the successor's
worker-field assertion. A failed lookup or unrelated type error
does not count as a successful check.

### B540. Feasibility of bulk cancellation on borrowed Arena members

The current tools can project the public abort_all loop through
Arena's verified occupied-cell iterator and the actual Handle::abort
branch. A shared borrow of a member cannot yield an exclusive result
slot. The worker field can instead be represented by a PCell and a
linear permission for the duration of the Mutex critical section.
The intended claim is per-member disarm and return of its previous
worker signal, preserving every join receipt and queued key.
The projected iterator materializes references for verification.
Acquiring the mutex, arbitrary wake code, simultaneous worker
publication and loop scheduling are separate obligations.

### B541. Disarm a borrowed JoinSet member

The generator checks the bulk loop and projects Handle::abort into a
borrowed receipt. The worker cell's permission must match the handle.
Replacing that field by None and applying the native disarm to the
displaced value returns the old worker signal exactly once. The
postcondition retains the permission for the same now-empty field,
without taking the child receipt, observer or result.

### B542. Cancel a whole ordered snapshot

The bulk projection now iterates a vector of borrowed members with
one linear worker-field permission per position. Its loop invariant
records exactly which signals have been returned and which permissions
have not changed. The caller recovers the same permission domain.
Each processed worker is disarmed, and entries outside the visited
range remain untouched. The ordering link to occupied Arena slots
is the next obligation.

### B543. Connect bulk cancellation to the Arena iterator

The projected loop consumes collect_values from the public values
filter. An induction locates the occupied slot at every output rank,
including sparse layouts and holes left by retired generations.
Each live slot's own rank receives the displaced worker signal.
The return count equals the Arena live count, while permissions beyond
it remain unchanged. The checked traversal collects signals where
production invokes them. Their effects between iterations are outside
the serialized claim.

### B544. Exclude replay on a repeated bulk request

Reusing the exact worker permissions from a completed bulk request
keeps every live member eligible for another call. A second pass
without intervening worker changes returns only empty signals and
preserves the original correspondence for the first pass. The proof
quantifies over arbitrary live counts, including zero, while both
result slots and queued probes stay under shared borrow.

### B545. Exercise sparse and repeated bulk abort in the runtime

The native regression retires alternate children, admits two more,
replays the old compact abort handles, then cancels the live cohort
twice. Before runtime shutdown it checks exactly one cancelled result
per expected key and the live count after each join. This covers a
mix of holes, reused slots, pending observers and queued probes.

### B546. Require both the physical debit and the returned signal

Two verifier regressions cover opposite mistakes. Leaving the worker
cell armed must fail its immediate permission check. Disarming it but
dropping the returned signal must fail the per-position delivery check.

### B547. Feasibility of JoinSet destruction under worker publication

Dropping a borrowed join_next future only withdraws a parent observer.
Dropping the set itself releases every resident Handle. The immediate
gap is the race between Handle::take_withdrawal and worker settlement
on a child that already registered a Completion. Both locked bodies
can be projected onto the same Pair fields and checked in either
serialization. The claim concerns callback suppression and unique
payload ownership. Rust drop glue, mutex acquisition, actual wake
code and destructor isolation still need separate evidence.

### B548. Project the actual receipt withdrawal

The generator imports take_withdrawal and checks the subsequent
Handle destructor dispatch. An absent receipt leaves the member
intact. Otherwise withdrawal returns precisely the old result or
observer and the armed worker signal, leaving the result Taken and
the worker disarmed. Pair access is exclusive for the serialized
step. Both returned values leave the step for post-unlock processing.

### B549. Serialize removal before or after worker publication

For a child with a registered callback, withdrawal first takes that
callback and settlement later returns the untouched payload to the
worker. Publication first instead returns the callback to the worker
and withdrawal owns the finished payload. Both paths retire the
worker signal once and leave the member Taken. The callback is still
allowed to run late when publication already captured it.

### B550. Withdraw the two enrolled peers

The composition takes a pending child and an unpolled peer directly
from the two-admission client. Both handles release their own worker
signals and owner receipts. The unpolled peer has no callback. A
callback previously captured by the worker can still publish to the
retained Ready queue after both withdrawals, but cannot wake an absent
parent. The proof models explicit field destruction and a retained
queue, not the compiler-generated Arena drop glue.

### B551. Observe actual set destruction before shutdown

The native test drops a registered parent wait, admits an unpolled
peer, then drops the entire set. One-shot sender destruction witnesses
release of each child, whether the second sender is still held in a
future or has become a finished result. The test waits for both
releases and checks that the old parent is neither retained nor
woken, all before shutdown can force cancellation.

### B552. Reject withdrawing from the wrong slot and re-arming

One mutation takes a different result field while disarming the real
worker. Another reopens a withdrawn observer before a late worker
settles. The checker requires failures at the original member's Taken
assertion and at rejection of the late payload respectively.

### B553. Use the native post-unlock dispatch in worker completion

The generated client now imports the result match from reply::resolve
as well as its guarded prefix. The successful observer arm projects
the actual signal to publication on the ready queue and consumes the
exact callback selected by resolve_pair. The unregistered arm does
nothing. Rejection is unreachable for this live waiting member,
while the withdrawal race checks the separate abandoned-result path.

### B554. Put the key lookup contract on the native function

The lookup takes ordinary slices in all clients and needs no modeled
atomic receiver. The pinned tools can therefore check a direct
verus_spec contract on locate. Removing the native emitter and the
proof signature matcher leaves a single definition. The existing
include keeps the function in the same module as Cell and the
foreign-key mutation in the weak resident_slot verification scope.
The branch order and occupancy check are unchanged.

## Admission and JoinSet refinements

### B627. Verify the active admission deque's observations

The mutex inbox checks length after insertion to decide whether
to clear the idle hint, and checks emptiness before stealing and
after a local claim. The existing link proof models initialization
by a separate struct literal. Move the production constructor
and observers beside the verified link writes and attach their
contracts directly. The sequence relation then supplies the
meaning of each observation without assuming the eventual
worker assignment of an entry. Allocation failure remains
outside the normal-return proof.

### B628. Tie clearing the idle hint and backlog to the stored length

The active admission client calls the same with_capacity
constructor and checks the first-insertion branch after push.
An owner pop observes more work exactly when its starting
sequence had at least two jobs. An unsuccessful steal may
still leave pinned jobs, so the destination check must observe
all entries. A control makes is_empty count only movable jobs.
These are decisions at the locked queue boundary. Extracting
the waiting waker does not require a first insertion. Actual
wake delivery and scheduling remain outside this proof.

### B629. Bound retained admission storage by the occupancy peak

The existing link partition accounts for both occupied and
vacant indices. Track the maximum queue length across arbitrary
bounded insertions, owner pops and steals. A returned cell must
be reused before extending the backing vector. Its initialized
length should therefore equal the historic peak, including
unsuccessful steals and churn around pinned entries. Reserved
capacity and allocator bytes require separate measurements.

### B630. Check bounded churn and the reserved backing pointer

A replay client records the observed depth after each command,
checks that the physical link count equals its running maximum,
and returns the samples witnessing that maximum. A negative
control changes the peak comparison. The native test reserves
seven cells, tries every initial mobility mask, steals all
movable entries and fills the holes before draining. Neither
the vector capacity nor the backing pointer may change.

### B631. Track one live link through finite interference

The fleet service proof reasons over abstract queue edits.
An executable storage client can instead track the selected
physical index under the actual push, pop and steal methods.
At every step its original payload must remain there until the
matching claim. Count only successful owner turns, bounded by
the starting position plus one. Appends and steals may occur
arbitrarily often in a finite prefix, then owner service must
continue. This gives no wall-clock guarantee.

### B632. Follow one selected payload to its claim

The client exercises submission and both removal policies.
It tracks the original cell as the live position shifts,
including when an unrelated hole is immediately recycled.
A matching claim returns the original payload, marks its
cell free and places that index at the free-list head.
The check rejects transferring responsibility to another
index even if both payloads compare equal. The bound counts
owner pops before or at the matched claim, including the
fallback owner service when no interfering commands remain.

### B633. Race claims and reservation movement under Loom

Two tests exercise the active link edits under Loom mutexes.
The first races theft with an owner removal and the reuse of a
hole next to a pinned job. The second races a pinned destination
arrival with theft across paired locks, using the runtime's
live-count transfer. The destination must either retain the
pin alone or account for a transferred job outside the queue.
The lock protocol here is a harness, not a claim that Loom
ran the full runtime. The admission note above also distinguishes
clearing an idle hint from extracting a waker.

### B634. Immediate refill with unrelated residents

The worker refill example starts with an empty logical queue.
A nonempty victim can have a stale backward link at the oldest
movable node. Reuse a claimed physical index before unrelated
residents leave and verify the survivor sequence plus the new
tail. This client can use the existing submission and removal
contracts without guessing a scheduler policy or using payload
equality to identify the removed element.

### B635. Reclassify the same index on refill

After a successful dispatch the free-list head is exactly the
claimed index. A subsequent submission consumes that head,
restores the previous free list, keeps the physical length
unchanged and appends the new payload after all survivors.
A movable replacement becomes the next theft target regardless
of the original classification. The control incorrectly pins
the replacement.

A native regression keeps the old box alive and submits an
equal-valued box into the same physical slot. It checks distinct
addresses, theft order and the pinned survivor in both mobility
cases, including the stale backward edge from the prior lifetime.

### B636. Follow any ready prefix through the active JoinSet

A JoinSet ready queue can contain first probes for pending
members ahead of a completed member. The generated Arena
projection already models an individual probe and a pair of
members. For a finite prefix with no intervening publication,
reuse that probe until the first completed member. Require
the exact key, owner and result, retirement of only that
generation, and the untouched ready suffix. Cooperative turns
and worker mutations between probes remain separate assumptions.

### B637. Retire only the first finished generation

Iterate the projected poll and Arena operations up to the
selected completion. Each pending member installs its own
observer once. Its key and owner survive removal of the later
result. The processed prefix, completed generation and untouched
suffix are distinguished by position and slot identity. A
mutation that treats the first probe as completed must fail.
These witnesses require a well-formed queue and normal callback
return. They do not establish a bound on worker scheduling.

### B638. Interleave a worker with the ready scan

A suspended member can finish before the next probe. Use the
projected worker settlement body after a pending head installs
its observer. The worker must append the key once, keep the
existing suffix in order, return its registration and preserve
every unrelated receipt. This is a serialized publication cut
between two cooperative polls, not an OS scheduling model.

### B639. Resume at the original completed member

The pending head now finishes between probes. It moves to
the tail behind a pre-existing completed member, shifting
the target position by one. Composition with the prefix
client checks the selected receipt, untouched suffix and
newly published tail with its own payload and owner. A
control uses the pre-publication position on resumption.

### B640. Re-enroll after a nonempty ready prefix

The source-backed insertion cut returns either the original
submission failure or a fresh key. Apply it to the exact
Arena left by prefix service before the suffix is drained.
The retired index may be reused when its generation can still
advance. Its old identity must fail both lookup modes, and
the successor probe must follow the existing queue suffix.

### B641. Keep the old key stale on success or rejection

A successful admission consumes the recycled index, restores
the original active set and free chain, and appends a distinct
generation. The rejected path returns the submission error,
retains the freed index and keeps the ready suffix unchanged.
The negative control substitutes the successor in the mutable
abort lookup. Terminal generations are excluded here and are
covered by the Arena retirement client.

### B642. Attach contracts to the active link edits

The active admission deque now shares construction and
observations directly. Its remaining macro emits the two
types, insertion, unlinking and endpoint selection without
substituting any operation. This makes it a candidate for
ordinary Rust declarations with attached contracts. Closed
specifications expose only the endpoint indices and shape
needed by the public methods. Keep the same production and
Loom edits and require both direct and transitive clients.

### B643. Replace the emission macro with ordinary methods

Production, Loom and Verus include the same Link and
AdmissionDeque declarations. The method contracts now sit
on push_back, unlink, pop_front and steal. No verifier-only
copy of the method signatures remains. The controls use
scripts/mutate.py to remove tail repair or append storage
instead of initializing the selected hole.

### B644. Use native Arena and Key declarations in the JoinSet proof

The Arena projection repeats the key fields, owner-local table
and length observations. Move those definitions and the identity
lookup into one production source shared by a standalone root
and the existing owner generator. Keep the iterator, identifier
acquisition and ghost free-chain arguments in the existing
generator. The new root can directly reject a lookup redirected
to the resident identity without changing verifier adapters.

### B645. Bind public key rejection to the actual table

The Arena root now imports the production declarations and
identity lookup. The existing owner generator uses those types
through its shared Arena root and no longer redefines their
fields, length, emptiness or index operation. One control
replaces the key's arena at native lookup. Another redirects
the generated get wrapper before dispatching to that lookup.
Both operations must reject cross-arena access.

### B646. Check borrows at the public Arena methods

The generated Arena methods lower the optional index and replace
mutable vector indexing with a verifier adapter. Move both borrows
into the existing shared declaration file. Express the mutable frame
using the value at the end of the loan, so a valid edit changes only
the selected payload. A rejected borrow must preserve the whole table.
Keep the generation and owner checks in the existing lookup.

### B647. Check both Arena accessors on native vectors

The public borrow methods now use a match on the checked key and
direct indexing in both builds. The generated owner client consumes
these contracts without substituting a vector adapter. Three negative
controls move to the production declaration file. They forge the key's
identity, redirect an immutable borrow to slot zero or redirect an
exclusive borrow to slot zero. Construction, filtered iteration,
insertion and retirement still use the owner projection. Thread
synchronization around the table remains a caller obligation.

### B648. Refine insertion without replacing the allocator call

The production allocator already has a cell-level contract.
Lift that effect through the public insertion method and reuse
one proof of its free-chain and live-set consequences for both
the standalone allocator and the JoinSet client. The proof can
cover a vacant slot or a vector append on normal return. Resource
exhaustion and unwinding remain outside the contract.

### B649. Connect JoinSet admissions to the returned production key

The public method checks the length change, exact key, free-list head
and physical vector effect in one contract. A common lemma derives
preservation of stale generations, unrelated slots and occupancy from
that effect. JoinSet now passes its handle through the native method,
then applies the lemma. The two direct mutations return a key with
the wrong owner or omit the length increment.

### B650. Derive generation retirement from native removal

The removed cell already records the prior value and generation.
Specify its effect on the owner's vector, list head and count, then
derive live-set removal, free-list shape and expiration with the same
lemma as the standalone slice client. Invalid keys must leave the
entire arena unchanged. No modeled destructor or callback is needed
because ownership of the removed value returns to the caller.

### B651. Reuse the checked retirement path at every owner

The live-set clients now wrap the public insertion and removal
methods in the standalone Arena key root. This includes the JoinSet
client. The generator retains only the counter
and filtered iterator adapters for the table. Two production controls
omit the length debit or recycle the wrong index. The latter must fail
even though the correct payload was extracted.

### B652. Construct each arena using the granted identity

The process-local counter and exhaustion panic require an adapter.
The table itself can be created by one ordinary function shared
with the verifier. Check the exact granted identifier and the
initially empty free list, length and vector there. This isolates
the counter adapter from any choice of table layout.

### B653. Bind occupied values to the production selector

The public iterator now passes a checked selector to filter_map.
The projection wraps that same function in a closure to expose its
postcondition to the iterator specification. It still collects the
result for the ordering proof. One direct mutation suppresses a live
slot, another starts an empty table with a bogus free head. The
adapter controls check forwarding of the granted identifier and
retention of selected values. The process-global counter, its
exhaustion panic and the iterator adapter remain explicit boundaries.

### B654. Exhaust a ready queue whose probes are all pending

The prefix proof for a completed member stops at a selected result.
A JoinSet can also reach an empty queue with live handles still held.
Under the same serialized scan assumption, check the whole initial
sequence, arm every pending observer exactly once and preserve all
member payloads. Then model parent withdrawal before or after an
arbitrary child's completion using the existing registered-waiter
adapter. Waker execution, progress of the child and OS scheduling
remain separate obligations.

### B655. Settle completion following an exhausted scan

The client starts with any nonempty sequence of queued probes that
all return pending. A worker holds a key from any original position.
After the scan registers a parent, a withdrawal can precede or follow
the worker's completion. Exactly one side receives the parent token.
The next scan recovers the original handle and completed output,
expires that generation and leaves the completion queue empty.
Controls stop the scan early or lose the registered withdrawal.
A completion concurrent with the scan itself remains covered only
by the separate prefix examples, not by this quiescent-scan client.

### B656. Check a completion on either side of each pending probe

A worker can finish while the parent scans an initially pending
batch. Split that scan at any prefix length, including zero and
the full queue. The selected child has a registered observer exactly
when the scan already passed it. Check that completion either appends
the key or retains its current position, and that rechecking the
ready queue then returns the completed value. This is one worker
completion during a scan, with no other concurrent event.

### B657. Check delivery at a budget boundary on the actual worker

The new client derives queue membership from a prefix of any size
and checks the number of probes remaining until a completion at
any original position. A negative control changes the callback's
position to the front even when unprobed peers remain. The native
JoinSet test exhausts the cooperative budget after zero, four or
eight probes, drops that join, then completes one member. An
eight-slot worker must accept and run a later job before the next
join starts. That join must return exactly the selected key and
payload, and the remaining keys must retire exactly once.
