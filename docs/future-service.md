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
the relay flag after registering the driver makes that driver selectable
throughout a poll. The state mutex encloses registration. A busy peer may
register, but cannot claim or displace the active driver. The driver's
exclusive mutable borrow excludes a concurrent withdrawal of its own key.
The proof can count waiting entries and a detached selection separately.
After Pending, every departure of a selected clone must either reduce the
waiting population or leave a latched wake for a future arrival. This is
a finite-rank argument because registering a new idle caller while notified
claims the turn. Physical map operations and callback delivery need separate
evidence.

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
The registry client now uses the same generic deque operations to admit
a child, claim the head and restore a deferred entry. It also shares
parent replacement and withdrawal with the Rust wait adapter.
A deferred pop still owns the queued entry. Weak fairness here includes
finishing publication, reaching the child in FIFO order, receiving
budget and returning from a poll. No claim is made for a permanently
starved parent.

The relay theorem models a single selected observer. An inner wake
advances a request counter, including coalesced wakes. A claim registers
its driver, consumes the notification and covers all requests through
that instant. The driver cannot leave or poll concurrently while it owns
the child. A wake during this interval selects it, and Pending leaves that
selection intact. A poll by any clone after publication can claim the turn.

While polling, peers may register up to the identity bound. After Pending,
the rank counts remaining registrations and the detached selection. A
selected drop transfers the turn, strictly reducing that rank. Without a
successor the wake remains latched. Progress assumes completion of an
active poll and eventual claim, selected withdrawal or abandonment of the
last handle. Keeping a selected clone forever without service can stall
the future. The [race projection](../crates/ritsu/loom/tests/future_service.rs)
checks registration, consumption and transfer competing with Pending.
[Production Loom tests](../crates/ritsu/loom/tests/futures.rs) exercise
the real relay.

The map client checks registered key counts, driver preference, coalescing,
detachment, refresh and withdrawal against this projection. A selected key
is absent from the map. Withdrawing it cannot retire another observer before
dispatching the successor. A control skips the transfer on withdrawal.
Source checks constrain the relay bodies and their call sites. The model
projects the first key of the map to a key iterator and only relies on
membership. The map API, exclusive access by clone identity, the bound on
fresh identifiers, mutex serialization, callback delivery and stable
addresses remain assumptions.

The [weak-atomic proof](../crates/verus-memory/irc11/future_gate.rs)
executes Boolean exchanges on a dense iRC11 history. Even a coalesced
wake publishes its data to the clearing exchange. The first wake after
that exchange owns a fresh publication. The
[source check](../scripts/future-cuts.py) extracts both production
operands and orderings, compares them with the proof and checks the
ordering of key registration and polling statements. This checks source
drift. Map and queue operations, Arc lifetime, mutex linearization and
waker callbacks are still assumptions.

Negative controls reject polling a removed child, skipping selection on
withdrawal and weakening the flag acquisition. The
[Loom race projections](../crates/ritsu/loom/tests/future_service.rs) explore coalescing against
dequeue and busy registration against driver withdrawal.

## Terminal observer ownership

The idle claim client checks that replacing the slot with Polling moves
the exact child out only when the notification bit was set. The publisher
uses the current relay state after concurrent peer changes. A pending
return preserves alignment and completion closes further admission.
The projection treats pinned futures and cached outputs as opaque handles.
Rust enforces their types and the locks serialize these operations.

When the owner publishes Done or Panicked, a final self-wake may already
have removed its registration. No other clone can own that selection.
The terminal client projects all remaining callbacks onto the map without
the driver key. Removing the driver leaves this obligation unchanged.
Withdrawing another clone removes exactly its own obligation. Swapping
out the map preserves all outstanding observers and leaves an empty
registry. Each visit removes one entry and dispatches only for non-driver
keys. The client runs the same swap, observer insertion and removal
bodies as Rust and Loom. It models the consuming iterator with successive
key removals. It assumes normal iteration,
callback isolation and no new registration after state publication.

The production Loom case races terminal publication with another wake
and the withdrawal of a peer. The surviving peer receives exactly one
callback. The peer leaving before the batch detaches can receive none.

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

When a completion, explicit removal or unwinding poll removes the final
child, the reusable set clears stale entries and takes the registered
parent under the queue mutex. Parent disposal occurs after unlocking
and preserves the current outcome or panic. Previously an empty set
could keep a task alive until its next registration or destruction.
An already publishing child may still append a stale key. Registry
membership checks continue to exclude it from polling. A regression
checks the parent's reference count on all three paths, and two source
mutations remove detachment or disposal isolation.

The SC child client now executes the retirement exchange on both removal
and completion. It sets the bit permanently. The iRC11 history proof
covers each later true exchange on the same location, conditional on
registry exclusion of any further claim. A publication that acquired
its right before retirement can still reach the deque. The final-child
client checks all three cases. With no publication, retirement takes
the parent. With an early append, the publisher took it already. With
a delayed append, the retired registry rejects the stale entry and the
old parent is gone. The clearing step models an empty logical deque,
without claiming anything about allocation capacity. The production
Loom case races removal with publication and checks the parent count
after both operations complete. It uses the standard Arc and cannot
interleave inside its reference-count operations.

## Cancellation of an individual wait

A pending `FutureSet::next`, `FutureSet::next_with_key` or
`OrderedSet::next` owns the only mutable borrow of its set. Dropping it
takes the parent registration under the queue mutex, then disposes of
that waker outside the lock. A concurrent publication can win the race
and take the parent first. Either order preserves the child's ready
entry and any buffered output. A ready return disarms this cancellation
guard. Direct manual polling has no separate wait object to drop.

The `cancel_parent_wait` client checks both lock orders after a wake
obtains its publication right. Exactly one side takes the original
registration and the next claim still returns the original child.
Tests check reference counts for both set types. Loom races cancellation
with publication using the production queue, then receives the original
key. Source checks guard the withdrawal and disarm. Exclusive borrowing,
destructor execution and callback behavior remain Rust assumptions.

## Retaining ready children

Compaction uses the same registry membership test as polling. The
`retain_order` proof projects a stable retain onto the sequence of child
keys. Filtering its result to any subset of still-live keys gives exactly
the same sequence as filtering the original input to that subset. In
particular it preserves each live key's multiplicity and the order of
any pair of live keys. The empty-registry shortcut discards everything.
This relies on the standard deque's stable retain contract. A late wake
may still append a removed key, which polling rechecks independently.

### Child flag exchange

The production gate macro supplies both the bit and the memory order to
the iRC11 exchange proof. The wake and retirement paths set the bit.
Starting a live poll clears it. The proof expands the same operation
with tracked thread views and permissions. The source check rejects
weakening the exchange, sealing with false or starting a poll with true.
