# Production proof gap review

The [coverage ledger](proof-gaps.txt) records links, not the strength of a theorem. Here are the remaining rows, in risk order. Start with lost wakes, incorrect results and lifetime boundaries that survive the core replacement; do not spend proof work on the disappearing scheduler. A non-production row is not a claim about a live path.

## 1. New core and protocol correctness

| Ledger key | Why it stays |
| --- | --- |
| `direct  crates/ritsu-core-proto/src/closing.rs destroy` | User destructors can reenter or unwind; the retirement count has to cover those exits. |
| `direct  crates/ritsu-core-proto/src/closing.rs leave` | Exactly one last worker may release the shutdown boundary, after earlier workers have handed back their cleanup. |
| `direct  crates/ritsu-core-proto/src/closing.rs raise` | Need monotone atomic phase publication connected to concurrent readers, not just a checked transition table. |
| `direct  crates/ritsu-core-proto/src/driver.rs close` | Connection between reactor close, detached waiters and external callback delivery is open. |
| `no-proof  crates/ritsu-core-proto/src/marks.rs` | The key SC word transitions are checked separately; the complete native adapter, diagnostics, and initialization are not one checked client. |
| `direct  crates/ritsu-core-proto/src/room.rs change` | Stronger field arithmetic does not establish weak-memory publication or liveness of a contended CAS loop. |
| `direct  crates/ritsu-core-proto/src/room.rs go_on` | Restarting every part must correspond to the same guarded queue-empty epoch. |
| `direct  crates/ritsu-core-proto/src/room.rs look` | A zero-bit RMW needs a native visibility argument, especially across multiple words. |
| `direct  crates/ritsu-core-proto/src/room.rs settle` | Cached and centrally returned units must be handed to the same guarded FIFO state, including close and callback failure. |
| `direct  crates/ritsu-core-proto/src/room.rs try_take` | A successful or empty multi-part scan needs one valid linearization cut, not just the checked final debit. |
| `direct  crates/ritsu-core-proto/src/runtime.rs distribute` | A failed placement must carry the same task to the next worker or exactly one cleanup. |
| `direct  crates/ritsu-core-proto/src/runtime.rs list_pinned` | Need pinned-list membership to agree with each live task and to survive concurrent shutdown scans. |
| `direct  crates/ritsu-core-proto/src/runtime.rs retire` | Queue, pinned-task, driver and shutdown ownership must be discharged together. |
| `direct  crates/ritsu-core-proto/src/runtime.rs drop` | The drop path needs the same ownership and shutdown accounting across destructors. |
| `direct  crates/ritsu-core-proto/src/runtime.rs nearest` | Choosing a driver across owner context and fallback needs a driver lifetime and identity argument. |
| `direct  crates/ritsu-core-proto/src/runtime.rs next_home` | Index arithmetic alone would not prove that concurrent selections yield valid live homes. |
| `direct  crates/ritsu-core-proto/src/source.rs expose` | The socket reference needs an operation/owner lifetime proof across driver migration. |
| `direct  crates/ritsu-core-proto/src/sys/kqueue.rs delete` | Native filter retirement, stale events and descriptor reuse still depend on kernel behavior and checked call sites. |
| `direct  crates/ritsu-core-proto/src/task.rs join` | Exclusive result ownership, current waiter identity and terminal/cancelled returns have not been composed through the concrete join. |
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

## 2. Diagnostics, tools and experimental/model coverage

| Ledger key | Why it stays |
| --- | --- |
| `direct  crates/ritsu-core-proto/src/probe.rs gained` | Probe feedback is separately owned; modeled wake debt does not prove the timing/counter policy. |
| `direct  crates/ritsu-core-proto/src/metrics.rs add` | An opt-in counter update is lower risk than runtime correctness; exact overflow/view semantics are unproved. |
| `direct  crates/ritsu-core-proto/src/metrics.rs publish` | A published aggregate is an observation, not a synchronized correctness decision. |
| `direct  crates/ritsu-core-proto/src/metrics.rs turns` | Sampling per-worker turns is not one atomic snapshot and no exact snapshot is promised. |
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
