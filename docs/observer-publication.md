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
