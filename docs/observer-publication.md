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
