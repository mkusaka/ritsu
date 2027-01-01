# Wakes that are skipped because another place looks sufficient

A thread may decide not to wake a waiter because of a value it has read elsewhere. If that
value changes before the waiter looks, nobody is left responsible. This page lists the places of
the new core that decide so, and what covers each pair. It is a review of the source, not a
proof. The proofs and models it names have the limits stated in their own pages.

Whether an armed deadline covers an earlier or later timer in another store is not part of it.
See the [timer proof](core-timers-proof.md).

## Defects found

| Decision | Sampled | What changed afterwards | Effect | Repair and test |
| --- | --- | --- | --- | --- |
| `Runtime::finish` stopped the lookout at the limit and left the driver open | The list of workers that had not ended | Nothing: such a worker can still wait for a timer or a socket inside of its poll | The worker never ended, its tasks were never destroyed and their handles waited forever | The driver is closed as well. The timer goes on in the process queue and the socket reports the end. `a_worker_left_by_a_shutdown_still_gets_its_timer`, `a_socket_of_a_worker_left_by_a_shutdown_reports_the_end` |
| `Sleep` and scope alarms trusted the driver to fire | The driver of the runtime, taken before its end | The close wakes all timers once. Later ones are not fired | An outside `sleep` waited forever | The mark is read after the registration, and the process queue takes over. `a_time_comes_although_the_runtime_has_ended`, `a_timer_added_during_the_close_is_taken_or_sees_the_mark` |
| `Limit::end` set no new alarm after the end of the runtime | The mark of the driver | Nothing: somebody outside can wait in `Scope::over` | That wait never ended | It always sets the alarm. Same test |
| `Limit::set_alarm` replaced what it found | The place of the alarm was assumed empty | The first alarm rang and was followed by the next one before the constructor wrote it down | The alarm that counted was taken back | The constructor only fills an empty place. `the_first_alarm_does_not_replace_the_one_that_followed_it` replays the order |

The first three were reproduced with threads. The fourth was found by reading: 1,500 rounds of a
stress test did not hit it, and the test replays its order in one thread. The Loom test uses the
production timer store, but writes the mark as `Driver::close` does instead of calling it.

The present core has neither of the first two: its reactor thread belongs to the process and also
serves a stuck worker. A worker left by `shutdown_timeout` got its timer with both I/O drivers, and
`driver_timers` covers a timer whose worker is gone.

## Decisions that hold

"Bounded" means that the watcher, which looks every millisecond, is the one responsible.

| Decision | Sampled | Who may change it | Who is responsible then | Cover |
| --- | --- | --- | --- | --- |
| `Duty::tell` rings nobody | The `asleep` bit of the worker | The worker, on its way to sleep | The worker, which looks at its queue after it sets the bit | `watch.rs` claim 3, `token.rs`, `runtime_loom` |
| A token that is set is not rung again | The token of the seat | The worker, which takes it | Whoever set it first still has to ring | `watch.rs` claim 5, `call_loom` |
| No call for spare work if nobody sleeps | The count of sleepers | A worker that goes to sleep | That worker reads the offers after its bit is set | `watch.rs` claims 2 and 6, `offer_shuttle` |
| No call for spare work if somebody searches | The count of searchers | The searcher, which finds other work | The watcher | Bounded, see below |
| A worker counts as searching after it was chosen | The bit of a sleeper | The sleeper wakes for another reason | The caller takes the mark back | `watch.rs` claim 4, `call_loom` |
| Nobody is asked to wait for events | The role, and whether anything needs it | The holder, which finds work and leaves | The next worker that parks takes the role | `watch.rs` claims 1 and 2. Bounded if all others are busy |
| A worker sleeps without a limit | That another one watches | The watcher, which gets work | It passes the watch on before it goes | `watch.rs` claim 1 |
| A lone woken task is not offered | The length of the queue | The running task, whose turn is long | The watcher | Bounded, `a_task_queued_during_a_long_turn_is_rescued` |
| Steals and placements leave the rest where it is | Relaxed lengths and loads of queues | Every worker | The owner of the queue, then the watcher | Bounded, `runtime_shuttle` |
| The lookout rests | That a worker sleeps, and the turns | A worker that departs or blocks | The first to depart signals under the gate | `proofs/lookout_park.rs`, `tests/lookout_park.rs`, `tests/lookout.rs` |
| A returned unit tells nobody | The stop bit of the stock | A waiter that joins the line | The waiter, which stops the stock and looks again | `room_check`, `room_loom`. The unbounded proof is [open](core-park-proof.md#why-the-stock-proof-is-still-open) |
| A task that ends tells no shutdown | The bell of the end, and the count of exits | A caller that starts to wait | The caller, which reads the state under the lock of the bell | `proofs/closing.rs`, `closing_check`, `shutdown_shuttle` |
| A scope refuses or stops nobody else | The state of its term | A task that enters | One lock covers entering and the end | `proofs/term.rs`, `term_check`, `scope_time` |
| An event wakes no task | The waiting mark of the source | A task that starts to wait | The task, which sees the count of edges | `proofs/readiness.rs`, `readiness_check` |
| A closed driver wakes no source | The mark of the driver | A source that is added | The add, which reads the mark under the lock | `runtime_shuttle` |
| A local wake rings no bell | That the caller is the owner thread | Only this thread | It reads the ready queue under its lock before it parks | `local_park` |
| A second wake of a task schedules nothing | The state of the task | The poll that runs | The poll, which queues the task again | `proofs/task_state.rs`, `task_loom` |

Not reviewed: `process.rs`, `signal.rs`, `datagram.rs`, the primitives of `ritsu` that the new core
shares, and the behavior of the kernel.

## Open: the muted call for spare work

Two long turns offer work at the same time. The second calls nobody, because the worker called for
the first still searches. That worker finds work, stops searching and calls nobody either. Claim 6
permits this: whoever offers has "found that one searches already".

`an_offer_during_a_search_is_not_forgotten` has two such turns that wait for each other's children.
With the watcher every schedule it tries ends. The control without either periodic rescue path gets
stuck on its first seed, with work in the queues of two blocked workers and one worker asleep. The
shared candidate has `watched=false` but still has an adaptive lookout. Its second offer can wait
for a later mixed sample. A call when
a searcher finds work and other offers remain would close that gap for the price of a wake.
The opt-in trial at `2b4d9fb1` does that before the searcher polls. In a
single-thread replay of paired offers it added half a wake and one queue lock
per reply; when the offer was stale it also added a futile search. No native
latency or CPU result is available. Keep the watcher and the default; compare
the slower of the two child starts, not just the first offer.

The [shared claim check](progress.md#2027-01-01--lookout-batch-and-claim-closure)
connects confirmation to the seat token, using [iRC11 `core_token::coalesced`](../crates/verus-memory/irc11/core_token.rs).
It does not prove a durable search right. The real search mark can be
cleared on local work or retirement while the victim's offer remains.
Two concurrent callers can also select distinct sleepers for the same
queue; the single-ring guarantee concerns one park token, not one offer.

## Repeat

```sh
cargo +stable test --locked -p ritsu-core-proto --test lookout --test shutdown --test timers_loom
cargo +stable test --locked -p ritsu-core-proto --lib the_first_alarm
cargo +stable test --locked -p ritsu-core-proto --test runtime_shuttle an_offer_during_a_search
```
