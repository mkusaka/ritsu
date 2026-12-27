# Task rights and FIFO progress

Run from the repository root with the pinned Verus toolchain active.

```bash
bash scripts/check.sh proofs
bash scripts/temporal.sh --negative-only
bash scripts/temporal.sh
```

The regular proof suite includes [task rights](../crates/verus-async/proofs/rights.rs).
The negative control verifies the original lifecycle, then edits a temporary
copy so a wake during a poll leaves the task running without recording a
notification. The check requires a postcondition failure in
`wake_during_poll`. A compiler failure alone cannot pass this check.

The full temporal script also downloads [verus-tla](https://github.com/anvil-verifier/verus-tla/tree/ff97d67bd2dd1e3f277dbf182d4c907aa7b0eee8),
checks the pinned SHA-256 digest, caches the archive under `.tools`, verifies
and builds the library, and imports its proof metadata. This optional path
keeps the Cargo workspace and regular proofs independent of the download.
The proof relies on Verus, vstd, and the imported library's trusted definitions
and axioms.

## Per-task safety

The model uses the same transition table as the runtime. It starts with one
enqueue obligation. Publishing and popping move the obligation into the queue
and then to a worker. Only a claimed queued task can enter a poll. Cancellation
of a queued task preserves its ticket for cleanup, even between pop and begin.
Cancellation of an idle task creates a cleanup ticket. The invariant bounds
the sum of outstanding, queued, claimed, polling, cleanup and destroyed counts
by one. It also permits a join result to be consumed before the completing
poll returns and bounds both resolution and consumption by one.

These are mathematical counters over serialized actions. Refinement from
concrete atomics, queue storage and ownership to these actions remains open.
The [join and retirement refinement](join.md) covers selected cleanup transitions. It assumes correct owner withdrawal and does not verify Rust unwinding or shutdown as a whole.

## Conditional progress from wake to service

[The temporal proof](../crates/verus-async/temporal/fifo.rs) tracks one wake
that requires a new queue entry on a live owner. It starts before delivery,
with a well-formed FIFO whose head is at or before its tail. All tickets use
unbounded ghost counters. The tracked wake moves through three stages.

1. Pending means the wake still needs delivery.
2. Delivered means an insertion is owed. At publication the wake obtains
   the current tail ticket, and the tail advances by one.
3. Published keeps the original ticket. Service has occurred when the head
   passes that ticket, including when the worker dequeues it for cleanup.

Other arrivals, pops and stuttering are allowed throughout. In particular,
other arrivals may overtake the wake before publication. The number of
predecessors is unknown at delivery. After publication, arrivals cannot
increase that number. Each pop decreases it until the tracked entry leaves.
The proof uses `wf1` and induction over this rank. It introduces an
existential rank at publication using `leads_to_exists_intro`, then combines
the three stages with `leads_to_trans`.

The theorem assumes weak fairness of **delivery and publication for the
tracked obligation** and **pop for the whole queue**. An action that remains
enabled must eventually run. No fairness hypothesis names the tracked
ticket's own dequeue. Service alone cannot prevent a stalled publisher
from delaying an unqueued wake forever. The theorem about an already queued
ticket uses only pop fairness.

The same file ties publication and service to the
[queue functions](../crates/ritsu/src/dispatch_steps.rs) of the local executor.
Each queue entry stands for one ticket. Queuing the tracked task is the
publication step, a turn without a ready root is a service step, and the turn
that passes the tracked ticket returns the tracked task. A ready root takes a
turn without serving the queue. That the owner keeps taking turns, and that
the root does not stay ready forever, are part of the fairness assumption.

The model assumes that the tracked obligation survives until publication.
A coalesced wake may instead reuse a ticket, and shutdown or completion can
remove the need for insertion. Those cases require a different projection.
The proof does not establish that OS scheduling, lock acquisition or the
concrete executor supplies the assumed fairness. A blocking poll can violate
it. Dequeue does not imply future completion, a latency bound or fairness
between workers.

## Executable transition check

[The executable harness](../crates/verus-async/proofs/executable.rs) checks
the shared bodies of the Rust const functions `step` and `apply` in Verus
executable mode. For every state and event, `apply` preserves the modeled
transition and requests publication exactly for an idle wake, idle cancellation
or a pending return after notification.

The rights proof checks the same decision in specification mode. In
`apply_refines_dispatch`, each requested insertion discharges one new enqueue
obligation and increments the modeled queue count once. Starting a poll consumes
one claim. In `cancel_after_claim`, cancellation after a pop leaves the claim
with the worker. A stale begin cannot start a poll and the claim can move to
cleanup without a second insertion.

This assumes equivalent macro expansions, a live queue and execution of each
requested insertion once. The proof covers the decision and modeled accounting.
It does not check the weak reference upgrade, mutex, physical queue mutation
or compiled binary.

## JoinSet service with continuing arrivals

The [JoinSet client](../crates/verus-async/temporal/join_set.rs)
tracks one retained generation. Every accepted key gets an initial
probe. A finished result retires the handle at that probe. Otherwise
the probe installs one completion callback. The callback can enqueue
the second key behind an arbitrary finite prefix of older arrivals.
Later arrivals do not increase either rank. The second probe consumes
the result without registering again. Replacing a predecessor removal
with a stutter breaks both the rank and queue transition checks.

Weak fairness is required for parent probes, resolution of the selected
pending child and publication by the detached callback. The parent must
keep calling `join_next` through intervening returns and budget yields.
A permanently pending child need not complete. The executable witnesses
use the shared Rust FIFO, join slot and receipt operations. Generation
uniqueness, lock serialization, callback execution and preservation of
the set across polls remain assumptions. The physical result permission
is checked separately by `completed_member` in the included queue proof.

### Completion wait progress

[Bounded ring waits](../crates/verus-async/temporal/stall.rs) project a
nonempty batch onto (active − 1) × limit + remaining nanoseconds. Expiry
and a completed batch map to zero. Successful scans may renew the whole
budget only after reducing the active count. Equal clock samples may
stutter. Weak fairness of a decreasing step while positive assumes that
the owner runs, kernel calls return and the clock advances on retries.
The terminal self-loop makes zero absorbing. This proves exit to
completion or recovery under those assumptions. The separate retirement
theorem needs an actual witness for each outstanding slot.

### Sticky cancellation

The [listener proof](../crates/verus-async/temporal/cancellation.rs)
covers a continuously interested subscriber, including an installation
holding the waiter lock when the flag changes. Weak fairness applies to
completion of that installation, detachment and ordered callback delivery
by the winner, and another poll. It does not require a cancelled listener
to keep receiving callbacks.

The [iRC11 companion](../crates/verus-memory/irc11/token.rs) uses the
swap and read orderings compiled into the token. Only the first swap
receives false. Later publishers acquire the winner's earlier writes.
A subscriber with the winner's end view cannot read the initial false,
even through later swaps. A reader without that view can still see false.
The mutex or wake handoff establishing the view and the mapping to one
contiguous per-token RMW history are premises. Reading true alone does
not certify that callbacks have run.

### Batch credits and stall rank

The active_turn client now derives the active count from occupied
slots. It consumes an arbitrary visible sequence using the shared
full-generation lookup and counter debit. On error, exactly the valid
prefix has spent credit. A successful pass with no CQEs retains its
deadline. A nonempty valid pass either empties the batch or lowers
the stall rank even with a fresh deadline. The mutation that treats
an invalid CQE as progress breaks the credit invariant.
The projection assumes a faithfully enumerated CQ and returning
completion callbacks. Recovery starts a separate progress argument.

### Limited copy service

[Frame service](../crates/verus-async/temporal/transfer.rs) counts
unconfirmed bytes twice and subtracts the bytes already staged inside
the current boundary. A successful read or short write reduces that
rank. EOF, invalid counts and other terminal errors end the call.
No progress is required for a retained suffix past the target. The
argument assumes repeated service, honest endpoint counts and no
unreported side effects across cancelled calls.

### From a stalled scan into frozen recovery

The [stall client](../crates/verus-async/temporal/stall.rs) adds one
unit per live slot to the bounded active-scan rank. An invalid CQE
or expired deadline removes the active part of the rank, preserving
the remaining slot count after all earlier successful debits. Thus a
failed scan cannot by itself establish retirement. An unentered tail,
a matching data receipt or a witnessed drain removes ownership from
the same array. The frozen step is monotone and strictly decreases
the rank whenever the array changes.

The existing weak-fairness descent theorem applies to this projection
when time advances during empty active scans and some terminal witness
is eventually serviced for remaining frozen work. A permanently missing
completion with a queued data suffix can violate the second assumption.
Repeated empty scans alone cannot prove release. Publishing zero and
waking the observer still require the separate delivery argument.

### Two successive drain waits

[The shutdown projection](../crates/verus-async/temporal/retirement.rs)
first follows owner delivery through exit, callback dispatch and
observation. It can then enter any finite retirement rank. The second
wait may see more predecessors than the first. Existential introduction
at the phase boundary avoids assuming a common queue bound. Reopening
owner service after handoff violates the descent proof.

This applies to a continuously awaited drain. It assumes the owner
returns or unwinds, all outstanding payloads obtain terminal evidence
and notifications and polls receive weakly fair service. An expired
caller is outside that premise. It can return while work remains.
The proof does not imply a numerical bound on syscall time.

The [strict Linux check on 6c429aff](https://github.com/mkusaka/ritsu/actions/runs/52003950677/job/160790463470)
passed all 86 selected tests. These include a real asynchronous owner
drain through a retained producer handle, repeated common-driver drain,
and delayed prefix delivery with an unentered second write.
