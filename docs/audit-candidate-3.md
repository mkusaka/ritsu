# Audit of the candidate 3 core delta

**The High finding is repaired in both cores on this branch.** On the audited tree
`99869c71`, compared with `b9519326`, timers and sockets could wait for two blocked
callbacks despite an idle worker. The schedule below describes the old rule. The
[repair](#repair-and-checks) does not close the separate proof-link and Kani findings.

## High: a timer that nobody attends

A worker in the event queue wakes with a due timer, records the next deadline T with the
lookout and calls the waker. Schedule:

1. Both workers are busy. The lookout takes alarm A0 and blocks in its waker.
2. A1 and T are armed, T later. Both workers go to sleep, one in the event queue, one on
   its bell.
3. A1 expires. In [end_event_wait](../crates/ritsu/src/core/runtime/lookout.rs), `cover_alarm`
   stores T although the lookout has no timed wait, and calls nobody.
4. [Asleep::deliver](../crates/ritsu/src/core/runtime.rs) calls a sleeper only without a
   lookout. The worker blocks in A1's waker.
5. Nobody waits in the queue and no patrol runs. T comes due while the other worker sleeps.

T fires only when A0 or A1 returns, or a later registration happens to call a sleeper. If
both wait for what T wakes, the runtime deadlocks with an idle worker. The [design note](task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base)
says to keep the existing attendance path without a published wait; `cover_alarm` from
`end_event_wait` does not. `Asleep::deliver` relies on the patrol's `attend`, which a
blocked lookout does not run.

Two variants also failed. Replace T with a pending TCP accept and connect **after** A1
blocks. Or leave T armed, park worker zero first and wake its task from another thread
instead of expiring A1. That poll blocks immediately. In the latter case there need not
be even one detached waker when the queue wait returns.

## Attendance invariant

While the shared driver is live, if a worker is idle and a timer or source needs service,
there must be a queue waiter, a published lookout wait covering the first deadline, or a
call to a sleeper in progress. For a socket the timed patrol owes a call, not a read.
Count the short transitions into a wait or through a signalled patrol only until the next
handoff, never through user code. A deferred self wake cannot be used until its own poll
returns. A cached deadline or a callback is not a wait.

| Transition | Who owes service |
| --- | --- |
| Event wait ends | Detach under the gate and give the minimum to the lookout. The worker must recheck attendance **after** dropping the role, before calling wakers. |
| Lookout leaves its wait | Before callbacks publish unavailability and check attendance for **all** uses, including a source without a timer. A regular rescue starts with zero sleepers. Return to the gate and follow the next minimum. |
| Self alarm deferred | Only the exact task in its poll may defer. Renewal or another observer first covers the minimum. |
| Poll returns | Transfer into the queue's fresh scan, otherwise `cover_first`, including a bell wait, failed park, self wake or completion. |
| Park | Publish the sleeping seat before testing use and claiming the role. A new holder scans again. |
| Wake, search or nonblocking look | A token prevents or interrupts sleep. A called worker can find other work; after clearing search or releasing the role, recheck before user code can block it. |
| Remote registration | Sources request attendance. A new timer minimum rearms or interrupts a holder; an outside registrar also requests attendance and enrolls the deadline. |
| Shutdown | Wake all workers, retain service through retirement, stop the lookout under the gate and close drivers. No promise to run a cancelled callback. |

## Repair and checks

Both shared drivers publish one bit while the lookout calls a nonempty batch, whether
from alarm rescue or a regular collection. Set it under the existing gate, order the
store before checking attendance, unlock for delivery and clear it on return. The worker
checks the bit before calling wakers and before entering a poll or retirement after a
search. If set, the existing `attend` checks use, role and search before claiming a
sleeper. Either the lookout sees the released role or the worker sees the callback.
See the [ordering argument and proof boundary](core-park-proof.md#attendance-across-callbacks).

Calling inside `end_event_wait` is too early: the worker still holds the role. Checking
only a remaining timer misses the socket. Checking only detached wakers misses a remote
wake. Sampling the gate only on departure misses a searcher diverted to local work or a
nonblocking look. Unconditional handoff would also call peers on ordinary HTTP waits;
keep the timed patrol and self-wait fast path instead. Never hold the gate across a wake.

On arm64 macOS the three `a_blocked_event` tests each failed at the one-second delivery
assertion in **both** crates with `b911b6e1` runtime code, then passed with both blockers
still held. The [public](../crates/ritsu/tests/alarm_coverage.rs) and
[prototype](../crates/ritsu-core-proto/tests/lookout.rs) tests use two workers; run with
at least two available CPUs. The default prototype also passes. The Shuttle control
finds the old missed call. These are regressions and bounded schedules, not latency bounds.

```sh
cargo +stable test --locked -j4 -p ritsu --lib --test alarm_coverage
cargo +stable test --locked -j4 -p ritsu-core-proto --features replacement-candidate \
  --lib --test lookout --test lookout_park --test call_loom --test timers_loom
cargo +stable test --locked -j4 -p ritsu-core-proto --features replacement-candidate,runtime-debug \
  --lib -- lookout::tests a_second_collect
```

All six failure cases and both rewritten helper tests also passed ten consecutive
runs. A waker can still block later callbacks **already detached in its own batch**;
this check concerns still-armed timers and registered sources.

### Local counts

Arm64 macOS, stable 1.101.0, two workers, shared queues, fresh processes. Build
`cargo +stable build --locked -j4 --release --manifest-path perf/baseline/Cargo.toml
--bin probe --features proto-candidate` on `b911b6e1` and the repair. Use the
[baseline](../perf/baseline.py) workload: `probe ritsu sleep N`, `probe proto sleep N`
and `probe ritsu http N` with `talk(address, REQUEST, N)` from a separate client.
At process exit a temporary library destructor sampled `proc_pidinfo(getpid(),
PROC_PIDTASKINFO, 0, &info, sizeof(info))` and summed `pti_syscalls_unix` and
`pti_syscalls_mach`. Subtract 500 operations from 1,000 and divide by 500. Alternate
arm order over three pairs. No latency inference or Linux `strace` qualification.

| Calls per operation | Before | Repair | Repair median | Ceiling |
| --- | --- | --- | ---: | ---: |
| Public serial 1 ms | 1.118, 1.130, 1.118 | 1.132, 1.118, 1.144 | 1.132 | 2.7 |
| Prototype serial 1 ms | 1.092, 1.134, 1.120 | 1.192, 1.108, 1.154 | 1.154 | 2.7 |
| Public HTTP/1.1 | 5.208, 5.276, 5.250 | 5.324, 5.336, 5.334 | 5.334 | 6.8 |

Release IR in both crates: **one load, zero added RMWs** per false check. The byte
load branches around `attend` in `Driver::deliver` and `run_worker`. Inspect with
`python3 scripts/ir-debug.py -p ritsu --view ir crates/ritsu/src/core/driver.rs:304-318`
and `-p ritsu-core-proto --features replacement-candidate` at `src/driver.rs:350-363`
under that crate. The lookout uses stores and a fence, not an exchange. A nonempty
callback batch is treated as potentially blocking from entry, not timed; when backup
is needed, the existing claim and ring still cost RMWs. This is a path inspection,
not a dynamic atomic count.

## Attendance review of `475e3e17`

**The repair holds for both shared drivers** in every schedule tested. No breaking schedule
was found. Native tests and deletion mutants cover part of it; the rest is argument, not proof,
and two points below stay unproved.

| Attack | Result |
| --- | --- |
| Queue waiter blocks second | Tested: timer, socket, remote wake. All three fail with the public `b911b6e1` runtime files, and in the prototype with the three worker checks deleted. |
| Lookout blocks second | Holds. New [public test](../crates/ritsu/tests/alarm_coverage.rs) `a_lookout_that_blocks_second_hands_off_the_timer`: 15/15 runs pass; 14/15 fail without the `attend` in `lookout_calling`. Ignored because timing picks the order. |
| Weaker orderings | Read: the role and search words and the flag load are `SeqCst`; the store is `Release` followed by a `SeqCst` fence. That gives the order the argument needs, on paper. |
| Flag raised late, cleared early, or stuck by a panic | Read: set under the gate before unlock, then `attend`; only the lookout thread writes it and clears it after the batch returns; [task::deliver](../crates/ritsu/src/core/task/requests.rs) contains each waker's unwind. |
| The called sleeper blocks too, pinned work | Read: delivery, a poll and retirement each follow a check. A bell-woken searcher that finds nothing clears the claim as it goes back to sleep and claims the free role itself. |
| One worker, more workers than bells | Read: with one worker there is no idle peer. `Driver::new` makes one bell per worker, and `call` picks only published sleepers. Only the shared driver gets a lookout, so the drivers with no bells never set the bit. |
| Earlier clock, deferred self alarm | Read: enrollment attends itself or notifies the live lookout; the deferred alarm is transferred after its poll. |
| Prototype and public core | Same repair. The extra prototype lines are the split-queue `sweep` check (Linux `few-cpus`, not compiled here), the `runtime-debug` label and tests. The opt-in owned queues still call wakers without the bit; each has one possible waiter, so this handoff rule does not apply to them. |
| Planted fault in the Shuttle model | It removes the worker check only, and strands the alarm in each order. With the event waiter first, the lookout keeps its call, as the old rule did for a pending alarm. With the lookout first, its call is not modeled, so the model does not test it. |
| Rewritten batch tests | An unbounded `GATE_BATCH` fails the first; never releasing the search claim before a poll fails the second. Removing the offer before a poll fails neither. |

Low, what the checks do not pin:

- `scripts/duty-proof.py` reads the **prototype** adapter. Its source check still passes
  with any public recheck removed, or with the old public lookout. [core-park-proof.md](core-park-proof.md#attendance-across-callbacks)
  does not say that the public call sites are unpinned.
- Deleting only the check before a poll, only the one before retirement, or the fence fails
  no test run here, in either core. With the delivery check also removed, the remote-wake test
  needs them. No test forces the window where a search claim suppresses the lookout's call.
- The late-lookout test exists for the public core only. Deleting the `attend` in the
  prototype's `lookout_calling` fails no prototype test.
- The Loom model passes without its fence: it tests the gate order only. The Shuttle
  model's call always succeeds, so a search claim or an empty sleeper set is not modeled.
  Its planted old rule does strand the alarm in each of the two orders separately.

Unproved:

- The ended-task drop in the worker loop runs before the check before a poll, and a
  nonblocking look can release the role before it with no delivery check. By reading, a
  movable yielded task has already passed the block that takes `ended`, unless another task
  ends inside its poll. That this cannot happen, or that the drop runs no user code, is not shown.
- Shutdown. `retire` checks once, then runs destructors and polls. Whether a peer can still
  be owed service then was not examined.

Not checked: Linux, Miri, the Verus roots for this commit, `premise-links.py`, and weak
memory on the ungated recheck beyond the written argument.

### Guard follow-up

The late-lookout fixture now runs on both shared adapters. It retries the
wrong callback order but never retries missing delivery after it has
observed the intended order. The owned-queue control is not a test of
this shared protocol. A prototype native run still passed with the late
lookout call removed, so the isolated control is in the model rather than
a claim that the timed fixture distinguishes that mutant. [The source link and model cuts](core-park-proof.md#attendance-across-callbacks)
now cover both public and prototype rechecks, the ungated fence, and calls
refused by an incumbent or by an empty sleeper set. Removing the poll
or retirement recheck, or either side of the delivery handoff in its
required order, strands a sleeper in the bounded model.

The retired-scope test keeps a forgotten borrowed observer, so the
worker's registry drop runs its destructor while the lookout is blocked.
The timer still fires. It does not force the intervening nonblocking-look
race. Another native test holds both callbacks through shutdown entry
and observes completion after releasing them. Neither test proves all
shutdown schedules or arbitrary destructor termination.

## Low findings

| Finding | Evidence | Cause |
| --- | --- | --- |
| `scripts/core-service-links.py` refuses two source cuts (`driver.rs:collect` and `timers.rs:take_due`; the other six match). | Run locally (exit 1) and in CI run 53328176568. | The timer attendance port (`bf9c9e72`) gave [collect](../crates/ritsu/src/core/driver.rs) a `gated` argument. The script's wrong-order control also still replaces `self.collect(scratch);`, which no longer occurs in `deliver`. `take_due` is now a call into the shared `take`. The service proof is not linked to these bodies. |
| `scripts/http-links.py` refuses "the last owner runs the release". | Run locally (exit 1) and in CI. | It looks for `impl Drop for Held` in `ritsu/src/io.rs`. The type is in [readiness.rs](../crates/ritsu/src/core/readiness.rs) now, and its text differs by a semicolon. |
| The Kani root `scripts/checkers/task_pin.rs` does not compile. | CI: `cannot find runtime in moving_core`, `task.rs:477`. Not replayed locally. | [Task::run](../crates/ritsu/src/core/task.rs) now calls `begin_poll`, and the checker root has no such module. |

The two stale [lookout tests](../crates/ritsu-core-proto/src/runtime/lookout.rs) now run.
With `READ_CLOCK = 1` a first observation need not confirm a stall. Hold the first claim
across the singleton offer, give that helper pinned work and require the second helper
to run the child. With 128 tied alarms in one store, block only the first lookout call.
The worker drains 96 and parks; the child must finish **before** that first call returns.
Then check the other 31 lookout calls. This tests the 32-per-store gate limit and the
offer, not a time bound on the worker's ungated suffix.

The prototype's `runtime-debug` label was also stale: the second collection lost the
readiness observation and counted timers in the readiness prefix. Keep `returned_events`
and set the prefix only when draining events. `a_second_collect_preserves_only_the_readiness_prefix`
checks one reader followed by one timer.

## Open, not explained

- CI run 53328176568, `miri-proto`: the `ritsu-core-proto` library tests pass and Miri then
  reports that the main thread ended while other threads ran. The test that leaves the
  thread is not identified.
- The same run also fails memory assertions, operation costs and a `redundant clone` lint
  in `ritsu/tests/spawn.rs`. These are gate failures and were not audited here.

## Suspicions read only, unproved

The task's bar for "held" is a test or a complete proof. None of these rows meets it. Each
gives the reason no breaking schedule was found.

| Suspicion | Reading |
| --- | --- |
| A deferred self alarm is never attended. | [self_wait.rs](../crates/ritsu/src/core/runtime/self_wait.rs): the flag is cleared either inside a wait in the event queue, which rereads the first deadline, or through `cover_first`. A failed park, queued work, a self wake, an ended task and a panic all reach the `transfer` after the poll. |
| A later timer or a new observer relies on a deferred minimum. | A later registration in the same turn and every `renew` call `cover_first` first. |
| The worker drops the `Attend` of a deferred alarm. | The same `cover_first` or event wait takes the duty over. |
| A foreign or forwarded wake inherits the silence. | Deferral needs the data and vtable of the polled task; a miss offers. |
| A stale lookout deadline hides an earlier alarm. | `covers` needs an event wait, or a committed timed wait with an equal or earlier deadline, which then follows the next minimum. |
| The cancel shortcut skips a live timer. | The published minimum is not later than any live key of its store; ties take the lock. |
| User code runs under the lookout gate. | The gated collect moves wakers; it neither calls nor drops them. It holds at most 32 timers per store. |
| A seat of the connection limit is released twice or never. | The release lives in the shared registration and runs when its last owner drops; the descriptor is closed first. `into_inner` releases it by design. |
| The local driver's early return leaves `event_waiting` set. | Only the worker driver gets `with_alarm_lookout`. |

Unsafe code and orderings: the moved `sys` files add one non-test `unsafe` call, `kevent` in
`sys/kqueue.rs`, identical to the prototype's. Beyond features only the prototype has,
the two `sys` trees differ in module paths and a Miri condition on `EventFlags::PRI`; the
timerfd arm is identical. `defer_alarm` reads `queued` and `pinned` with `Relaxed`; a stale
zero defers, and the sleep's locked queue check or `transfer` follows.

`scripts/audit-tests.py` and its test pass. Existing tests run on macOS: the prototype library
tests with `replacement-candidate` (120 passed, the two above failed), `lookout`, `lookout_park`, `timers_loom` and
`ritsu --test alarm_coverage`.

## Proof premises

With Verus on arm64 macOS, 19 of these 21 checks passed: ordered-set, shared-driver,
observer-cuts, fair-queue, duty-proof, queue-proof, room-proof, token-proof,
readiness-proof, premise-links, tls-links, children-proof, rights-proof, place-proof,
closing-proof, scopes-proof, http-client-proof, http-server-proof and ws-links.
`future-cuts.py` also passed. `http-links.py` and `core-service-links.py` are findings above.
`retire-join-links.py` was run without the temporal library arguments that
`scripts/temporal.sh` passes, so its result says nothing. A passing link shows that the
selected text still matches, not that the proof covers the self-wait or alarm adapters.

## Not checked in the original audit

- Linux: timerfd errors and clock steps, epoll, the public port's timing, and fork.
- `core-park-proof.md`, `core-timers-proof.md` and `task-core.md` line by line against the
  delta. No search hit for the removed `call_held`, `take_half` or `current.held` there.
- Loom or Shuttle runs that combine self wait with the lookout, and any new model.
- Miri, Kani and the temporal proofs locally. Shuttle and the full workspace tests.
- Shutdown with many parked self waits and more than 64 workers by test. The builder
  rejects the latter by reading.
- Memory orderings beyond the new shortcut and the gate-protected words.
- The parts of the delta outside the core (HTTP, channels, I/O adapters, diagnostics).
