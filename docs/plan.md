# Ritsu roadmap

What is open today is on the [status page](status.md).

See the [P0 ledger](p0.md) for per-component gaps, dependencies and promotion gates.

## Goal

Set by the owner on 2026-12-29. **Ritsu is to be an async runtime that a real
service can choose instead of Tokio, with machine-checked correctness as what
sets it apart.** See [how we rank goals](way-of-working.md#what-wins-when-goals-conflict).

| Version 1.0 | Scope |
| --- | --- |
| Required | The new task core, file and network I/O, HTTP/1.1, HTTP/2, TLS and WebSocket |
| Experimental, not a condition | HTTP/3 |

Version 1.0 is done when all of these hold:

- The [performance conditions](task-core.md#conditions-for-replacing-the-present-core) are met.
- The main invariants are proved, and the assumptions that remain are published.
- Known attacks on the protocols, and vulnerabilities fixed in comparable
  runtimes and libraries, are checked against Ritsu. None that applies is open.
- A long soak has passed, and a real application runs on Ritsu. The
  [Mini-Redis port](mini-redis-port.md) exercises the present core; repeat its
  tests on the replacement before relying on it for that core.

## Phases

Updated 2026-12-26. This plan expands the original five implementation passes
into seven phases. Earlier results remain in the [engineering log](progress.md).
Phase numbers describe dependencies and scope. Phases 2, 3 and 4 run together.

**First integration target:** a remote producer publishes one value, a sleeping
local task consumes it and its parent joins it. Prove this path with the existing
locked queue and safe storage first. A queue or allocation optimization must
preserve the same observable contract. Do not make the proof depend on either
optimization shipping.

## Direction from 2026-12-27

The owner set these goals: goroutine-level lightweight M:N tasks, proofs with
the same standing as tests, little unsafe code, an easy API, a simple design and
a small binary with few dependencies. Compare with Tokio on several cores, with
smol for single-thread cost and size, and with Go for spawn, switch and idle
memory.

| Order | Step | State |
| --- | --- | --- |
| 1 | Bound the shutdown of HTTP services and the demo | Done. The limit of 100 ms holds on Linux (3 ms at worst) and macOS (37 ms) |
| 2 | One [performance baseline](baseline.md) against Tokio, smol and Go | Done, and CI guards the counts. The HTTP rows of the [optimization list](optimization.md) are done as well, except the accept path |
| 3 | Prototype started tasks that can move between workers, outside the runtime. A task normally resumes where it was woken, and an idle worker can take it. `spawn_local` serves futures that are not Send | Built; see the [report](task-core-report.md) and the [replacement work](status.md#the-new-task-core) |
| 3a | [One specification, every check](checking.md): a development crate that derives model, linearizability, Loom, Shuttle, simulation and mutation tests | On main. Types without a specification remain in the list of its gate |
| 4 | Stage 1: close the gaps of the new core in its own crate, to the [goals of the owner](task-core.md#goals-for-stages-1-and-2). How workers sleep, wake and look after each other comes first, then the proof of shutdown | [Attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record) missed. Diagnose the light-load results before selecting another candidate; see [open conditions](status.md#the-new-task-core) |
| 5 | Stage 2: replace the present core directly, in one range of commits that can be reverted, see the [plan](task-core-stage2.md). No second backend beside it | Authorized once the [conditions](task-core.md#conditions-for-replacing-the-present-core) pass on the exact candidate and any changed contracts or defaults have approval |
| 6 | Delete what only the present core used | With step 5 |

The storage types that no program used are deleted, see the [decision log](decisions.md) and [storage](storage.md). AdmissionDeque serves the
present core only and goes with it. Arena stays, because JoinSet uses it with both.

### Planned and not started

What is in work now is on the [status page](status.md). Each row starts when what it waits for is there.

| Work | Waits for | Done when |
| --- | --- | --- |
| Paid run with 8 and 12 workers, about $1 | A way to the limit for CPU under a small load | Conditions 1 to 3 are judged by rules fixed before |
| Proofs of the new form: sleeping, help for a blocked worker, single delivery of events, shutdown | Its rules are settled | On the production code, with wrong rules that are refused. What stays assumed is written down |
| [Local executor](local-executor-new-core.md) on the new core | The new form on main | A caller can drive its own queue, a blocked poll does not strand its sockets |
| Time of a task without unsafe code | The same | Within 3% on servers and 10% for spawn and join, or it is dropped with its numbers |
| Names and features as in `ritsu` | The same | The tests of `ritsu` run on the new core without changes to them |
| Long [soak](core-soak.md) and [overload](overload.md) with 32 cores, about $0.66 | The version that will replace | No leak, no hang, recovery reported |
| Replacement of the present core | Exact-candidate [conditions](task-core.md#conditions-for-replacing-the-present-core) and approval for any changed contracts or defaults | See the [plan](task-core-stage2.md) |
| Admission, placement and cancellation ([API review](api-review.md), 1–3) | After the replacement; accepted by the owner on 2026-12-29 | Preserve fallible submission with future recovery, retire explicit worker placement in the runtime and hyper adapter together, and keep only `abort_handle` |
| Opt-in limits for tasks, bytes, jobs and time per connection, if pursued | The replacement and a decision on [fair admission](fair-admission.md) | Bound explicitly charged work by the [rules for keys and refusals](security-design.md#limits-for-each-connection-and-tenants). The [accept-scope trial](accept-scope.md) is not planned as a default |
| HTTP/2: a server that is switched on by hand | The replacement before stable support; [unstable integration](one-server.md) is a prototype only | Step 7 of the [design](http2-design.md), including [age-based drain](http2-api.md#limits-that-applications-meet), then its gate against hyper |
| Soak for 24 hours and more | The replacement | Place and cost are agreed with the owner first |

### After the task core

Directions that the owner settled on 2026-12-29. They change nothing in the order above.

| Subject | Direction |
| --- | --- |
| p50 under a busy load | About 505 µs with 8 busy workers is accepted as the price of even queues. It stays something to improve, by less CPU for each reply |
| Unsafe code | As little as possible and still the fastest, ideally none. A trial of a completely safe task compares again, with reuse of its bookkeeping and fewer locks. It is a candidate within 3% on servers and 10% for spawn and join |
| Zero-cost abstractions | Keep the [instruction and allocation limits](zero-cost-checks.md). The [external artifact trial](static-cost-checks.md) supplies on-demand witnesses, not a second CI gate |
| HTTP/2 | Stable native server support after step 5 and its adoption gate. Use Hyper through `ritsu-compat` for serving in the meantime and as the [supported 1.0 client](http2-gate.md#client-for-10); a native client is a feature candidate. A change of `Exchange` before that must leave room for several requests at once on one connection, as HTTP/2 and HTTP/3 have |
| ritsu-compat | Keeps its form. Tuning if possible: reads without the copy ([0125](decisions.md)), and the futex calls of a large HTTP/2 download, counted again on the new core |
| HTTP/3 | After HTTP/2. First examine quinn and h3 through ritsu-compat |
| A pinned future in a shared cell | After the work on performance, a small component with a proof that the future does not move from its first poll to its drop, and a list of what is still assumed |

Ideas for work beyond that, with measurements and what other systems do, are in [principles](principles.md). None of them is decided.

Pinning started tasks was the first step of the [design](design.md), not a final
choice. **Until step 6, do not start new proofs that depend on tasks never
moving, or on storage types without a user in the runtime.** Upkeep of the present
ones continues.

## Security policy

Memory safety, availability and isolation between clients are requirements, not
later hardening. A proof shows that code meets its specification. It does not
show that the specification covers an attack, so each layer has its own check.
The [design review](security-design.md) compares the code with these rules.

| Rule | Evidence |
| --- | --- |
| Unsafe code stays in few small modules with a written contract | Proof, Loom and Miri, see [unsafe sites](unsafe-sites.txt) |
| Every parser of untrusted bytes is fuzzed. HTTP/1.1 and WebSocket first, then the TLS adapter and file formats | cargo-fuzz targets with a stored corpus. A short run on each push, a long one on a schedule. A crash becomes a regression test |
| Properties are tested with generated inputs wherever a property can be stated | proptest or a similar crate. See below |
| Bound resources a client can hold by default | Tests that exceed each limit. [Open bounds](accept-scope.md#what-is-bounded-today) include active HTTP/1.1 exchanges and application-owned work; connection retirement is not a task deadline |
| Cancellation at any await loses and repeats nothing, or the type says otherwise | Cancellation injection |
| Dependencies are checked for advisories, licenses and sources | cargo-deny in CI |
| Problems can be reported in private | [Security policy](../SECURITY.md) |

These rules shape the design. The prototype of the task core must follow them. Its
[requirements](task-core.md) are written down in advance.

| Design rule | Reason | Now |
| --- | --- | --- |
| A stale wake or handle can never reach another task or socket. Identity comes from ownership or a generation that does not repeat, never from a bare index | Reuse would leak data between clients | Held for sockets, timers and tasks |
| One exclusive right allows to poll or destroy a task | Two threads polling one task, or one polling what another destroys, corrupt memory | Held. A started task that moves needs a new argument |
| Work belongs to a scope with limits on tasks and time, and the end of the scope ends the work. A spawn that never fails needs such a scope around untrusted input | Otherwise one client can use all memory | Open. Limits are per worker, not per client |
| Shared pools are divided by class of work | One client with slow files can occupy every blocking thread | Separate queues for general work, files and name resolution. [Capacity and pressure tests](blocking-comparison.md#shared-worker-isolation). Clients within a class still share its budget |
| One stuck task does not stop neighbours that can move, while another worker is free | One expensive input stops all clients of a worker. A poll cannot be interrupted, so pinned neighbours still wait | Open. The prototype has to measure it |
| Bytes become a validated type at the boundary, and later layers accept only that type | A missed check cannot be repeated in every caller | Held in HTTP heads and fields |
| Secrets do not reach logs, and reused buffers are cleared | Data of one client must not appear elsewhere | Buffers are cleared. Debug output hides the usual credentials of HTTP and WebSocket, queries and TLS keys. Other fields need a mark |
| A failure closes. A panic ends one task, and a broken internal invariant never continues with doubtful state | Continuing turns a bug into an exploit | Panics are contained. Internal invariants need a review |

Fuzzing and property testing may use crates. Keep them as development
dependencies, so that they add nothing to a user's build.

| Property tests | Property |
| --- | --- |
| HTTP and WebSocket | Encoding then parsing returns the message. Any split of the input gives the same result. No input panics or exceeds its limits |
| Channels, locks, semaphores, JoinSet, timers | Random operations, cancellations and drops agree with a simple model |
| Queues and storage | Agree with a standard collection. Stale keys never reach a new value |
| Task states | Any order of wake, poll, abort and drop ends with one result and one drop |

A failing case is shrunk and committed. Existing random tests with their own
generator move to the crate when they are touched. A property test does not
replace a proof, and a proof does not replace a property test.

**Done and on main:** redacted credentials in Debug output, fuzz targets, cargo-deny, a
default limit of 1 MiB for an HTTP request body, see the [decision](decisions.md#decisions)
0060, SECURITY.md and the first property tests.

## Current priorities

An external review on 2026-12-27 found the evidence strong and the public
API behind it. Items 1 and 2, join errors and rejected futures, are done.
Take the rest in order before adding primitives. Proof work follows the [proof backlog](#proof-backlog), which
puts shipped behavior ahead of further abstract clients.

| Order | Work | Accept when |
| --- | --- | --- |
| 3 | Done: workers wait for their own sockets and timers by default on Linux and macOS. No limit broke in two complete runs, see [defaults](defaults.md) | Close the distance to Tokio at 1,000 connections |
| 4 | Done: the mutex inbox is the only worker backend. Ticket, Inline, Atomic, AtomicSlots, Embedded and the experimental local executors are deleted with their proofs | Repeat the two-hour soak, since the [earlier runs](soak.md) used a deleted scheduler |
| 5 | Prepare for publication | A license, documented public items (316 missing_docs warnings at a834982) and a small HTTP service under sustained load |

The macOS driver now uses [kqueue](io.md#macos-readiness), which removes the
cost of idle connections found in the same review. Track macro and include
growth in production sources; it makes review harder.

### Usability backlog

Found by reviewing the API and running small programs against it. Each fix
needs a regression test that fails first. Open rows are free to take. Remove a row once its fix is on main.

| Area | Problem | Wanted | State |
| --- | --- | --- | --- |
| Sources | 170 include! and 251 macro_rules! uses at a834982 obscure navigation | No new step files without a proof client. Merge those with one user | Open |

### Comparison with Tokio and smol

Checked against the sources of tokio 1.55, async-executor 1.14, async-io 2.7
and blocking 1.7. These are design differences. Adopt one only when a
matched measurement or a real application needs it. The order reflects
expected benefit. 
| Order | Topic | Tokio and smol | Ritsu now | Direction | State |
| --- | --- | --- | --- | --- | --- |
| 1 | Who waits for I/O | A parked Tokio worker drives the reactor. async-io lets block_on callers drive it, with a helper thread as backup | Each worker waits on its own queue, and the reactor thread relieves a stuck owner | None | Done |
| 2 | Where a woken task runs, see the [recorded experiment](../perf/wake-order.md) | Tokio puts a task woken by a worker into that worker's LIFO slot, limited to 3 consecutive polls | The task returns to the FIFO of its owner | FIFO stays. The slot is a second variant of the prototype, see the [decision](decisions/0007-wake-order.md) | Open |
| 3 | Moving started tasks | Both let another worker run a task after it has started | Only unstarted jobs move, so a busy owner delays its tasks | Skew is measured. A prototype decides, see the [decision](decisions/0001-pinned-tasks.md) | Open |
| 4 | Timers | Tokio keeps a hierarchical wheel in the runtime driver | One BTreeMap for each worker, which fires its own timers. The timer thread serves the rest. The verus-memory wheel now supports next-deadline lookup and opt-in overflow storage. The original bounded API is unchanged, see [time](time.md) | Keep the tree. The wheel is rejected for now, see the [decision](decisions/0018-timing-wheel.md) | Done |
| 5 | Admission | Tokio and smol spawn never report Full | Bounded per worker, with spawn_wait and pinned waiting forms | The bound moves from the worker to a scope, see [task core](task-core.md#limits-for-clients). Unlimited is an explicit choice for trusted work | Changed with the task core |
| 6 | Blocking work | Pools grow on demand, up to 512 threads in Tokio and 500 in blocking. Tokio also has block_in_place | A shared pool grows to 512 threads and exits when idle. block_in_place is not feasible while started tasks stay put | Tune the limits | Done |
| 7 | Task layout | Tokio uses one allocation and boxes futures above 16 KiB. async-task also uses one allocation | Two allocations for a remote job, see [worker storage](runtime.md) | One allocation for small futures, behind the same inbox. Measure first. The deleted embedded backend used less memory per task but more CPU, with longer tails, see [defaults](defaults.md) | Open |
| 8 | Ecosystem | Tokio traits, futures-io, hyper and TLS integrations | ritsu-compat, ritsu-http, ritsu-tls and ritsu-ws | Real applications, then HTTP/2 | Done |
| 9 | Testing and diagnosis | Tokio can pause and advance its clock and exposes runtime metrics | time::TestClock is scoped to an executor or future. Counters are opt-in | Auto-advance on worker runtimes | Partly done |
| 10 | Shutdown | Tokio offers shutdown_timeout and shutdown_background | Both, plus a graceful form and a report of stuck workers | None | Done |

Do not copy everything. Limits on accepted work, cancellation when a handle is
dropped, owned completion buffers and checked shutdown are deliberate
differences. Document them in the [guide](guide.md) instead of removing them.
Items 1 to 4 change scheduling, so state the new invariant before the code.

### Proof backlog

Gaps recorded in the [ledger](p0.md) and [trusted boundaries](tcb.md), plus
code that landed without a proof. Before starting a row, decide whether the
claim can be proved with the current tools and write that decision down. If
it cannot, name the assumption and strengthen tests or review instead. A new
abstract client that does not close a row has low priority.

**Provable now.** Start here.

| Order | Gap | Claim to establish |
| --- | --- | --- |
| 1 | [Registry operations](io.md#registration-proof-boundary) are checked. The filter retirement hook and [subscription loop](readiness-loop.md) are checked at finite cuts. Connect concurrent listener histories | Descriptor and token maps stay injective, filters go before the descriptor is released, a stale token wakes nobody, and subscribe then recheck loses no edge. Kernel delivery stays assumed |
| 2 | Join errors, rejected futures and waiting spawns, once merged | Each payload and future has exactly one owner. A cancelled waiter forwards its capacity. Closing wakes every waiter |
| 3 | HTTP/1.1 parser and encoder beyond the [framing checks](http-framing.md) | Incremental and one-shot parsing agree, no byte is consumed past a message, lengths cannot overflow and ambiguous framing is rejected |
| 4 | Channel, rendezvous and budget fixes from the usability backlog | Queue position survives a lost race, accepted values are never lost, and every loop yields within its budget |
| 5 | Woken-child sets and shared futures, once merged | A wake during a poll causes another poll. A removed child is never polled |
| 6 | [Child signalling](process-proof.md) is checked under exclusive reaping. Review external reapers | Kill and reap exclude each other, so a reused process ID is never signalled |
| 7 | [Proof coverage](proof-coverage.md) is now reported by scripts/proof-coverage.py. The return handshake has an [iRC11 client](storage.md) and Loom tests. Keep receipt and OS notification assumptions visible | The handshake has proofs with controls, ledger wording matches the report, and the check gates CI once parallel work settles |

A core review on 2026-12-27 found that a spawn_wait waker could consume the
park token of a worker and strand it. The Loom model had replaced that
callback with a no-op. The worker loop concerned is deleted, but the lesson
holds. Models of parking must include every user callback that can run between
arming and parking.

Progress of a task that is woken any number of times or cancelled on a worker
has no proof. The one that existed described a deleted scheduler. The
[refill witness](vacancy-proof.md) covers one pending turn before cancellation.

**Partly provable.** Split the row and state which part remains assumed.

| Gap | Provable part | Remains assumed |
| --- | --- | --- |
| Raw pointers and CAS histories in Strong, BoxQueue, InlineQueue and AtomicSlot are linked to production by premise | Discharge the premises for each exact production body and ordering | Compiler lowering, allocator, conversion between Box and raw pointers |
| Worker end to end. Witnesses cover chosen traces, not arbitrary interleavings | An inductive invariant over admission, steal, poll, abort and shutdown with several workers | Termination of user polls |
| Scheduling progress | Ritsu serves every enabled task within a stated bound, given thread progress | Fair OS scheduling, lock acquisition and waker delivery |
| TLS buffering, once merged | Plaintext and ciphertext accounting across cancellation | rustls and its cryptography |

**Not provable with the current tools.** Keep these as named assumptions.

| Assumption | Evidence to strengthen instead |
| --- | --- |
| Unwinding, panicking destructors and hostile wakers | Miri, Loom and fault injection at every callback |
| Pin projection and stable Arc addresses | Miri under both borrow models and independent review of each [unsafe site](unsafe-sites.txt) |
| Kernel behavior for epoll, kqueue and io_uring | Native endurance and fault runs on each supported platform |
| Standard library Mutex, Condvar and Arc | Loom substitutes and the documented contracts |

### Work in progress

One group of agents works on Ritsu since 28 December 2026. The cloud group has
stopped, so all paths are open to everybody. Older pages may still name the two
groups. Announce a large change here before it lands, and remove the row afterwards.

| Work | Paths |
| --- | --- |
| Sleep, wake and looks of the new core, and its measurements against Tokio | crates/ritsu-core-proto: duty, park, marks, runtime, state. perf/baseline |
| Rules and proof of that design, then of shutdown | crates/ritsu-core-proto/src/duty.rs and proofs, together with the row above |
| Several operations on one source, halves of a stream, buffered reads | crates/ritsu-core-proto: source, net, udp, unix |
| JoinSet, groups, supervisor, abort handles, shield, limits of a scope | crates/ritsu-core-proto: scope, new modules |
| Measurements with eight and more cores | perf/multicore |

Open, inherited from the cloud group:

- **Shared macros in ritsu's io, uring and runtime** wait for the decision on the task core. exit_steps, freeze_steps,
  reaper_steps, report_steps and scan_steps belong to uring. All others are plain functions
  with contracts now, see [the assessment](verus-layer.md) and [the guide](proof-guide.md), except these:

  | Macro | Reason |
  | --- | --- |
  | `define_machine!` in machine.rs | It writes the program and its specification from one table |
  | `sticky_broadcast!` in cancellation.rs | Public, and over expressions of the caller |
  | `arena_claim!`, `issue_id!`, `gate_steps!`, `token_steps!`, `worker_error_steps!`, `park_atomic!`, `occupancy_steps!`, `poll_event_steps!`, those in commit.rs and queue_orders.rs | They take atomics, which each verifier calls in another way |
  | `visit_steps!` in primitives | The program takes any iterator and closures with state. Its proof covers a list and closures without, and returns a log |
  | `buffer_steps!`, `position_steps!`, `cursor_release!`, `cursor_lease!` | Their proofs put a model in the place of a type, or a permission in the place of `drop` |
  | `retry_cut!`, `close_channel!`, `cancel_retry!` | They take expressions of the caller, to run them under one lock |
  | `endpoint!`, `endpoints!` in the channels | They write the same Rust for both ends. No proof shares them |
  | All others in verus-memory | Only storage types without a user in a runtime have them, see [the list](#direction-from-2026-12-27) |

- **Endurance.** The two-hour run has to be repeated for each later core and driver.

## Implementation milestones

M1–M5 track this implementation pass across the seven long-term phases.
None of these milestones establishes production readiness.

| Milestone | Implemented and tested | Remaining acceptance work |
| --- | --- | --- |
| M1 | [One-shot through join](e2e.md) | Refine concrete queue service and last-reference cleanup |
| M2 | [Waiters and permits](primitives.md), [bounded CAS FIFO](queue.md) | Verify waiter storage and weak-memory publication in the scheduler |
| M3 | [Bounded mailbox](mailbox.md), composed witness and [owned files](files.md) | Prove payload indexing, pinning and driver teardown |
| M4 | [Transfer and group cleanup](worker-cleanup.md), [return handshake](proof-coverage.md#wake-handshake) | Connect worker locks to the model and establish conditional service |
| M5 | [File workload](soak.md), strict ring CI, allocation and failure controls | Two-hour bounded wait, six-lane loss and delay, and real descriptor exhaustion measured. Concurrent 30-minute process-local descriptor pressure passed. Bound unresolved shutdown and test sustained same-process pressure |

## Baseline and destination

Ritsu aims to provide independently usable async components built on Rust
Future, Waker and Pin. Keep the current workspace while contracts evolve.
Names below describe logical modules. Extract a crate when at least two
clients need a stable interface and its dependency direction is clear. The
[reuse survey](reusable-crates.md) favors existing tools; the
[paired-verdict trial](paired-screen.md) did not replace any gates.

| Phase | Scope and current state | Exit evidence |
| --- | --- | --- |
| 1 Foundation | Local FIFO, bounded workers, optional stealing, partial executable proofs and conditional progress exist | Maintain the [design](design.md), [worker checks](runtime.md) and [proof boundaries](temporal.md) as the reference |
| 2 Concurrency primitives | Native waiters, locks and channels are integrated. Interfering histories remain open | Independent wait, permit and message contracts, cancellation tests, and the first complete path below |
| 3 Runtime performance | Parallel with phase 2. [Targeted wakes](fanout.md) and [metadata reuse](recycler.md) exist | Cold-path measurements, safe reclamation evidence and a documented keep or reject decision on each queue or storage candidate |
| 4 Native I/O | Independent primary track. [Readiness](io.md), blocking pool, [simulation](completion.md) and optional [Linux ring](uring.md) exist | A common operation contract, native and fallback conformance, verified ownership through teardown |
| 5 Runtime completeness | Owned task groups and basic timeouts exist | Cancellation-safe composition, timers, scopes, process and signal handling, diagnostics and clean shutdown under load |
| 6 Protocols | HTTP/1.1, TLS and WebSocket exist; native HTTP/2 and HTTP/3 are experimental | [Protocol proofs](proof-roadmap.md#security-and-isolation-first) and [release gates](one-zero.md) |
| 7 Production readiness | Collect evidence from phase 1 onward | Published support matrix, versioned APIs, reproducible application and soak results, explicit residual risks and proof coverage |

### Logical module boundaries

| Layer | Proposed modules | Dependency rule |
| --- | --- | --- |
| Foundations | ritsu-alloc, ritsu-queue, ritsu-event | No scheduler dependency. Separate storage identity from wake policy |
| Execution | ritsu-task, ritsu-executor, ritsu-scheduler | Depend on foundation contracts and standard futures |
| Independent services | ritsu-sync, ritsu-channel, ritsu-futures, ritsu-time, ritsu-io | Accept a caller waker or explicit driver. No hidden global executor |
| OS services | ritsu-net, ritsu-fs, ritsu-process, ritsu-signal | Isolate platform details behind driver contracts |
| Protocols | ritsu-http, ritsu-quic | Depend on transport and time interfaces, independent of the chosen executor |

## Parallel work and integration order

P0 is foundational work. P1 expands general-purpose coverage. P2 is advanced
or conditional work. A P0 experiment can end with a decision to retain the
reference implementation.

| Track and primary paths | First independent change | Next integration and acceptance |
| --- | --- | --- |
| A. Async primitives, highest priority. Ritsu sync, oneshot and verus-async | A1. Specify single-waiter registration and replacement, Event, Notify, WaitQueue and Parker/Unparker. Bind a reusable waiter to the current one-shot | A2. Replace the cancellation listener, then implement owned permits and semaphore. Test cancellation before registration, after selection and before consumption. Return or transfer each entitlement exactly once |
| B. Memory and data structures. verus-memory and queue internals | B1. Specify allocation identity, publication, visibility, retirement and last-reference release. Map one-shot locking to the [slot proof](memory.md). Establish a ring reference model | B2. Prototype a bounded multi-producer, single-consumer remote inbox against that model. Supply queue histories, progress argument and reclamation evidence before C integrates it |
| C. Runtime. Executor, scheduler, task storage and perf | C1. Map queue insertion, pop, poll lease, result publication and retirement to the existing rights model. Separate first-spawn allocation costs from executor construction | C2. Compare task layouts using B1 identities. Trial B2 behind an opt-in switch only after the locked path meets the same safety obligations |
| D. Native I/O. Drivers, simulation, net and fs | D1. Specify a common owned request and completion interface. Exercise the same cases through simulation, blocking file I/O and the Linux ring | D2. Share A1 notification and B1 lifetime rules. Test driver loss, short operations, saturation, cancellation, late completion and shutdown with outstanding requests |

The [finding guard inventory](finding-guards.md) tracks shared checks; each
track owns the evidence and the check for the finding it repairs.

One integrator owns manifests, CI, shared proof imports, public exports and
the [progress log](progress.md). Agree on event names, identity, ownership
and cancellation outcomes before splitting files. Use disjoint commits and
review changes to those contracts before merging. Work can proceed on B1,
C1 measurements and D1 while A1 is in progress.

1. **First checkpoint.** A1 and B1 provide the handoff contract. C1 connects
   it to the locked executor. D1 publishes an independent conformance matrix.
2. **Second checkpoint.** Repeat the proof with an owned permit and a bounded
   channel. Run B2 and C2 separately against the reference to isolate effects.
   Bring D2 completion into the same wake and cleanup contract.
3. **Third checkpoint.** Extend to cross-worker admission, transfer before
   first poll, group cancellation and shutdown. Combine optimizations only
   after each independently passes. Re-run service workloads and proof controls.

## Three P0 engineering decisions

### E1. End-to-end verification of a named path

Use [one-shot](../crates/ritsu/src/channel/oneshot.rs), the
[executor](../crates/ritsu/src/executor.rs) and [join](join.md) as the first
client. Begin with one owner, one producer, one pending child and one parent.
Record a trace for each case, including publication before registration,
during a poll and after parking. Include a replaced waker, sender abandonment,
receiver drop, abort, panic cleanup and owner shutdown as separate branches.

- **Safety.** Account for a payload as held, committed, taken or discarded.
  Track a required wake through registration, in-flight notification, enqueue,
  claim and exclusive poll. Permit coalescing with an existing ticket. An
  accepted wake must retain a poll or cleanup obligation until discharged. At most
  one join result is consumed. A stale identity cannot affect a successor.
- **Refinement.** For each concrete linearization point identify its abstract
  step or stutter and the resource transferred. Include the physical deque,
  synchronization, callbacks outside locks and unwind paths. Use shared Rust
  bodies in Verus where possible. Use vstd resources for ownership and
  verus-memory for visibility. Keep ghost state out of release binaries.
  A trace test is evidence for a mapping, not a universal refinement proof.
- **Progress.** Connect the mapping to [verus-tla](temporal.md). State the
  assumptions on terminating polls, live owners, lock acquisition, delivery,
  publication and queue service. Exclude infinite internal stuttering. Show
  which assumptions the worker discharges and which remain external. A poll
  opportunity does not guarantee that an arbitrary future completes.
- **Acceptance.** Publish a table linking every transition to code, theorem,
  assumptions and tests. Remove registration recheck, pending wake retention
  and empty-slot restoration in separate negative controls. Require the
  intended assertion to fail. Keep the claim partial while any internal edge
  lacks a proof. Report normal completion, cancellation, panic and shutdown
  separately. Extend to worker migration and kernel completions only afterward.

The first review artifact is a transition ledger for the reference path.

| Concrete edge | Existing evidence | Next obligation |
| --- | --- | --- |
| Send or close, register and recheck | [Slot transitions](memory.md) and [registration model](../crates/verus-async/proofs/registration.rs) | Connect both mutexes, current waker identity and release before callbacks |
| Wake to runnable | [Dispatch decision](temporal.md) | Show every insertion obligation reaches the correct live queue or ends in cleanup |
| Pop to poll or retirement | [Turn check](../crates/ritsu/proofs/turn.rs) and [task rights](../crates/verus-async/proofs/rights.rs) | Relate deque and registry identity, lease restoration, unwind and parked owner |
| Result to join and reclamation | [Join](join.md) and [recycler](recycler.md) | Compose result transfer, last observer removal, stale references and destructor order |

### B2. Lock-free adoption

Keep the [locked queue](../crates/ritsu/src/executor.rs) as an oracle.
Start with remote submissions to one owner. Keep arbitrary task wakes on
their existing lossless path until saturation and parking are covered.
A full admission queue may reject with ownership returned. A full queue
must never silently consume an accepted wake.

- Identify linearization points for success, full, empty and close. Prove
  FIFO, slot ownership, publication visibility, wraparound handling, ABA
  exclusion and reclamation. Use reduced-width counters to force reuse.
  Check stalled producers between reservation and publication. If one paused
  producer can prevent all others from advancing, do not label it lock-free.
- Use Loom, differential histories and a negative ordering control. An SC
  proof cannot justify weaker atomics. Record the iRC11 premises and isolate
  experimental tooling. Check enqueue against park, abort and shutdown.
- Compare the same capacity, workload and placement at one, two, four and
  eight workers. Record throughput, CPU, memory, idle cost and p50/p99/p99.9
  latency under balanced, skewed and saturated loads. Set regression budgets
  from repeated reference runs before testing. Promote only with repeatable
  benefit and no unexplained safety, tail or resource regression. Scope any
  lock-free claim to the exact operations proved.

### C2. Cold-start allocations

The [storage probe](performance.md) measured 8,256 warm and 25,024 fresh
allocations per 8,192 tasks. Fresh includes one new executor per batch of
128 and the harness vector. It does not isolate the first spawn.

1. Measure empty executor setup, first spawn, first poll through join, and
   final drop separately. Add single-task and burst cases, mixed types,
   large outputs, remote wakers retained after completion, detach and abort.
   Count allocations, bytes, peak live memory and time to first poll.
2. Compare safe pooling and generational storage with the current bounded
   recycler. Target one task-owned allocation for an ordinary cold local
   task, excluding executor setup and user allocations. Report exceptions
   and retained memory. Verify address stability for pinned non-Send futures,
   owner-thread destruction and last-waker release on another thread.
3. The optional inline worker was removed; see the [backend decision](decisions/0005-worker-backends.md).
   Any new trial must check aliasing and destruction, including cancellation,
   panic and migration. Never trade a stale-waker bug or unbounded retention
   for the target.

## Component backlog

| Domain | P0 | P1 | P2 |
| --- | --- | --- | --- |
| Notification | AtomicWaker semantics, Event/Listener, Notify, WaitQueue, Parker/Unparker | Manual, auto-reset and versioned events | Profile contention before specializing |
| Synchronization | Mutex, Semaphore, OwnedPermit, RwLock | OnceCell, Barrier, Condvar, CountdownLatch, WaitGroup | Phaser |
| Communication | One-shot, SPSC, MPSC, MPMC, bounded and unbounded channels | Rendezvous, broadcast, watch, async pipe | Priority channel, actor mailbox |
| Task ownership | Task, Runnable, JoinHandle, AbortHandle, CancellationToken, TaskGroup and JoinSet | Scope, nursery, task-local storage | Supervisor |
| Scheduling | Sleep, deadline, timeout, yield and cooperative budget | Interval, virtual clock, rate limiter | Workload-specific tuning |
| Storage | Ring, generational arena, concurrent slab, lock-free queue evaluation, stealing deque and reference-count contracts | Timing wheel, sharded pools, hazard pointers, epoch reclamation as needed | RCU |
| I/O | Linux io_uring, epoll and macOS kqueue readiness, bounded blocking pool | IOCP | Specialized drivers after measurement |
| Protocols | Stable byte and ownership contracts | HTTP/1.1, TLS via rustls, HTTP/2 | QUIC, HTTP/3 |

Treat these as capability targets. Existing adapters and partial proofs
remain identified until replacement. For channels specify per-sender and
global order, disconnect, close and whether cancelling a pending send
returns ownership. For locks specify writer policy, permit conservation
and fairness. For task groups specify parent drop, child cleanup and who
waits for termination. Budget exhaustion must preserve a future poll.

### Native I/O and runtime completeness

Keep readiness and completion distinct. Borrow buffers only during readiness
operations. Completion transfers ownership until the OS stops accessing
the buffer. Track request generations, descriptors, submission, cancellation,
completion and reclamation separately. A cancellation request does not imply
quiescence. Never retry a possibly committed write on another backend.

Start with positional file operations and explicit backend selection. Add
an automatic policy that prefers io_uring on Linux and uses a bounded blocking
pool only on known unsupported operations or unavailable setup before a
side effect. Keep strict native tests independent from fallback tests.
The current [ring driver](uring.md) does not silently fall back.

Then cover streaming read/write, buffered reads, seek, pooled and vectored
buffers, batching, file open/close, flush and sync, metadata, directories,
copy, rename, removal and direct I/O. Extend TCP, UDP and Unix IPC with DNS,
socket options and graceful close. Add child processes, standard streams,
OS signals and shutdown notifications. Exercise timer, retry and I/O
cancellation together with deterministic clocks and injected completions.

For join/try-join, select/race, fuse, shared, ordered/unordered futures,
bounded buffering, poll functions and retry, document winner selection,
loser cleanup, error propagation and concurrency bounds. Test cancellation
after a partial side effect. Add metrics and tracing before soak tests.

## Dependency and verification policy

- Core uses standard Rust futures without a Tokio or smol runtime dependency.
  Audit normal, optional, development and benchmark graphs separately in CI,
  including transitive dependencies. The Linux driver uses the
  low-level io-uring crate. Preserve strict native and Miri jobs.
- The Linux workspace has retired event-listener, async-lock, async-channel,
  concurrent-queue, async-task, async-io, Tokio and tokio-uring. Other
  targets retain async-io for readiness. The performance workspace keeps
  reference engines. Audit all four graphs with scripts/dependencies.sh.
  See the [component ledger](p0.md) for remaining trust assumptions.
- Integrations for Hyper, rustls, futures-io, Tokio I/O traits and Tower may
  depend on core. Core cannot import integrations. Delay physical splits until
  APIs stabilize. Maintain a trusted computing base (TCB) ledger per feature,
  including external bodies, axioms, synchronization, platform contracts and
  changes to the unverified surface.
- Reuse vstd and verus-tla. Evaluate Vest against incremental framing, input
  consumption, bounds, ambiguity and round-trip requirements before adding
  verus-codec. Extract verus-protocol only for shared state, stream, flow
  control and ordering arguments. Start HTTP/1.1 client and server work after
  byte-stream and cancellation contracts stabilize. Test malformed and partial
  frames before multiplexing. Use established TLS and cryptographic libraries.

## Definition of done

For each component record the following in [progress](progress.md) or a linked
evidence page. Mark unsupported claims open and explain any inapplicable checks.

- Public contract, compatibility, capacity and cancellation semantics.
- Executable implementation, normal, failure, race and cleanup tests, and
  bounded Loom exploration where concurrent.
- Separate status for abstract safety, executable verification, refinement
  and conditional liveness. Include exact premises, trusted boundaries,
  negative controls and the remaining proof gaps.
- Stable formatting, Clippy with warnings denied, nextest and relevant CI
  suites. Use Ohm for iteration and official Rust for the final measurements.
- Matched comparison workloads with raw samples, host, compiler, warmup and
  uncertainty. Include a rollback path for backend changes.
- A real application workload, leak and shutdown checks, and long-running
  stress evidence before production promotion. Update [follow-ups](follow-ups.md)
  and the TCB ledger whenever an assumption changes.
