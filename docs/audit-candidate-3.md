# Audit of the candidate 3 core delta

The audited tree is `99869c71`, compared with `b9519326`. **No lost wake, memory-safety
fault, late bound or leak was reproduced in the runtime.** That is a reading of the sources
and of the existing tests, not a proof. The findings below are in the evidence around the
core: proof links and tests that no longer match it. No runtime code changed here.

## Findings

All are Low.

| Finding | Evidence | Cause |
| --- | --- | --- |
| `scripts/core-service-links.py` refuses its source cut (`driver.rs:collect`). | Run locally (exit 1) and in CI run 53328176568. | The timer attendance port (`bf9c9e72`) gave [collect](../crates/ritsu/src/core/driver.rs) a `gated` argument. The script's wrong-order control also still replaces `self.collect(scratch);`, which no longer occurs in `deliver`. The service proof is not linked to this body. |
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

## Schedules checked by reading

| Suspicion | Why it held |
| --- | --- |
| A deferred self alarm is never attended. | [self_wait.rs](../crates/ritsu/src/core/runtime/self_wait.rs): the flag is cleared either inside a wait in the event queue, which rereads the first deadline, or through `cover_first`. A failed park, queued work, a self wake, an ended task and a panic all reach the `transfer` after the poll. |
| A later timer or a new observer relies on a deferred minimum. | A later registration in the same turn and every `renew` call `cover_first` first. |
| The worker drops the `Attend` of a deferred alarm. | The same `cover_first` or event wait takes the duty over. |
| A foreign or forwarded wake inherits the silence. | Deferral needs the data and vtable of the polled task; a miss offers. |
| An event waiter leaves with a future timer and blocks in a waker. | `end_event_wait` records the deadline and `Asleep::deliver` calls a sleeper before any waker. |
| A stale lookout deadline hides an earlier alarm. | `covers` needs an event wait, or a committed timed wait with an equal or earlier deadline, which then follows the next minimum. |
| The cancel shortcut skips a live timer. | The published minimum is not later than any live key of its store; ties take the lock. |
| User code runs under the lookout gate. | The gated collect moves wakers; it neither calls nor drops them. It holds at most 32 timers per store. |
| A seat of the connection limit is released twice or never. | The release lives in the shared registration and runs when its last owner drops; the descriptor is closed first. `into_inner` releases it by design. |

Existing tests run on macOS: the prototype library tests with `replacement-candidate` (120
passed, the two above failed), `lookout`, `lookout_park`, `timers_loom` and
`ritsu --test alarm_coverage`.

## Proof premises

With Verus on arm64 macOS, 19 of these 21 checks passed: ordered-set, shared-driver,
observer-cuts, fair-queue, duty-proof, queue-proof, room-proof, token-proof,
readiness-proof, premise-links, tls-links, children-proof, rights-proof, place-proof,
closing-proof, scopes-proof, http-client-proof, http-server-proof and ws-links.
`future-cuts.py` also passed. `http-links.py` is the finding above.
`retire-join-links.py` was run without the temporal library arguments that
`scripts/temporal.sh` passes, so its result says nothing. A passing link shows that the
selected text still matches, not that the proof covers the self-wait or alarm adapters.

## Not checked

- Linux: timerfd errors and clock steps, epoll, the public port's timing, and fork.
  The prototype's `sys` files did not change since `b9519326`.
- Loom or Shuttle runs that combine self wait with the lookout, and any new model.
- Miri, Kani and the temporal proofs locally. Shuttle and the full workspace tests.
- Shutdown with many parked self waits and more than 64 workers by test. The builder
  rejects the latter by reading.
- Memory orderings beyond the new shortcut and the gate-protected words.
- The parts of the delta outside the core (HTTP, channels, I/O adapters, diagnostics).
