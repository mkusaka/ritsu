# Subscription loop refinement

This page checks the fixed driver and its retained-readiness trial. The [switch rehearsal](task-core-stage2.md) uses the [moving-core attempt](core-readiness-proof.md#fresh-read-evidence) instead; the old feature does not select it.

## Feasibility

The Linux and macOS drivers use the same operation loop. Check the
complete loop over arbitrary finite prefixes of operation outcomes.
Project an interrupted attempt, a would-block result and any terminal
result into distinct cases. A listener is a unique ticket labeled
with its creation attempt. Any wait must use an older live ticket
after a would-block result (fresh or validated below) and a successful failure check.
Interruptions must retain the ticket. A terminal attempt may abandon
the ticket, which relies on listener drop withdrawing it.

The verifier cannot execute an OS call, suspend an async frame or
guarantee that an edge arrives. Model resumption and retained notification
as environment obligations. Distinguish readiness already present at the
retry from a new notification after it. An operation may still block if
another reader consumes the data. Do not claim every socket makes progress.

## Retaining a miss across enrollment

`retained-readiness` is an opt-in experiment for native async `read_with`
and `write_with`, including accept. It does not change the hand-poll loop,
[stream shortcuts](http2-cpu.md#scope-of-reuse), or fallback. Unlike the
[prototype](core-readiness-proof.md#one-report-without-a-retry), there is
no shared READY bit for a competing reader to clear. Like Tokio 1.55.0's
`runtime/io/registration.rs`, the decision uses a pre-call observation.
The nightly swap check enables `retained-readiness` for `readiness.rs`;
[the inline wake regression](../crates/ritsu/src/io/readiness.rs) checks that
notification observes the updated report.

**Invariant.** For one live interest and direction, a wait cannot lose a
report between the operation's observation and suspension. Either this
operation tries again, terminates or cancels, or its own listener retains
selection or is owed notification. In particular, an unresolved quiet wait
requires a real WouldBlock covering the last report not covered by that
listener. A peer's empty read is not evidence for this operation.

1. `Direction::notify_guarded` advances the direction's counter before
   broadcast, even with no waiters. `Attempt::run` samples before calling
   the operation. Only a miss that installs a fresh ticket saves this
   sample, and only the next iteration can consume it. Nothing writes an
   older counter back. Saturation disables reuse permanently.
2. If broadcast passed the queue before enrollment, its increment precedes
   the subscribing lock acquisition. The following acquire load must see
   that increment or a later one. A report since the sample therefore
   forces a real retry. Otherwise enrollment came first: even if the load
   misses the increment, detach selects the ticket or finds it already
   selected or withdrawn. Selection before first poll makes that poll ready.
   Inline overflow is lazy. Its post-enrollment zero-add and the report RMW
   are ordered on the same atomic: either the comparison sees the report
   or the reporter acquires publication of the overflow queue. This does
   not require a second kernel edge for persistent input.
3. `at_home` still settles placement before returning a reused miss.
   Moving adds the new watch before removing the old and keeps the same
   interest, queues and counters. A new watch must report existing readiness.
   Eviction notifies both directions; a stale token cannot name a new
   interest. Each waiter owns its own ticket and sample, so dropping one
   cannot consume another's report. `retry_interest` checks failure again
   before awaiting; later failure broadcasts. Interruptions retain the
   ticket but not the saved miss. A selected listener still costs a
   checkpoint before retry.
4. Both EPOLLET and EV_CLEAR require eventual reporting of a new relevant
   edge. Linux ERR/HUP and kqueue EOF/ERROR select both directions; Linux
   RDHUP selects reads. EOF, success and non-retry errors return directly.
   Readiness need not mean success. On the fallback, async-io's readiness
   wait must observe persistent readiness when armed or deliver a later
   change; hand polls install the real listener before level arming. This
   is a dependency contract, not a claim to retain transient fallback events.

`python3 scripts/subscription.py` projects the actual loop including the
one-use sample. Between observation cuts, `reports` iterates the production
`advance_report` over any finite machine-sized count. The invariant ties
that sample to the preceding ticket and rules out `unchanged` after any
intervening visible report. The existing physical histories below cover
selection after enrollment. Controls omit comparison, take the post-call
word or overwrite a newer report. Source checks pin atomic access, ordering
and settlement. Verus does **not** prove atomic visibility, that queue edits
and report cuts describe one kernel history, or OS, scheduler and callback
progress. The [Loom client](../crates/ritsu/loom/tests/readiness.rs) races
one persistent edge with one waiter in both access modes and expects all
three broken variants to strand it. It models a queue mutex, not lazy
initialization or actual kernel delivery.

**Counts, not timings.** On Linux arm64 in Docker, Rust 1.101.0 release,
`recvfrom` per 64-byte echo and `accept4` per connection each fell from
3.00 to 2.00, matching the prediction of one fewer empty call. `sendto`
stayed at 1.00 per echo and `fcntl` at 2.00 per connection. Build `probe`
in `perf/baseline` with `--locked --release`, first without features, then
with `--features ritsu/retained-readiness` alone. In `perf/baseline.py`
restrict `WORK` to `echo` and `accept` and run `system_calls(('ritsu','tokio'))`
after each build. It differences 1,000 and 500 operations in three rounds
and reports medians. The new counter costs one word per direction and an
atomic update on each report. The [paired screen](#result-of-the-screen) did
not justify a new default.

## Paired Linux screen (fixed before timing)

Dispatch `baseline.yml` with `readiness=true`. Keep the default unless both
x64 and ARM win and the correctness checks still pass. On each of three
runners per architecture, build the same revision twice on Rust 1.101.0
release, changing only `ritsu/retained-readiness` and keeping the same
Linux accept path in both arms. Run five adjacent pairs per case; alternate the first arm by
round and host. No comparison between unpaired jobs.

- Use the baseline's 64-byte echo (64 connections closed and 20k/s),
  even-paced, busy-worker and blocked-worker (5k/s), plus one-worker-paced
  for concentrated load. Keep owner tails beside overall latency.
- Use the probe's serial HTTP/1.1 keep-alive GET (closed and 2k/s, latency
  from scheduled arrival), and fresh TCP connect, half-close and wait for
  EOF (closed). Use 500 ms warm-up and 2 s windows. Report p50, p99 and
  p99.9 in microseconds, server CPU us/completion and completions/s.
- Separately, enroll a pending byte read on a worker-owned socket, write
  and block the owner. Timestamp the first wake **in the callback**, not
  when the owner resumes. Report write-to-wake p50/p99/p99.9 over 1,000
  attempts per arm per round and count one-second timeouts. This measures
  notification, not task recovery or the blocked-worker response proxy.

Run `python3 perf/paired_readiness.py report artifacts` on the downloaded job
folders. For each case and metric take the median of five trial/control
ratios per host. Require four pairs in the indicated direction on each
host and agreement across all three hosts for a repeatable change.
A loss above 3% in overall p99, server CPU, throughput (lower is worse)
**or any help percentile** vetoes adoption. Otherwise require at least 3%
lower CPU or overall p99 in one service workload. A threshold crossing
without agreement is mixed, not a win. Missing, duplicate, invalid or
incomplete pairs or any help timeout invalidate the screen. These cases
and no qualifying gain are inconclusive. A complete repeatable loss takes
precedence over gains or mixed signals elsewhere. No local timing counts.

### Result of the screen

2026-12-31 — [Run 52795358973](https://github.com/mkusaka/ritsu/actions/runs/52795358973)
at `cab97d32`, three machines per architecture, all pairs valid. The verdict
is **inconclusive, mixed** on x86_64 and on aarch64. By the rules above the
feature is not adopted and stays opt-in. That does not refute it: a measurement
whose controls agree can reopen the decision. Ratios of candidate to control,
one for each machine:

| Case and metric | x86_64 | aarch64 |
| --- | --- | --- |
| closed-64-64, CPU | 0.944 0.949 0.913 | 0.992 0.939 1.017 |
| closed-64-64, throughput | 1.060 1.057 1.083 | 1.005 1.067 0.985 |
| fresh, CPU | 0.902 0.923 0.908 | 0.930 0.946 0.948 |
| paced-64, p99 | 1.063 1.064 1.007 | 1.013 0.929 1.087 |
| one-worker-paced, p99 | 1.098 0.966 1.191 | 0.776 0.878 0.763 |
| http-paced, p99 | 1.002 0.987 1.098 | 1.152 1.079 1.074 |

Fresh connections gain CPU on all six machines, but tails under paced load
move both ways. Why does paced HTTP on ARM lose p99 on all three machines?
Answer that before any further trial.

## Mechanical check

Run `python3 scripts/subscription.py`. The check projects both
`Attempt::run` and `Attempt::poll_retry` from the shared
`src/io/readiness.rs` implementation. A pending poll retains the same
ticket across resumption. The trace index
labels attempts, including validated replays, and failure is sampled afterwards.
The loop invariant tracks the expected ticket independently of the
Rust listener variable. The projection replaces checkpoints with
stuttering steps. Four controls lose a registration, substitute a
fresh ticket at the wait, suppress an observed driver error or discard
the listener on a pending poll.

The [event client](../crates/ritsu/proofs/native_subscription.rs) invokes the
default queue's subscribe, refresh, empty check and detach bodies. It
covers a direct head and one peer forcing tail storage. Given one
notification, a poll before detach publishes its callback into the
batch. A poll after detach observes completion even if a new listener
has occupied the head. Each completed wait takes a finite
event history from its retry attempt. Interference may include earlier
selection, callback replacement, cancellation and new peers. When the
ticket survives, a final notification is supplied. Reuse and the stale
repoll are checked after either kind of removal. Cancellation is a safety
case and cannot itself establish an external wake. Successive completed waits and terminal withdrawals share a physical
queue. Linking callbacks to scheduler dispatch remains outside this check.
Actual callback delivery,
checkpoint scheduling, cancellation during suspension and mutex
acquisition remain outside this projection.

## Concurrent event histories

The history client in native_subscription.rs starts from any valid head
and overflow map with enough remaining ticket space. After reserving
one listener it checks every finite serialization of enroll, poll,
cancel, notify-one and notify-all. The selected ticket either remains
active with the latest callback or its first removal captures exactly
that callback. A stale poll after removal cannot affect a new occupant.
The notification batch is drained in minimum-key order. An
inductive visitor proves that the target occurs exactly once if present,
including an entry with no waker. Its order models the inline head then
the ordered map iterator. Actual iterator implementation and callback
invocation remain separate obligations. Mutations losing a batch or
skipping a selected ticket violate the loop invariants.

The event mutex is assumed to serialize these operations. This argument
uses the default event queue. It does not model the optional inline
backend, kernel event delivery, or scheduling after a wake.

### Deferred hand polls

A quota yield before the first syscall or after an interruption schedules
another poll. The previous listener can still belong to an earlier waker.
Refresh it on that path without issuing another syscall. The regression
uses zero and one remaining units and explicitly delivers the edge after
the self-wake. A source check rejects removing the refresh. The separate
`deferred_refresh` client checks that a live ticket yields the new label
on detach and a stale ticket preserves the live map. This does not recall
a wake already detached by a concurrent notifier or prove task fairness.

### Terminal exit ownership

Both projections check the ticket still held on success or either failure
exit. A pending return leaves it in the poll state. A terminal return
invokes the retirement history for that ticket. The owner removes the
latest callback once or observes that notification already detached it.
Peer cancellation cannot remove this ticket. The completed wait case
requires selection or broadcast, with a final edge supplied if needed.
A separate source mutation checks the poll wrapper clears the slot only
after a ready result. Async frame destruction remains a Rust assumption.

### Carrying the registry across retries

Both clients start one registry per operation. Each resolved wait or
terminal withdrawal receives the previous inline head, overflow map and
counter. An unresolved poll keeps its ticket label. Edits are supplied at
resolution. The additional hand-poll projection below carries the physical key through pending returns.

One peer, one listener, one key per edit and a fresh occupant for the
stale-poll check cost at most 2^64 + 2 keys per history. Attempt zero
cannot resolve an older ticket. Charging one history per later attempt
fits in a 128-bit counter even for a maximal 64-bit trace.

### Optional embedded registration

The async projection uses the counter and occupancy from the original
would-block attempt. The shared enrollment body chooses a direct ticket
only when the slot is empty and its generation has room. Both notification
and terminal withdrawal check the resulting direct history. Occupied or
exhausted slots use the carried overflow registry. Hand polling always
uses that registry. The direct counter and any peer slot now survive retries. Each succeeding
registration starts after the previous history and new peer edits.
The synthetic stale probe operates on a snapshot and does not advance
the carried generation. The two queues have separate interference
histories. A single kernel dispatch trace is still an assumption.

### Retained hand-poll registrations

The same loop can also carry a concrete inline head, overflow map, ticket
counter and last observer from registration to each pending return. The
second projection inserts an optional peer before each enrollment or poll.
It checks replacement of the prior observer at the original key, then
visits that observer on broadcast or withdraws it on a terminal return.
An interrupted attempt preserves the slot. The negative control clears
the observer during a pending refresh.

For a completed or terminal hand poll, the same physical head, overflow
map, key and most recent observer enter the arbitrary history loop.
The projection rejects a second registry or a fresh enrollment at the
settlement boundary. One concurrent notifier can own the final observer.
Otherwise the terminal drop withdraws it, or a completed wait receives
a broadcast. The history also checks a stale poll after reuse. The
bounded counter permits a full vector of peer operations plus two
enrollments per trace step, even at the maximum 64-bit trace length.

For a live ticket the hand projection carries any finite sequence
of deferred poll wakers before the next attempt. The concrete refresh
returns the previous observer each time. Neither the ticket nor the
issuance counter changes. A later pending refresh, withdrawal or
broadcast consumes the final replacement. The harness supplies the
yield labels and does not infer the scheduler's remaining budget.
A notification that already removed the ticket is covered separately
by the stale poll case. Callback delivery is still assumed.

The settlement history also admits a budget yield among peer edits.
After selection or batch detachment a stale refresh invalidates the
local key, returns the offered observer and preserves all live entries,
including subsequent registrations. Repeated probes use the original
key. The negative control discards the stale offer. Observer labels
cannot establish that a user callback runs or returns.

### Selection during a deferred poll

After a deferred refresh prefix the hand-poll trace may detach a
broadcast and take one more budget yield. The old observer belongs
to the detached batch. The new offer returns unused and the ticket
becomes invalid. The listener stays in the poll slot across interrupted
calls and further yields. It cannot pend on the next would-block recheck.
A terminal operation drops the inactive listener. The control restores
the old key. Kernel events and scheduler resumption remain assumptions.

## Nested delivery across listener lifetimes

A poll listener can become ready before its captured waker is invoked.
In `nested_notification` the first callback installs a third listener,
repolls its already detached peer, and runs a nested broadcast. The
nested visit finds the third registration. The outer visit retains the
second registration's refreshed label even after its stale poll.
The control substitutes the third key in the outer batch.

The `deferred_observer_reenters` regression uses the descriptor poll
queue and checks completion outside the guarded callback so a caught
panic fails the test. This proof covers a particular interleaving of
the shared event operations. The event mutex, callback execution and
eventual thread service remain assumptions.

The ownership client uses five independent PPtr permissions for the
replaced label, leading callback, rejected offer, nested callback and
remaining outer callback. It consumes each permission at its corresponding
return. These stand for payload ownership. The proof subscribes empty slots and
installs each callback by polling, in the order used by the test.
The production Waker vtable and the equivalence
between ordered selection and BTreeMap::into_values remain trusted here.

### A suspended notification

The threaded regression blocks the leading callback after detachment.
A different thread registers a replacement, drops the old peer, runs
another broadcast, and confirms delivery to the new ticket before
releasing the first thread. Joining confirms that the captured peer
callback still runs once. The proof additionally admits a finite history
of live registrations and edits before the suspended batch resumes.
The control withdraws the replacement with the wrong key. Listener
progress still depends on the leading callback returning.

The [Loom client](../crates/verus-memory/loom/tests/detached_event.rs)
reuses the ticket, listener and inline queue operations. A second
thread detaches a batch while a peer changes its callback, registers
another listener and withdraws the earlier ticket. Each broadcast
must visit its own labels in order. The two batches plus all displaced
or withdrawn labels must be a permutation of the four input labels.
The client treats dispatch as a yield followed by label collection.
Actual callbacks and destructor behavior require the separate Miri tests.

The failure case substitutes a one-way release/acquire flag for the
presence of an error in OnceLock. Two WouldBlock observations bracket
subscription. A terminal writer publishes first and detaches callbacks
under the queue lock. If the second check misses publication, either
refresh finds a detached key or the registered observer must be called.
This models one publisher and one listener. Error identity and OS
delivery are outside the exploration.

The terminal_observer proof connects both production retry_interest
calls to physical enrollment. It distinguishes failure before retry,
between retry and enrollment, during recheck, between recheck and
refresh, and after refresh. In the third case the writer may already
have detached the empty slot. In the last two cases a callback
permission follows the rejected offer or the selected label back to
its unique owner. The control skips the terminal detach before refresh.
The observation cuts assume publication precedes the final broadcast.

### Terminal publication with a live peer

An existing listener already owns a callback when the second listener
subscribes and rechecks. The publisher can detach before or after the
second listener refreshes its ticket. A subsequent cancellation in
the live registry must not take a detached label. The two callback
permissions can check both identities. This assumes no other publisher
and a terminal error observed after detach. Kernel delivery and actual
callback behavior are separate obligations.

### Delayed readiness and reused descriptors

The registry contracts and inline event operations permit a finite
composition now. Carry a prepared readable event across descriptor reuse
and reuse the same numeric listener ticket in a different queue. Check
that neither a late dispatch nor a stale lookup can take a replacement
listener. Test both sides of the second listener's refresh and collect
each registered payload with its original permission. The intended
claim assumes successful OS replacement, unique token issuance and the
reported upgrade outcome. It does not prove kernel delivery or that the
old descriptor is still usable.

The registry delivery proof checked 58 obligations at f42ca090. Redirecting
the stale token to the replacement failed verification. The Linux test
`stale_native_batch_cannot_wake_reregistered_readers` retains both a real
epoll batch and the old interest across removal and re-registration of
the same stream. It checks that the old routes wake neither new reader,
then that the fresh event wakes only the two current callbacks. Run it
with default features and with `inline-readiness`. This exercises one
ordering of the replacement and callback refresh. The OS, Arc upgrades
and other interleavings remain outside that test.

### Sparse detached batches

The executable FIFO selector exposes the minimum ticket. A lower bound
on the remaining tickets therefore suffices to prove that a detached
batch reaches any chosen member, even if prior cancellations left holes.
The proof can record an ordered dispatch log and preserve the suffix.
It assumes progress between selections, returning callbacks and successful
allocation. It cannot establish an OS delivery guarantee.

The [Verus check](https://github.com/mkusaka/ritsu/actions/runs/52078780548)
uses the production minimum selector as an executable specification of
batch order. It proves exact payloads, strictly increasing keys, coverage
through the target and an unchanged suffix. Skipping a dispatch fails
the coverage assertion. The guarded production broadcast uses an optional
head and BTreeMap::into_values in key order. The standard iterator and
callback isolation remain trusted. The sparse epoll regression checks
this iterator on 129 refreshed readers, including head withdrawal, every
third cancellation and a panicking callback. The optional inline edge
has a separate direct slot. This test cancels it before dispatch and
does not claim FIFO across the direct and overflow paths.

The [shared driver regressions](https://github.com/mkusaka/ritsu/actions/runs/52080375191)
run on Linux and macOS. Both keep the readable event batch across removal
and registration of the same stream. The sparse callback test also runs
on both kernels. A write-only or interrupted wait is retried up to the
four-wait test limit. This is a test timeout, not a liveness bound.
