# Join panic payload ownership

**Feasibility.** Verus can check the actual panic selection methods,
the inline poll decision and the result selector shared by both
worker representations. Payloads are opaque values with separate
linear permissions. The proof can track which one is returned and
which one is passed to disposal, including two consecutive panics.
Catching an unwind, pin replacement, locking, allocation and invocation
of arbitrary destructors are external contracts. The join error's
private boxed mutex is represented by ownership of its contents.

[The proof client](../crates/ritsu/proofs/panic_payload.rs) verifies
the [shared methods](../crates/ritsu/src/runtime/cleanup_steps.rs) used
to record failures and take a reason, then checks both task layouts.
The inline case runs the production exit macro. The separate case
uses its outcome and cleanup methods with the same payload inputs.
Pending retains its lease. Among terminal outcomes the selection is
as follows.

| Poll | Future destruction | Join result | Displaced resource |
| --- | --- | --- | --- |
| Value | Clean | Value | None |
| Value | Panic | Destructor panic | Value |
| Cancelled before poll | Clean | Cancellation | None |
| Cancelled before poll | Panic | Destructor panic | Empty cancellation |
| Panic | Clean | Poll panic | None |
| Panic | Panic | Poll panic | Destructor panic |

The client uses the serialized reply operations to route a terminal
result through publication, withdrawal and observation. Withdrawal
before publication leaves the result with the worker. Later abandonment
transfers it to handle cleanup. Observation returns it to the caller.
The proof consumes distinct pointer permissions for both failures,
or for a destructor failure and a displaced value. It also covers
cancellation followed by a destructor failure. Pointer permissions are
proof witnesses. Production moves Rust values directly.

The [worker cleanup regression](../crates/ritsu/tests/worker_cleanup.rs)
uses two payloads whose destructors panic. It waits for the secondary
payload to be destroyed on the worker before consuming the primary
one on the caller and checks that the worker still accepts work.
Two CI controls corrupt the destination of the secondary payload
and the extraction of the primary payload. The proof covers the
routing decisions under serialized access. The executor, observation
scheduling, callback adapters and the rest of the unwind machinery
remain outside this client.

## Cancellation while collecting a group

**Feasibility.** The completed prefix of a pending join_all still belongs
to the runtime. Verus can check the transfer of that vector on success
or cancellation and the consuming loop that calls the isolated disposal
adapter for each element. The adapter's containment of Rust unwinding
needs independent regression coverage.

The regression first reproduced an escaping destructor panic with
one completed child followed by a pending child. The corrected test
collects three failures before a suspended wait and cancels the group
with and without stealing. Each payload reports disposal on the cancelling
thread before panicking, and the worker accepts another submission.

The collection guard now transfers the complete vector to its caller
only on success. Drop consumes any remaining prefix in submission
order with one isolated call per result. The shared transfer and loop
proofs establish that a successful handoff leaves no work for Drop
and an abandoned wait passes every collected element to disposal.
A negative control removes the vector transfer. This guarantee ends
once the application owns the returned vector.

The same guard protects the sparse output vector of future::try_join_all
and its infallible wrapper future::join_all. An empty slot carries no
payload. On cancellation or the first child error, the pending collector
disposes of completed entries in input order. The regression reproduced
an escaping destructor with one completed entry before the fix. It now
covers three failing destructors on both cancellation and error, including
preservation of the child error. Child future bodies and their own
destructors remain separate from this guarantee.

## Future set cancellation

Independent regressions reproduced escaping destructor failures for an
unfinished FutureSet child, a waiting OrderedSet output and the final
registered parent observer. Each abandoned member now has separate
panic isolation. Explicit removal still transfers the pinned child to
the caller. A poll panic propagates after the child is retired. During
ordinary completion the child destructor can still propagate its own
panic, and the unreturned output is then disposed under isolation.
The tests check insertion order with three failing destructors, the
original panic payload and parent release without a wake.

A separate failing regression exhausted the cooperative budget, popped
a live child and triggered a panic in the parent's yield callback.
The child's queued bit remained set while the physical queue was empty.
A scoped probe now restores the key on yield or unwind, and disarms
before the poll clears the queued bit. These cases use runtime tests.
The proof of the collected vector above does not cover the ready queue
or individual user future implementations.

The [join payload proof](../crates/ritsu/proofs/panic_payload.rs) now
instantiates the checked completion queue with the selected outcome.
For a set, either an immediate result or a second probe after callback
publication returns the same key and the first panic payload. The later
destructor failure remains separate. For an ordered group, the induction
covers any finite completed prefix. Each borrowed wait may cancel
before or after its callback is captured. A successful collection
returns the ordered outcomes. An abandoned collection sends precisely
the completed prefix to isolated disposal and leaves the remaining
handle identifiers available for cancellation. This proof assumes
terminal poll inputs and the completion queue's budget service premise.

## Sparse outputs and cancellation

**Feasibility.** Indexed joins can reuse the executable window store
and the collected-vector teardown proof. Model a finite trace of
distinct admitted keys in completion order and cancel at any prefix.
The proof boundary is the allocation of the slot vector, the set's
delivery of a key at most once, and the unwrapping iterator after
successful transfer. No ordering of child completions is required.

The indexed client now checks an arbitrary completion prefix against
the production slot store and collection drain. On abandonment each
occupied position reaches its own disposal invocation in input order.
Empty positions deliver `None`. On success every position contains the
unique value returned for its key and the drain is empty. The slots are
modeled at their final admitted length, since later pushes only append
empty slots. Callback termination and unwind containment remain contracts.

[Source checks](../scripts/future-cuts.py) connect the guard and transfer
sites in indexed joins, pair joins, stream collection, chunking and
supervision. The checks detect selected statement changes. They do not
verify Rust drop glue or the complete bodies of these combinators.
[Regression tests](../crates/ritsu/tests/abandoned.rs) exercise cancellation,
sibling failure and supervisor restart with panicking destructors.
The supervisor keeps its existing child destructor failure precedence
and retires the displaced error separately. A failed restart attempt's
payload is isolated on replacement or cancellation. Successful handoff
leaves the caller responsible for the final report or vector.

**Registry feasibility.** For joins that privately own the set, key
generation, entry insertion, stale-key testing and removal can use the
standard library's verified map interface with the inner integer key.
The goal is to derive distinctness by tracking live entries as the exact
complement of completed indices. Pending reinserts the claimed entry.
The join does not expose explicit removal, so on success an empty
registry implies every admitted index has been completed.

The [registry operations](../crates/ritsu/src/future/registry_steps.rs)
now run with the same integer keys and map calls in Rust and Verus.
The registry induction starts empty, rejects rollover, extends the
live domain on admission, ignores stale wakes and restores a pending
identity. A successful poll removes a live key and extends the history
with a distinct in-range completion. On this private join path the
indexed client derives coverage from an empty live map. Cancellation
requires no coverage. External removal and an interrupted child poll
end that successful history. Future internals, allocator failure and
recovery from unwinding a public set remain outside the induction.
