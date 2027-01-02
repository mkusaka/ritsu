# Production proof gap review

The [coverage ledger](proof-gaps.txt) records links, not the strength of a theorem. Here are the remaining rows, in risk order. Start with lost wakes, incorrect results and lifetime boundaries that survive the core replacement; do not spend proof work on the disappearing scheduler. A non-production row is not a claim about a live path.

## 1. New core and protocol correctness

| Ledger key | Why it stays |
| --- | --- |
| `direct  crates/ritsu-core-proto/src/closing.rs destroy` | User destructors can reenter or unwind; the retirement count has to cover those exits. |
| `direct  crates/ritsu-core-proto/src/driver.rs close` | Connection between reactor close, detached waiters and external callback delivery is open. |
| `no-proof  crates/ritsu-core-proto/src/marks.rs` | The key SC word transitions are checked separately; the complete native adapter, diagnostics, and initialization are not one checked client. |
| `direct  crates/ritsu-core-proto/src/room.rs change` | Stronger field arithmetic does not establish weak-memory publication or liveness of a contended CAS loop. |
| `direct  crates/ritsu-core-proto/src/room.rs go_on` | Restarting every part must correspond to the same guarded queue-empty epoch. |
| `direct  crates/ritsu-core-proto/src/room.rs look` | A zero-bit RMW needs a native visibility argument, especially across multiple words. |
| `direct  crates/ritsu-core-proto/src/room.rs settle` | Cached and centrally returned units must be handed to the same guarded FIFO state, including close and callback failure. |
| `direct  crates/ritsu-core-proto/src/room.rs try_take` | A successful or empty multi-part scan needs one valid linearization cut, not just the checked final debit. |
| `direct  crates/ritsu-core-proto/src/runtime.rs distribute` | A failed placement must carry the same task to the next worker or exactly one cleanup. |
| `direct  crates/ritsu-core-proto/src/runtime.rs drop` | `Locked::drop` publishes two relaxed queue hints. Retirement and polling may use stale hints; neither is authority to claim or destroy a task. |
| `direct  crates/ritsu-core-proto/src/runtime.rs nearest_for` | Choosing a driver across owner context and fallback needs a driver lifetime and identity argument. |
| `direct  crates/ritsu-core-proto/src/runtime.rs registration` | The owned layout chooses a socket shard by a separate cursor and returns an owner slot only if it refers to that shard. Native migration and the one-CPU foreign-shard reader exercise delivery, not a lifetime or refinement proof for every move. |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs announce` | Native announcement, withdrawal and SC fence are not a Verus atomic wrapper. |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs reserve` | Peer CAS must exclude competitors and pair with the owner fence before access. |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs finish` | The release must follow the last use, including on unwind; a forgotten visit may block progress. |
| `model-only  crates/verus-memory/irc11/core_queue.rs` | The [view proof](core-park-proof.md#queue-ownership) assumes matching histories and the SC fence projection, not a derivation from generated code. |
| `no-source  crates/ritsu-core-proto/proofs/poll_waker.rs` | The [count invariant](tokio-burst-gap.md#poll-reference) does not prove the standard vtable implementation, the pointer copy or Rust aliasing. |
| `no-source  crates/ritsu-core-proto/proofs/split_wait.rs` | The two abstract lemmas assume a private outer bell and observable inner readiness with events left. `split_wait` interleavings and the Linux bell/reader tests exercise the boundary; they do not prove the kernel or its scheduling. |
| `direct  crates/ritsu-core-proto/src/runtime.rs next_home` | Index arithmetic alone would not prove that concurrent selections yield valid live homes. |
| `direct  crates/ritsu-core-proto/src/source.rs expose` | The socket reference needs an operation/owner lifetime proof across driver migration. |
| `direct  crates/ritsu-core-proto/src/sys/kqueue.rs delete` | Native filter retirement, stale events and descriptor reuse still depend on kernel behavior and checked call sites. |
| `direct  crates/ritsu-core-proto/src/task.rs join` | The direct row is `Ended::join`, which removes the stored result under a mutex. The running `Task::join` separately needs the concrete result/waker ownership link. |
| `direct  crates/ritsu-core-proto/src/term.rs end` | The detached observer set needs end-to-end close-and-wake ownership, not only the checked lock decisions. |
| `direct  crates/ritsu-core-proto/src/term.rs portion` | A bounded ordered scan needs exact cursor, clone identity and coverage under concurrent insertion/removal. |
| `direct  crates/ritsu-core-proto/src/timers.rs write` | The alarm representation needs publication and reader/writer history across the actual atomic stores. |
| `no-proof  crates/ritsu-core-proto/src/timers.rs` | The full timer adapter still relies on external time, registration and delivery even with checked deadline decisions. |
| `no-proof  crates/ritsu-core-proto/src/sys/alarm.rs` | It still relies on the platform alarm being armed and delivered for the correct deadline. |
| `direct  crates/ritsu-tls/src/stream.rs poll_input` | Need to link the actual transport, cancellation, and TLS input/output bounce to the checked plaintext decisions. |
| `direct  crates/ritsu-tls/src/stream/poll.rs take` | The buffered plaintext/error path still needs exact destination bytes and deferred error ordering at the wrapper. |
| `direct  crates/ritsu-tls/src/stream/wakers.rs wake` | Detach and routing have checked pieces, not the production lock-to-callback history. |
| `no-proof  crates/ritsu-tls/src/stream/wakers.rs` | Need identity and reentrancy coverage of the actual fanout adapter, including last callback disposal. |
| `no-proof  crates/ritsu-tls/src/stream/loan.rs` | The locked decisions are proved, but the real side/lock selection, destructor order, panic and wake delivery are not. |
| `direct  crates/ritsu-http/src/handlers.rs insert` | The listener's handler book refuses entry after its seal under one mutex. That no handler starts after the forced cut, and that an empty book means none is alive, is covered by [tests](../crates/ritsu-compat/tests/common/request_supervision.rs), not proved. |
| `direct  crates/ritsu-http/src/handlers.rs remove` | The one waiting supervisor is woken when the last entry goes; the wake is not proved. |
| `direct  crates/ritsu-http/src/handlers.rs drop` | Removal must follow the handler future's destruction: drop order in the HTTP/2 task, and for HTTP/1.1 a value inside the boxed handler or the connection's entry after its future. A proof needs those orders. |
| `direct  crates/ritsu-http/src/handlers.rs failed` | A relaxed diagnostic count, read after the connections were joined; one left behind at the deadline can be missed. |
| `direct  crates/ritsu-http/src/handlers.rs panicked` | A relaxed diagnostic count with the same limit for a late straggler. |
| `direct  crates/ritsu-http/src/transport.rs wake` | The flag settles no race: an interrupted read wakes on the polling thread before it returns, and a wake from elsewhere costs one more poll or a refused connection. Tests cover it. A proof needs the read contract to tell a wait from an interruption. |
| `direct  crates/ritsu-http/src/pool_open.rs decrement` | A relaxed debit requires a live reservation and exactly one RAII retirement. |
| `direct  crates/ritsu-http/src/pool_open.rs increment` | A relaxed credit needs unique accounting and a representation bound under concurrent acquisition. |
| `no-proof  crates/ritsu-http/src/pool_open.rs` | Neither checked scalar arithmetic nor another pool model would discharge the actual atomic/RAII boundary. |
| `no-production  crates/ritsu-http/src/h2/charges.rs` | Experimental driver accounting is not linked as a normal shipped path by the inventory. |
| `no-proof  crates/ritsu-http/src/h2/charges.rs` | Real leases must be matched to connection/stream charge, cancellation and output retirement. |
| `no-production  crates/ritsu-http/src/h2/credit.rs` | Checked flow-control cuts are not proof of the normal shipped driver integration. |
| `no-production  crates/ritsu-http/src/h2/ledger.rs` | The credit ledger has no normal production link reported; do not infer connection-level application. |
| `no-production  crates/ritsu-http/src/h2/locked.rs` | The experimental lock adapter is not a shipped end-to-end HTTP/2 path. |
| `no-production  crates/ritsu-http/src/h2/mod.rs` | The experimental HTTP/2 server driver is not part of the default server. |
| `no-proof  crates/ritsu-http/src/h2/mod.rs` | The driver still has to compose parsing, stream state, flow credit and actual callback/output service. |
| `no-production  crates/ritsu-http/src/h2/output.rs` | The inventory does not link the driver output step to default responses. |
| `no-production  crates/ritsu-http/src/h2/request_pages.rs` | Buffer page ownership evidence has not been connected to the shipped receive path. |
| `no-production  crates/ritsu-http/src/h2/routes.rs` | Experimental stream routing does not yet establish user-visible isolation for the shipped server. |
| `no-production  crates/ritsu-http/src/h2/settlement.rs` | The default server does not discharge credits through this experimental driver. |
| `no-production  crates/ritsu-http/src/h2/slot.rs` | Checked experimental stream-slot operations are not evidence of the shipped dispatch path. |
| `direct  crates/ritsu/src/process.rs launch` | Spawn, reaping, capability lifetime and cleanup depend on OS contracts not supplied by the signalling proof. |
| `direct  crates/ritsu/src/supervisor.rs submit` | Need exact rejected-work and observer ownership on submit, including close races. |
| `direct  crates/ritsu/src/timed/condvar.rs wait_timeout` | The concrete timed wait needs deadline, cancellation and notification accounting under spurious returns. |
| `no-proof  crates/ritsu/src/timed/condvar.rs` | A condition-variable model is not a checked link to the native timed wait adapter. |
| `direct  crates/ritsu/src/uring/wake.rs arm` | Need to bind the armed wake to that submission and the actual ring wake source. |
| `direct  crates/ritsu/src/uring/wake.rs take` | Clearing a wake must not consume a concurrent rearm or a different operation's notification. |
| `no-proof  crates/ritsu/src/uring/wake.rs` | Native completion, registration identity and the real atomic history remain outside the existing cuts. |
| `no-proof  crates/ritsu/src/future/shared.rs` | Need result publication and bounded wake/cancellation history for arbitrary observers and callbacks. |

### Running checks for the first class

The [moving-core proofs](core-delivery.md) now cover the phase raise, last-exit decision, pinned count and retirement toll. Their four former direct rows are retained below as test references. For the other rows, running checks alone do not remove a gap from `proof-gaps.txt`.
The checked cut is listed alongside the remaining obligation above. `stable`
means `Checks / Suites / stable` (`scripts/check.sh stable` runs workspace
nextest); `library-proofs` is the production-source and controlled Verus gate.
The [adapter controls](../scripts/gapclose-control.py) also pin the relevant
production operations. A renamed call, replaced ordering, skipped handoff or
callback moved across a lock requires review rather than silent loss of coverage.

| Ledger key | Named running check and control |
| --- | --- |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs announce` | **genmc** `reserve`: dropping the owner fence admits overlapping front access. |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs reserve` | **stable** `a_half_steal_and_owner_pop_serialize` checks FIFO and the only two serial results with Loom cell tracking. |
| `direct  crates/ritsu-core-proto/src/runtime/queue/reserve.rs finish` | **stable**, **miri-proto** `local_visits_exclude_foreign_keys_reentry_and_peers` checks the visitor handoff. **library-proofs** pins all four atomic bodies. |
| `model-only  crates/verus-memory/irc11/core_queue.rs` | **weak-even** rejects deleting one fence-order implication. |
| `no-source  crates/ritsu-core-proto/proofs/poll_waker.rs` | **library-proofs** rejects two count mutations. **miri-proto** `only_clones_charge_the_task_even_across_unwind` and **stable** `an_escaping_poll_clone_survives_abort_and_the_last_handle` exercise the adapter. |
| `direct  crates/ritsu-core-proto/src/closing.rs destroy` | **stable** `closing_links::unwinding_a_nested_destructor_restores_the_outer_registration`: nested panicking destructor, then check both the outer registration and its final removal. Also **miri-proto** on the same test source. |
| `direct  crates/ritsu-core-proto/src/closing.rs leave` | **stable / Loom** `closing_links::exactly_the_last_worker_runs_the_callback_before_being_counted`: either worker can leave first; an early/duplicate callback, callback under the lock, or early reporting fails. Two valid unique exits only. |
| `direct  crates/ritsu-core-proto/src/closing.rs raise` | **stable / Loom** `closing_links::concurrent_raises_keep_the_highest_phase`: racing terminal publication and a lower raise, checking the intermediate read and the joined result. A plain store fails; no liveness claim about relaxed `seems_open`. |
| `direct  crates/ritsu-core-proto/src/driver.rs close` | **stable** `a_closed_driver_leaves_no_waker_in_a_source` (both directions, both waiter adapters), `removal_during_delivery` (close overlapping a detached edge), and `a_runtime_stops_with_timers_pending`. Counts and `Arc` ownership catch skipped detach/delivery; the native syscall stays assumed. |
| `no-proof  crates/ritsu-core-proto/src/marks.rs` | **stable / Loom** `call_loom::a_claim_and_an_independent_notice_ring_once_if_parked` and `a_worker_that_sleeps_does_not_count_as_searching`; **library-proofs** `scheduler_marks.rs` plus wrong-worker, role-steal and count controls. Initialization and adapter sequencing still need a general history. |
| `direct  crates/ritsu-core-proto/src/room.rs change` | **stable / Loom** `room_loom::refill_stop_and_cancel_leave_a_fitting_head_awake`; **library-proofs** `stock_credit.rs` and its stale-CAS and stop-bit controls. The loop source cut requires retry from the actual failed CAS word. Progress under unbounded contention is not checked. |
| `direct  crates/ritsu-core-proto/src/room.rs go_on` | **stable / Loom** `room_loom::refill_stop_and_cancel_leave_a_fitting_head_awake` and `close_tells_the_whole_line_during_refund_and_cancellation`: cache is usable once the line drains and not after close. The source control requires both the prior stop and the current open epoch under the guard. |
| `direct  crates/ritsu-core-proto/src/room.rs look` | **stable / Loom** `room_loom::sampling_a_moving_unit_at_maximum_capacity` and `a_unit_that_moves_while_somebody_looks_is_found`; **library-proofs** pins `fetch_or(0, AcqRel)` rather than a plain load. Bounded stock motion is not a proof of the visibility history of arbitrary scans. |
| `direct  crates/ritsu-core-proto/src/room.rs settle` | **stable / Loom** `room_loom::retry_failed_delivery_races_claim` and `close_tells_the_whole_line_during_refund_and_cancellation`: compare exact successor wake counts, reservation and refund; assert before any rescue poll. The production settle-to-FIFO source cut is gated. |
| `direct  crates/ritsu-core-proto/src/room.rs try_take` | **stable / Loom** `room_loom::a_unit_that_moves_while_somebody_looks_is_found` and `retry_return_drop_and_immediate_submission_cannot_steal`: three stock moves plus a no-bypass check. The complete all-part scan relies on the return stamps not making a full cycle between observations. |
| `direct  crates/ritsu-core-proto/src/runtime.rs distribute` | **stable** `distribution_visits_each_worker_at_cursor_wrap` rejects the prior scan for three workers; `a_shutdown_waits_for_the_thread_that_destroys_the_last_task` exercises the all-workers-closed exit. The source control requires carrying each refused `Runnable` to the next worker or passing it once to `Exits::destroy`. |
| `runtime.rs list_pinned` (source-linked) | **stable** `listed_through_destruction` checks registration and count *inside* both cancelled and normal destructors, and verifies that retirement becomes visible after them. `shutdown::local_tasks_are_waited_for` also runs in **miri-proto**. |
| `runtime.rs retire` (source-linked) | **stable** `listed_through_destruction`, `immediate_refusal_does_not_allow_another_poll` and `shutdown::a_destructor_and_join_waker_can_reenter_and_panic_during_shutdown`; **library-proofs** `queue-proof.py` rejects losing the local retirement candidate. The native check does not compose arbitrary queue/driver histories. |
| `direct  crates/ritsu-core-proto/src/runtime.rs drop` | **stable** `unlocking_a_queue_publishes_its_updated_hints` checks both real `Locked::drop` stores after enqueue and dequeue, and **library-proofs** pins the two stores under the guard. Separately, `a_drop_does_not_wait_for_a_thread_outside` exercises `Runtime::drop` and late destruction, not the relaxed visibility of the hints. |
| `direct  crates/ritsu-core-proto/src/runtime.rs nearest_for` | **stable** `nearest_owns_the_right_driver_in_nested_and_foreign_contexts`: exact driver identity on a worker and inside two outside contexts, no runtime outside them, an owned driver surviving runtime drop. |
| `direct  crates/ritsu-core-proto/src/runtime.rs next_home` | **stable** `concurrent_home_selection_returns_a_home_of_the_same_runtime`: competing callers across cursor wrap check the real home index and runtime identity. A home can be selected more than once; this is not a freshness or fairness guarantee. |
| `direct  crates/ritsu-core-proto/src/source.rs expose` | **stable** `exposed_descriptor_survives_registration_migration`: carry a duplicate across re-registration and final teardown, verify the shared mark, then send bytes through the duplicate. Borrow and exclusive teardown remain Rust lifetime arguments. |
| `direct  crates/ritsu-core-proto/src/sys/kqueue.rs delete` | **macOS readiness / macos** `delete_releases_both_filters_while_the_descriptor_stays_open`; duplicate enrollment is the control. Native kernel outcomes are tested, not proved. This is a separate platform workflow, not part of the stable Linux count. |
| `direct  crates/ritsu-core-proto/src/task.rs join` | **stable** `an_ended_task_discloses_its_stored_result_once`: directly consume an owned output or a refusal, then check the empty-slot result and absence of enrollment. **stable / Loom** `three_threads_wake_abort_and_join` and **library-proofs** `task_state.rs` separately check the running task's join races. |
| `direct  crates/ritsu-core-proto/src/term.rs end` | **stable / Loom and Shuttle** `term_check` compares admission, close and observer completion to `Members`; `replacement_and_withdrawal_release_the_waker_outside_the_lock` checks replaced and withdrawn observers do not enter the close batch. **library-proofs** pins store-before-detach under one lock. |
| `direct  crates/ritsu-core-proto/src/term.rs portion` | **stable / Loom and Shuttle** `term_check` compares real cloned member identities with the ordered model, including removal and exclusions past a cursor. The source control requires `Excluded`, not `Included`, and bounds the selection under the lock. |
| `direct  crates/ritsu-core-proto/src/timers.rs write` | **stable / Loom** `timers_loom::no_deadline_is_visible_without_the_count`; **library-proofs** pins the actual SeqCst store, and **io-controls** rejects publishing no deadline on insertion. One modeled store, not all native readers. |
| `no-proof  crates/ritsu-core-proto/src/timers.rs` | **stable / Loom** `timers_loom::reset_while_firing` and `renewal_races_the_due_batch`: stale alarm cannot claim the successor, and a pinned observer is delivered exactly once. `driver_tests::hostile_wakers_stop_neither_the_owner_nor_other_timers` additionally checks delivery with native callbacks. |
| `no-proof  crates/ritsu-core-proto/src/sys/alarm.rs` | **stable / Loom** `alarm_loom::an_earlier_reset_moves_between_stores_during_the_scan` and `a_long_wait_rearms_after_the_kernel_limit`, with the kernel replaced by its request recorder. **io-controls** verifies the early replacement branch. Kernel arming/delivery itself stays a platform assumption. |
| `direct  crates/ritsu-tls/src/stream.rs poll_input` | **stable** `cancellation::dropped_refills_preserve_fragments_coalesced_records_and_eof` covers actual transport/TLS refill cuts and exact data after cancellation. No claim about arbitrary transports or rustls internals. |
| `direct  crates/ritsu-tls/src/stream/poll.rs take` | **stable** `poll::a_small_record_arrives_at_once_and_ready_ones_together` and `an_inner_error_after_plaintext_is_kept_for_the_next_read` assert bytes and deferred-error order through the `PollRead` adapter. **io-controls** `tls-control.sh` rejects wrong plaintext results in the shared step. |
| `direct  crates/ritsu-tls/src/stream/wakers.rs wake` | **stable** `a_synchronous_transport_wake_can_reenter_the_other_half`: reentrant wake across the actual adapter; **library-proofs** pins detach before callbacks and the release flag publication. |
| `no-proof  crates/ritsu-tls/src/stream/wakers.rs` | **stable** `blocked_halves_do_not_keep_waking_each_other` and `a_synchronous_transport_wake_can_reenter_the_other_half`; **io-controls** checks duplicate or skipped fanout. Not a universal reentrant callback theorem. |
| `no-proof  crates/ritsu-tls/src/stream/loan.rs` | **stable** `duplex::a_waiting_read_does_not_hold_an_unsplit_stream` and `a_blocked_write_cannot_starve_probes_of_an_unsplit_stream` execute actual loan return and cancelled turns on both halves; **library-proofs** rejects wrong side, lost return, and a missed read in the shared turn steps. Implicit Drop/transport unwinding remains a native-test boundary. |

The existing checks exercise the production code with bounded inputs or
substituted synchronization. They do not claim the coverage of the
[other checkers](checkers.md): GenMC and herd7 check two-thread cuts of the
stock and the event role, not all stock, phase and mark visibility, and Kani
checks bounded native ownership. Composing the queue, retirement and observer
cuts is still open in `proof/system-models-wide`. For unwind and native calls use the named stable/Miri/platform
checks above; a Kani normal-return harness is not an unwind check.

## 2. Diagnostics, tools and experimental/model coverage

| Ledger key | Why it stays |
| --- | --- |
| `direct  crates/ritsu-core-proto/src/probe.rs gained` | Probe feedback is separately owned; modeled wake debt does not prove the timing/counter policy. |
| `direct  crates/ritsu-core-proto/src/metrics.rs add` | An opt-in counter update is lower risk than runtime correctness; exact overflow/view semantics are unproved. |
| `direct  crates/ritsu-core-proto/src/metrics.rs publish` | A published aggregate is an observation, not a synchronized correctness decision. |
| `direct  crates/ritsu-http/src/monitor.rs connected` | Diagnostic connection count; its addition does not itself admit or allocate a connection. |
| `direct  crates/ritsu-http/src/monitor.rs disconnected` | Diagnostic decrement needs matching lifetime instrumentation, not protocol admission. |
| `direct  crates/ritsu-http/src/monitor.rs request` | Diagnostic request accounting needs an independent guard lifetime check. |
| `direct  crates/ritsu-http/src/monitor.rs report` | The monitoring callback/lock boundary lacks a contract for reporting and reentrancy. |
| `direct  crates/ritsu-http/src/monitor.rs drop` | Observer disposal accounts for a report, not for retiring the protocol request itself. |
| `direct  crates/ritsu-demo/src/store.rs publish` | The demo's durable publish needs filesystem and crash semantics; arithmetic or rename shape is not enough. |
| `direct  crates/ritsu-demo/src/store.rs upload` | The demo's file-write and cleanup path needs cancellation and native I/O evidence. |
| `direct  crates/ritsu-demo/src/store.rs drop` | Demo cleanup needs file-removal, error and unwinding behavior. |
| `direct  crates/ritsu-demo/src/store.rs fresh_name` | A name-counter step would not prove filesystem identity or collision handling. |
| `direct  crates/ritsu-demo/src/log.rs event` | Demo event bookkeeping is lower risk than delivery in the runtime or protocols. |
| `direct  crates/ritsu-demo/src/log.rs run` | Demo log draining relies on the logger thread, I/O and callback behavior. |
| `direct  crates/ritsu-demo/src/metrics.rs add` | The demo counter is not a resource-limit credit. |
| `direct  crates/ritsu-demo/src/metrics.rs drop` | The demo measurement guard's lifetime is lower priority than a real permit's lifetime. |
| `direct  crates/ritsu-demo/src/metrics.rs new` | Registering a metric is not task admission; atomic setup remains unproved. |
| `direct  crates/ritsu-demo/src/metrics.rs next` | Sampling the next value is not a serving decision. |
| `direct  crates/ritsu-demo/src/stages.rs reached` | Stage instrumentation is not the underlying task transition. |
| `direct  crates/ritsu-stress/src/probe.rs wake` | The stress harness's own wake bookkeeping is not deployed scheduling behavior. |
| `direct  crates/ritsu-check/src/derive.rs loom` | Loom exploration is evidence for a check, not an executable proof of its harness logic. |
| `direct  crates/ritsu-check/src/derive.rs shuttle` | Shuttle schedules are harness evidence; generation is not verified production concurrency. |
| `direct  crates/ritsu-check/src/held.rs take` | Harness ownership tracking needs its own adapter correctness check. |
| `direct  crates/ritsu-check/src/hostile.rs pass` | The fault-injection helper changes test state, not a live runtime promise. |
| `direct  crates/ritsu-check/src/sequence.rs poll_slot` | The test slot's polling contract is not a shipped join or wait queue. |
| `direct  crates/ritsu-check/src/sequence.rs wake` | Synthetic wake bookkeeping should not be counted as runtime wake proof. |
| `direct  crates/ritsu-check/src/sim.rs stop` | Stopping the simulator is not native driver shutdown. |
| `direct  crates/ritsu-check/src/subject.rs drop` | Model-subject disposal is specific to the checking harness. |
| `direct  crates/ritsu-check/src/subject.rs payload` | Test payload tracking is not production result ownership. |
| `model-only  crates/verus-async/temporal/connect.rs` | Temporal progress still requires concrete execution and fairness refinement. |
| `model-only  crates/verus-memory/irc11/queue.rs` | The weak-memory example does not by itself prove the real queue adapter. |
| `model-only  crates/verus-memory/proofs/box_queue.rs` | Raw-queue lowering, allocator and pointer ownership are not linked by this model. |
| `model-only  crates/verus-memory/proofs/partition.rs` | Partition invariants do not establish the concrete storage adapter. |
| `model-only  crates/verus-memory/proofs/strong.rs` | Actual reference-count operations and reclamation have separate boundaries. |
| `model-only  crates/verus-memory/proofs/tickets.rs` | Abstract ticket permissions are not concrete encoding, issuance and reuse. |
| `no-proof  crates/verus-memory/src/tickets.rs` | Need to connect wrapped identities to executable ownership rules, not just the abstract tickets root. |
| `no-source  crates/verus-memory/irc11/message_passing.rs` | An isolated publication example is not an implementation link. |
| `no-source  crates/ritsu/proofs/process.rs` | The root is a projected client; the standalone root still does not load native process launch/retire code. |
| `no-production  crates/ritsu-http-proto/src/h3/fields/tests.rs` | Test-only field cases must not stand in for the experimental HTTP/3 driver. |
| `no-production  crates/ritsu-http-proto/src/h3/qpack/exercise.rs` | The QPACK exercise is a fixture, not a normal application path. |
| `no-production  crates/ritsu-http-proto/src/h3/qpack/tests.rs` | QPACK tests do not justify a production link. |

## 3. Present-core retirement or migration review

| Ledger key | Why it stays |
| --- | --- |
| `direct  crates/ritsu/src/io/parker.rs begin` | Old driver sleep arming goes with the native driver replacement. |
| `direct  crates/ritsu/src/io/plain.rs choose` | Old driver selection is replaced; review the fallback semantics at the migration. |
| `no-proof  crates/ritsu/src/io/plain.rs` | The legacy plain fallback is not the new native driver; the inventory puts it in removal review. |
| `direct  crates/ritsu/src/io/readiness.rs generation` | Legacy native generation observations are replaced by the new driver's lifetime rules. |
| `direct  crates/ritsu/src/io/worker.rs attend` | Old worker readiness attendance is retired. |
| `direct  crates/ritsu/src/io/worker.rs check` | Old worker readiness check/recheck is retired. |
| `direct  crates/ritsu/src/io/worker.rs drop` (first) | Old worker I/O ownership cleanup goes with that adapter. |
| `direct  crates/ritsu/src/io/worker.rs drop` (second) | The second old worker I/O destructor is also in a retired source file. |
| `direct  crates/ritsu/src/io/worker.rs look` | Old worker look/idle decision does not survive the native driver replacement. |
| `direct  crates/ritsu/src/io/worker.rs new` | Worker-specific driver construction is replaced, not reused as new-core evidence. |
| `direct  crates/ritsu/src/io/worker.rs relocate` | Old driver relocation is replaced; verify new source migration instead. |
| `no-production  crates/ritsu/src/io/descriptor_tests.rs` | Legacy descriptor tests are not production; retain applicable assertions at rehearsal. |
| `no-proof  crates/ritsu/src/io/descriptor_tests.rs` | This legacy fixture should not be promoted to a production proof. |
| `no-production  crates/ritsu/src/io/interrupt.rs interrupt_swap!` | The legacy native interrupt adapter is on the removal list. |
| `no-production  crates/ritsu/src/io/interrupt.rs needs_signal!` | The legacy signal decision's users are on the driver removal list. |
| `direct  crates/ritsu/src/runtime.rs clear` | Legacy per-worker bookkeeping clears state that the new scheduler does not keep in this form. |
| `direct  crates/ritsu/src/runtime.rs close` | The old scheduler's close path is being replaced by the new terminal protocol. |
| `direct  crates/ritsu/src/runtime.rs dispatch` | Legacy dispatch tied to worker affinity is replaced by the new runnable service. |
| `direct  crates/ritsu/src/runtime.rs free` | Work on the new capacity ledger rather than the old per-worker vacancy path. |
| `direct  crates/ritsu/src/runtime.rs outstanding_on` | The meaning of per-worker occupancy changes on replacement; don't certify the old indexing contract for the new core. |
| `direct  crates/ritsu/src/runtime.rs set` | Legacy runtime context/worker selection is on the migration boundary. |
| `direct  crates/ritsu/src/runtime.rs spawn_observed` | The old concrete observed-spawn route is replaced; carry portable observer guarantees across the switch. |
| `no-proof  crates/ritsu/src/runtime/returns.rs` | Its per-worker return path is removed; preserve the forwarding obligation in the new ledger. |
| `no-proof  crates/ritsu/src/runtime/vacancy.rs` | Its per-worker vacancy mechanism is replaced by a shared room. |
| `no-source  crates/ritsu/proofs/shutdown.rs` | Legacy projected shutdown root is under retirement review; do not use it as new-core shutdown evidence. |
