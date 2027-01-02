# Audit of the candidate 3 core delta

The audited tree is `99869c71`, compared with `b9519326`. **One High finding: a due timer can
wait for as long as two blocked callbacks last, with a worker idle.** The other findings are
Low: proof links and tests that no longer match the core. No runtime code changed here.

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

The ignored test `a_blocked_event_waiter_and_lookout_leave_no_timer_unattended` is in
[the public tests](../crates/ritsu/tests/alarm_coverage.rs) and
[the prototype tests](../crates/ritsu-core-proto/tests/lookout.rs). On macOS it failed three
times out of three on the public core and once on the prototype with
`replacement-candidate` (T not fired after 1 s). It passes on the default prototype, where
`lazy-role` is off and the worker calls a sleeper. Run:

```sh
cargo +stable test --locked -p ritsu --test alarm_coverage a_blocked_event -- --ignored
```

Unproved, same cause: with the schedule above and no T, socket events also have no waiter
until a callback returns or a new registration calls one.

## Low findings

| Finding | Evidence | Cause |
| --- | --- | --- |
| `scripts/core-service-links.py` refuses two source cuts (`driver.rs:collect` and `timers.rs:take_due`; the other six match). | Run locally (exit 1) and in CI run 53328176568. | The timer attendance port (`bf9c9e72`) gave [collect](../crates/ritsu/src/core/driver.rs) a `gated` argument. The script's wrong-order control also still replaces `self.collect(scratch);`, which no longer occurs in `deliver`. `take_due` is now a call into the shared `take`. The service proof is not linked to these bodies. |
| `scripts/http-links.py` refuses "the last owner runs the release". | Run locally (exit 1) and in CI. | It looks for `impl Drop for Held` in `ritsu/src/io.rs`. The type is in [readiness.rs](../crates/ritsu/src/core/readiness.rs) now, and its text differs by a semicolon. |
| The Kani root `scripts/checkers/task_pin.rs` does not compile. | CI: `cannot find runtime in moving_core`, `task.rs:477`. Not replayed locally. | [Task::run](../crates/ritsu/src/core/task.rs) now calls `begin_poll`, and the checker root has no such module. |
| `a_called_helper_can_run_local_work_without_searching_the_offer` always fails with `replacement-candidate`. | Native, macOS, also with `--all-features`. Now ignored. | It asserts that the next turn reads no clock. `READ_CLOCK` is 1 in this feature set. |
| `a_due_timer_batch_delays_shared_help_beyond_one_callback_budget` always fails with `replacement-candidate`. | Native, macOS. A disposable edit that blocks only the first callback counted 32 calls on the lookout and 96 on a worker. Now ignored. | Since gated detach takes 32 entries per store, a worker that goes to sleep takes the rest. The fixture blocks that worker too. With the edit, a later assertion fails instead, because the batch no longer runs on one thread. |

The two tests are in [lookout.rs](../crates/ritsu-core-proto/src/runtime/lookout.rs). Each
asserted a limit of the former design, so **the limit "a child waits for the whole due
batch" has no current test**.

## Open, not explained

- CI run 53328176568, `miri-proto`: the `ritsu-core-proto` library tests pass and Miri then
  reports that the main thread ended while other threads ran. The test that leaves the
  thread is not identified.
- The same run also fails memory assertions, operation costs and a `redundant clone` lint
  in `ritsu/tests/spawn.rs`. These are gate failures and were not audited here.
- Unproved, prototype only, `runtime-debug`: if a due timer is detected when an event wait
  ends, `end_event_wait` collects the events first. The second `collect` in `deliver` then
  sees no events, clears `observed_readiness` and records the readiness wakes as timer
  wakes. Only the trace is affected. No test.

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

## Not checked

- Linux: timerfd errors and clock steps, epoll, the public port's timing, and fork.
- `core-park-proof.md`, `core-timers-proof.md` and `task-core.md` line by line against the
  delta. No search hit for the removed `call_held`, `take_half` or `current.held` there.
- Loom or Shuttle runs that combine self wait with the lookout, and any new model.
- Miri, Kani and the temporal proofs locally. Shuttle and the full workspace tests.
- Shutdown with many parked self waits and more than 64 workers by test. The builder
  rejects the latter by reading.
- Memory orderings beyond the new shortcut and the gate-protected words.
- The parts of the delta outside the core (HTTP, channels, I/O adapters, diagnostics).
