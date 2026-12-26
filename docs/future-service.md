# Wakes during child and shared polls

## Verification decision

The safety portion of the woken-child backlog is feasible with Verus.
Track an individual monotonically assigned key, the queued flag, a
publisher or physical queue entry, a claim, and whether the owner is
polling that key. A wake after the flag is cleared must survive a Pending
return. The map removes the entry during polling. Only a Pending return
may restore it. Explicit removal, Ready and unwind prohibit a later poll
of this key. Requeueing after a quota miss must preserve the claim.

For a shared future, the state mutex gives one polling owner. Consuming
the relay flag before polling and rechecking it after Pending must either
preserve a fresh wake for subscribers or permit another clone to claim
it first. Waking and draining the waiter list are separate operations.
A clone that re-registers while busy cannot rely on the first drain alone.

Both protocols require separate assumptions for memory visibility,
successful mutex operations, monotone keys, waker delivery, finite user
polls and fair parent service. Loom and production regressions can check
representative schedules. Eventual repoll is conditional on continued
interest. A removed child, terminal future or dropped final clone never
owes a repoll.

## Evidence and limits

The [temporal proof](../crates/verus-async/temporal/future_service.rs)
tracks the highest notification covered by a Begin. Each requested epoch
eventually has a covering poll or is superseded by removal or completion.
A deferred pop still owns the queued entry. Weak fairness here includes
finishing publication, reaching the child in FIFO order, receiving
budget and returning from a poll. No claim is made for a permanently
starved parent.

A separate relay theorem follows a surviving observer. Its callback may
be detached by a broadcast while another clone is polling. Registering
again and seeing a busy state can consume this notification. The Pending
path publishes Idle before rechecking notification. A waiting clone
then has a callback, an outstanding broadcast, an in-progress check or
a pending review. Another clone may cover the wake instead. The rank
assumes fair poll completion, relay service and observer scheduling.
A terminal unwind is projected to Finish if cleanup completes.

The [weak-atomic proof](../crates/verus-memory/irc11/future_gate.rs)
executes Boolean exchanges on a dense iRC11 history. Even a coalesced
wake publishes its data to the clearing exchange. The first wake after
that exchange owns a fresh publication. The
[source check](../scripts/future-cuts.py) extracts both production
operands and orderings, compares them with the proof and checks the
ordering of key registration and polling statements. This checks source
drift. Map and queue operations, Arc lifetime, mutex linearization and
waker callbacks are still assumptions.

Three negative controls reject polling a removed child, skipping the
relay recheck and weakening the flag acquisition. The source check also
rejects mutations of those statements. The [Loom
tests](../crates/ritsu/loom/tests/future_service.rs) explore coalescing
against dequeue and busy observer registration against the relay drain.

```sh
python3 scripts/future-cuts.py
bash scripts/temporal.sh
bash scripts/memory.sh
cargo +stable test --locked --manifest-path crates/ritsu/loom/Cargo.toml --test future_service
cargo +stable nextest run --locked -p ritsu --test future_set
```

Set `IRC11_VERUS` as described in [memory.md](memory.md) to enable
the weak-atomic checks.
