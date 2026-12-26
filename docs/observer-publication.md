# Observer transfer and final retirement

**Feasibility.** An AtomicWaker may replace or detach registrations while
earlier callbacks are running. Its existing ghost history and permissions
are sufficient to verify that taking an observer preserves unrelated
receipts and final destruction leaves no pending receipt. The last
destructor requires exclusive access. Calling a destructor, catching an
unwind and mutual exclusion remain contracts. A caller that explicitly
takes a handle owns any later wake or disposal.

The [history proof](../crates/verus-async/temporal/observer_history.rs)
tracks the exact receipt map on displacement and acknowledgement.
A public take returns the original observer and leaves all older
outstanding receipts unchanged. A caller can invoke that observer and
retire a captured failure without acquiring the slot again. This last
statement is conditional on the caller using such an adapter.

Exclusive final retirement starts with no outstanding borrowed
operation. If a generation remains stored, the claim and destructor
selector use a non-waking receipt, retire its payload and finish that
generation. Previously finished generations preserve their modes.
The slot and receipt map are empty afterward. An ordinary destructor
may propagate its failure. A destructor entered during unwinding must
use the guarded adapter, whose containment is assumed.

The [runtime tests](../crates/ritsu/tests/native_sync.rs) distinguish
ordinary and unwinding destruction and exercise re-registration inside
a detached observer's wake and destructor. The temporal negative controls
reject an unretired receipt and a different receipt counted as service.

[Source controls](../scripts/observer-cuts.py) check the lock boundary
and routing of the public AtomicWaker and WaitQueue methods through
the verified slot, listener and visitor operations. They reject changes
such as retiring before releasing a guard, losing an overflow batch
or bypassing panic preservation. These checks compare selected Rust
statements after removing comments and whitespace. They complement
the proofs and do not establish mutex implementation correctness.

## Parker timeout races

**Feasibility.** The weak-memory Parker client can compose the timeout
swap with a concurrent signal before or after that swap and a subsequent
fast claim. With a single consumer, one publisher and no intervening
signal this decides exactly which wait consumes the release. A timeout
does not imply that the swap found an empty word. Clock behavior and
the platform sleep remain external.

The [weak-memory cut](../crates/verus-memory/irc11/park_lock.rs)
now verifies the two orderings of the timed wait's final swap and a
single racing release. A release arriving first leaves a notification
for that generation and the timed call returns success. If the swap
wins, the later signal can be prepaid to the next claim. In either
case the successful consumer acquires the publisher's view and the
token is spent once. A negative control rejects treating OS expiry
as failure after consuming a signal.

[Loom](../crates/ritsu/loom/tests/parker.rs) also checks a late release
that may arrive after the next consumer registers, and a second release
coalescing with a publisher blocked on the sleep mutex. Visibility is
checked before joining the producer to avoid a false synchronization
edge. Wall-clock expiry is an input in these tests.

The delayed-release case covers a signal issued after the next waiter
enrolls. Each empty expiry and re-enrollment advances the word by two
modifications. New notifications refer only to that later enrollment.
When the sleep guard transfers the current producer view, the next
predicate inspection cannot go back to sleep. Even a second producer
coalescing after notification, without its own mutex transfer, contributes
its view to the consumer's final acquisition. Six source controls check
the runtime's registration, guard and terminal-swap paths.

## Target cancellation in WaitQueue

**Feasibility.** A listener owns an affine key until final polling or
cancellation. The existing queue operation returns the observer, if
present, and removes that key. Its service projection can distinguish
withdrawal from repolling. Before selection, a registered observer
must be retired. After selection, the previously detached batch still
owns the callback. Cancellation must not shrink that batch, signal a
different listener or imply that the cancelled task was woken.

The proof in [listener_handles.rs](../crates/verus-async/temporal/listener_handles.rs)
keeps the existing persistent-subscriber theorem and adds an alternative
which admits target withdrawal. Its terminal predicate means the key
has retired and no callback work remains. The role responsible for
progress can be the publisher, the iterator, a callback or the poller.
Dropping a pending listener with an observer adds one destructor return,
which may be an isolated panic. A previously detached observer can still
run after withdrawal. The proof assumes fair service of each current
role and that callback boundaries return. It does not infer that an
executor schedules a task after a failed callback.

