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

**The relay theorem below no longer describes production.** It models the
first version of Shared, where every wake was broadcast to all clones. A wake
now selects one clone, and dropping a selected clone passes the turn on. The
theorem and the relay case in the `future_service` Loom test must be adapted
before they count as evidence for [shared.rs](../crates/ritsu/src/future/shared.rs).
Until then its evidence is the [Loom test](../crates/ritsu/loom/tests/futures.rs)
that compiles the production source, and Miri.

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
relay recheck and weakening the flag acquisition. The source check covers
FutureSet only and rejects mutations of the first and the last. The [Loom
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

## Child budget claims and cancellation

**Feasibility.** The deque and child map have vstd specifications.
A projected physical queue can therefore check the claim spanning a
checkpoint, restoration at the front, coalescing across that interval,
and rejection of a stale key. Model the flag exchange with an SC
permission and retain the separate iRC11 and source checks above.
Unwinding itself requires the runtime regression, including a
panicking wake during budget exhaustion. The mutex, Arc and Rust Drop
execution remain assumptions.

The physical client checks pop, append, guard restoration and the
membership-tested claim with a BTreeMap, VecDeque and a permission
for the tracked child's flag. Unrelated arrivals extend the logical
queue after any held claim. A coalescing wake still updates the
requested epoch while the claim is held. A checked execution follows
a linear payload permission through yield, a later peer, a wake inside
a poll and the two possible endings. A second poll consumes the same
payload, or removal owns the payload and the stale queue entry is skipped.

An additional proof control rejects restoring at the tail. Source controls
check the physical pop direction, requeue guard and disarm statement.
The [regression](../crates/ritsu/tests/future_set.rs) reproduces a lost
child when a cooperative yield callback panics before restoration.
The scoped guard now restores the claim on both yield and unwind.
These projections use keys in place of Arc handles and assume the
corresponding operations run under their documented exclusive access.

## Cleanup when polling fails

The shared poller now isolates the future destructor while a poll
panic is already unwinding. If a completed future instead fails during
destruction, a separate guard isolates the unreturned output. Before
the change, each case independently aborted a test process when the
secondary destructor panicked. The regressions check that the original
panic reaches the polling clone, that each destructor runs once, and
that another clone observes the poisoned state. Two source mutations
remove these guards. Rust unwinding, arbitrary user code and panic hooks
remain outside the formal model.

## Retirement on unwind

The registry removes a child before polling it. A panic previously
bypassed retirement, so a saved waker could enqueue that removed key
and take a later parent's registration. The per-poll guard now retires
the child on unwind before the entry destructor runs. Normal return
disarms it, leaving the ordinary Pending and Ready paths unchanged.
A wake already in publication can still arrive late. Membership
checking excludes that stale entry from polling.

The production test `a_panicked_child_cannot_take_the_next_parent_registration`
checks separate old and live wake deliveries. Two source controls remove
retirement or disarming. These constrain the projection. Rust unwinding
and the timing of destructors remain assumptions.