The accompanying Loom case races cancellation of either the inline
or overflow registration against detachment and immediate reuse of
the queue. The listener mutation discards already detached work and
failed the service relation in [the temporal checks](https://github.com/mkusaka/ritsu/actions/runs/52023508481/job/160853158590).
The [Loom checks](https://github.com/mkusaka/ritsu/actions/runs/52024114107/job/160855003953)
covered both positions with and without a registered observer.

A finite cross-check covered 6,656 withdrawal states with four possible
keys and up to four outstanding reads and writes each. It checked strict
rank descent and the equivalence of zero remaining work and settlement.
For two old keys and a fresh registration, 16 serializations checked
ownership before detachment, before each visit and after the last visit.
These checks exercised an independent model only.

## Withdrawal during batch delivery

`withdraw_and_drain` composes the two linearization orders with the
same invocation loop used in the listener proof. If withdrawal wins,
the observer is returned to the cancelling caller for retirement. If
detachment wins, the batch retains the observer. In each order, the log
covers exactly the remaining registered callbacks in key order. It
retains the first failure and disposes of later failures. The proof
leaves the cancelling caller's destructor and foreign callback behavior
outside its boundary.

The Rust test `withdrawal_and_failure_preserve_the_exact_dispatch_sequence`
enumerates 4,096 combinations of four possible targets, registration
and failure masks, cancellation order and unwind state. It uses the
runtime ticket, detachment, selection and failure-retention functions.
An independent enumeration passed all combinations, including 856
with multiple callback failures. The reversed-order mutation changes
ownership in 2,048 combinations. The same Loom and temporal checks
ran the Rust enumeration and rejected the reversed-order mutation.

## Guarded descriptor notification

A readiness direction has two sets of subscribers. Futures use the
borrowed event or the inline edge with a shared overflow event. Manual
polls share an event retained in `Waiters`. Guarded delivery must reach
both sets even if a callback on the first one panics. Queue locks must
be released before entering a callback.

The source checks in [observer-cuts.py](../scripts/observer-cuts.py)
follow `Direction` through both branches. They cover inline registration
and detachment, overflow publication, the owned event used by pollers,
the borrowed event and the guarded head and tail loop. They also check
public listener poll delegation and removal of the observer before
retirement. The inline edge checks preserve the direct generation on
refresh and drop, release the slot lock before retiring an old observer,
and delegate shared polling to the overflow listener. Twenty guarded
mutations include replacing the stored
event, skipping pollers, truncating the overflow batch and letting
a callback unwind out of the driver. The checks compare source text.
The operating system's readiness delivery and the behavior of foreign
callbacks remain assumptions.

## Observer displacement during repoll

A pending listener replaces its previous observer. If publication has
already removed the ticket, polling returns the unused new observer.
Both paths in `Enrollment::poll` unlock before retirement. The service
projection `refresh_and_retire` joins the exact ticket and observer
permissions returned by `poll_cut` to the shared `finish_one` selector.
It checks that an outer unwind selects the isolated adapter and that
ordinary retirement returns the actual callback outcome. The mutation
forces ordinary dispatch during unwinding.

This projection ends at the ownership transfer to the callback. An
observer may reenter the queue. Any further locked changes are separate
operations. Isolating a callback and detecting an outer unwind remain
runtime assumptions. The [refresh regression](https://github.com/mkusaka/ritsu/actions/runs/52024114107/job/160855003947)
exercises both inline and overflow registrations during a real panic.

## Retirement after listener withdrawal

**Feasibility.** The affine ticket and exact removed observer in
`retire_target` identify the only destructor the cancelling caller can
own. The existing selector can account for that destructor without
assuming the publisher waits for cancellation. A notification that
already won keeps its own outstanding callback obligations.

`withdraw_and_retire` projects a drop to a withdrawal and, only for
a stored observer, a callback return. A queued ticket is settled on
return, including the case where it was never polled. A detached
ticket leaves the publisher's complete dispatch state unchanged. The
mutation returns the state before a destructor finished, leaving a
callback outstanding. As with repoll, this checks ownership and adapter
selection. It relies on the adapter to contain an unwind and on callbacks
returning to their boundary.
