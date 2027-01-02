# Engineering log

## 2026-12-26 — Design baseline

Selected an owner-thread executor with cross-thread notification. Established independent lifecycle, memory and runtime work packages. No end-to-end verification or performance claims.

## 2026-12-26 — Local baseline

Integrated the three lanes and exercised a remote sender waking a local task. The executor uses a mutex-protected FIFO, a condition variable and owner-local task storage. Cancellation of an idle task queues cleanup. Pending jobs and results stay on the owner. The async receiver registers its waker before inspecting the slot.

| Check | Local result | Boundary |
| --- | --- | --- |
| Stable 1.101.0, nextest 0.9.154 | 22 passed, no skips. Formatting, Clippy with warnings denied and doctest command passed. Example printed 42. | Selected schedules only |
| Ohm 1.100.0-18 | All-target check and the same 22 tests passed | Development only |
| Verus 0.2026.12.20.7c69201 | Lifecycle 12, registration 2, publication 2 verified. Zero errors. | Verifier counts include generated items. No project admits or external bodies in these models. |

The lifecycle specification shares the Rust transition table through a macro. The registration model separates publication, taking a registered waiter and delivering the wake. Its invariant allows a resolved waiting receiver only with an outstanding obligation, a wake in flight or a delivered notification. It abstracts waker identity and assumes a single poller. The publication model conserves committed payloads. Neither model proves the mutex implementation. Eventual delivery, scheduler fairness, execution refinement and weak memory remain open.

## 2026-12-26 — Measurement baseline

Ran the README benchmark on stable 1.101.0, optimized, Linux x86_64, AMD EPYC 9V74, shared environment without CPU pinning. One owner, immediately ready futures, 256 batches of 256 spawns and joins per sample, one warmup sample. Raw elapsed nanoseconds for 65,536 tasks per sample:

```text
22385754 22685556 21969427 21716044 22273005
22414217 22707619 23124938 21560941 21689856
```

This includes allocation and result checks. It does not measure remote wake latency or support comparisons with other runtimes.

Next parallel work: track a unique queue obligation through cancellation and cleanup, test a release/acquire handoff in isolation, and build a deterministic scheduler harness. Integrate verus-tla fairness arguments only after specifying the observable queue steps.

## 2026-12-26 — CI checkout

The first observed Actions run failed before setup because Git could not fetch the event object ID. Use the explicit event ref for checkout and cancel superseded runs on each ref. If a branch moves during startup, checkout may resolve its newer tip. Check the logged checkout revision before attributing a result to a specific commit.

## 2026-12-26 — Worker and I/O integration

Added bounded owner shards, remote join and cancellation, structured groups, a virtual clock, simulated completion ownership, TCP readiness, timers and a bounded blocking pool. Ran 27 Ritsu tests on stable including eight worker tests and five driver tests. Loopback and timeouts exercise real OS behavior. The virtual driver exercises both orders of cancellation and completion. No kernel completion backend is claimed.

## 2026-12-26 — Protocol checks and performance pass

Ran `bash scripts/check.sh extended` with IRC11_VERUS set to the separately built verifier, then `bash scripts/check.sh fast`. Stable and Ohm each passed 37 workspace tests. Both examples completed. The memory and park Loom suites passed five and three checks respectively. Formatting and Clippy passed, including the standalone comparison workspace.

| Local verification | Result |
| --- | --- |
| Stock Verus | Completion 8, executable transition 10, lifecycle 12, registration 2, rights 12 and publication 2. Total 46 verified items including generated items |
| Temporal | Pinned verus-tla library 145 verified, FIFO theorem 1 verified. Dropping a wake failed the targeted postcondition |
| Weak memory | Separate iRC11 vstd build 1,974 verified, message-passing lemma 1 verified. Relaxed control failed the expected postcondition. Loom independently found a stale read |

The local iRC11 build used the pinned source archive with a local path override for the same getopts revision. See [memory assumptions](memory.md). None of the proof counts constitute an end-to-end verification claim.

Replaced the task hash table with reusable owner slots. A signal's Arc identity protects against stale queue entries. A lease keeps its slot reserved through reentrant calls and returns it on unwind. Conditional notification checks the parked flag under the queue lock. Re-ran the stable tests after each change. The [measurements](performance.md) include the original, intermediate and final samples. Outstanding work is tracked in [follow-ups](follow-ups.md).

## 2026-12-26 — Concrete transitions and scheduling

The executable dispatch decision now drives insertion in Signal::apply. The
same generic publish, take and close functions used by Rust are checked
against abstract publication histories. The iRC11 experiment now derives the
observed flag write and maximum data timestamp from initial conditions.
See [memory](memory.md) and [temporal](temporal.md) for assumptions.

Added [bounded metadata reuse](recycler.md), [optional stealing](stealing.md),
direct admission of already boxed remote jobs, TCP service validation, UDP,
Unix streams, cancellation broadcasts and async synchronization adapters.
Review reproduced an abandoned join retaining the sender required for its own
child to progress. Both detach and drop now unregister the observer before
returning. Explicit abort preserves a joinable handle.

| Check | Local evidence |
| --- | --- |
| Stable and Ohm | 49 tests each, no skips. Repeated executor, runtime, sync and I/O suites 30 times |
| Concrete workload | 20 release runs of the counter example, 128 acknowledged loopback increments each |
| Stock Verus | 75 verified items across eight files including generated items. Repeated checks in control scripts excluded |
| Loom | Six slot and memory checks, eight park, cancellation and stealing checks |
| Temporal and iRC11 | FIFO and strengthened visibility lemmas verified separately. Wake loss, empty-slot corruption and weakened visibility rejected at expected postconditions |
| Performance | [Samples and scope](performance.md). Same-type warmed local allocations fell from 49,280 to 16,512 per 16,384 tasks |

Reproduce with the extended and fast checks in the README. Explicitly set
IRC11_VERUS to include the separate weak-memory toolchain. Scheduler locks,
pool ownership contracts and the integration of the models remain trusted.
See [follow-ups](follow-ups.md) for open work.

## 2026-12-26 — Join refinement, targeted notification and native Linux I/O

- Verus checked 91 items in the regular proof suite, including generated items.
  The shared executable functions now include join updates, terminal retirement,
  turn selection and the file operation gate. The temporal suite verified three
  Ritsu items in addition to 145 upstream items. Delivery, publication and
  queue service have explicit weak fairness assumptions. The separate iRC11
  visibility lemma and negative controls passed.
- Stable and Ohm ran 56 default workspace tests each. The two Loom workspaces
  ran six memory and twelve scheduler or I/O checks. Formatting, Clippy and
  documentation generation with warnings denied passed.
- The [worker experiment](fanout.md) replaces a peer broadcast with targeted
  recruitment. The [local experiments](performance.md) measure dispatch,
  cold storage and reuse limits. Host scheduling remains a source of noise.
- The optional [io_uring driver](uring.md) runs on a dedicated Linux thread.
  The local environment returned EPERM during ring setup. The strict GitHub
  Actions job requires native support. It exercises actual positional I/O,
  shutdown and resource return without accepting a setup skip.
- During integration a stale Git base tree omitted earlier files from main.
  The missing changes were restored from the preceding main revision before
  continuing. The contributor guide now requires checking the candidate diff
  before updating a ref.

The verified predicates do not certify the kernel, tokio-uring, synchronization
primitives or eventual executor service. [Open work](follow-ups.md) includes
bounded scheduling latency and proving the remaining refinement steps.

## 2026-12-26 — Roadmap revision

The [seven-phase roadmap](plan.md) supersedes the original implementation
sequence. The first acceptance path links one-shot publication to a remote
wake, local poll, join and cleanup on the existing executor. Primitives,
memory, runtime and native I/O have independent work tracks. Lock-free
adoption and a single-allocation cold path are experiments with explicit
acceptance criteria. The existing [storage measurements](performance.md)
include batch and executor costs. This revision changes planning only.

## 2026-12-26 — M1 handoff

The [handoff witness](e2e.md) composes shared publication, waiter, lifecycle
and join functions for four serialized timing classes plus withdrawal cases.
The registration mutation fails the expected proof precondition. Four runtime
tests exercise the handoff. This does not establish refinement for arbitrary
thread executions, scheduling fairness or the lock implementation.

## 2026-12-26 — M1 measurements and M3 compact experiment

[Cold phase counts](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md) separate setup from first spawn. Ten matched
samples gave 9 total allocations on the reference and 6 on either compact
configuration. Only the reserved small task used one spawn allocation.
Five compact tests cover local state, remote wake, reuse and shutdown.
The optional async-task backend extends the TCB. Keep the reference default.

## 2026-12-26 — M2 tickets and M3 mailbox

[Ticket FIFO](queue.md) passes the shared executable Verus harness (9 items),
memory Loom suite (10 tests including controls) and native tests. The
[mailbox](mailbox.md) passes four integration tests. Only the seven-ticket
word has a lock-free progress argument. Payload ownership remains locked.

## 2026-12-26 — M3 file ownership and M4 worker cleanup

[Owned file operations](files.md) now share the dispatch decision across
manual, blocking and native drivers. Verus checked eight items. Local Linux
denied ring setup, so only CI can establish native execution here.
[Worker cleanup](worker-cleanup.md) composes transfer, discharge and result
observation (23 verified items including imports). Sixteen worker and
runtime tests passed. Lock ordering and destructor refinement remain trusted.

## 2026-12-26 — M2 waiter migration and M3 composed delivery

[Native waiters](primitives.md) back cancellation and the mailbox.
Removed the direct event-listener dependency. The [second client](e2e.md)
checks FIFO close/drain, credit return after a cancelled grant and one-shot
join. Verus reports 72 verified items including imports. The missing
registration control fails as intended. The integration trace passes.
The earlier strict Linux ring CI job 160637209040 passed at e1b10bf.

## 2026-12-26 — M4 ticket scheduling and M5 service workload

[TicketExecutor](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-executor.md) uses the seven-slot FIFO for real remote
wakes. Native and Ohm tests passed 4/4, memory Loom passed 12/12 including
the gate races. [Group cleanup](worker-cleanup.md) checks removal across two
workers given terminal releases. [Soak](soak.md) ran for 150 seconds on the
blocking backend with 1,023,528 accepted operations, 682,352 jobs and eight
descriptors before and after. RSS rose from 1,504 to 1,968 KiB. Add a strict
ring smoke workload to Linux CI. Longer runs remain open.

## 2026-12-26 — Integrated validation and promotion decision

[Seven Linux jobs](https://github.com/mkusaka/ritsu/actions/runs/51955892601)
passed at f804cbe, including 13 strict ring tests and 33,960 native file
operations. The subsequent [burst check](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md) confirms 128 reserved
spawn allocations for 128 tasks but a slower first tick than the reference.
The compact adapter and ticket executor remain opt-in and separate.

Local checks including the burst and pinned-growth test passed with
`bash scripts/check.sh extended` (IRC11_VERUS set), `bash scripts/check.sh fast`,
stable all-feature nextest and warning-denied rustdoc. Stable default and Ohm
each ran 90 tests, all features ran 102, and the two Loom suites ran 12 each.
Local Linux cannot run the strict native suite. See [remaining work](follow-ups.md).

## 2026-12-26 — Driver loss and shard routing

The [last consumer](files.md) closes and drains abandoned operations with
producers still alive. Gate checks cover terminal loss. Local file and ring
tests passed 15/15 with kernel setup unavailable. CI now requires 60 seconds
of native load. [Ticket scheduling](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-executor.md) supports exact
capacities, typed results and round-robin service across seven-slot shards.
Stable and Ohm passed eight scheduler tests, memory Loom passed thirteen
and Verus checked five routing items. Global FIFO and lock-free results
are outside this contract.

## 2026-12-26 — E2E production queue and lease

[Dispatch refinement](e2e.md) now runs the same enqueue, turn, take,
restore and release operations in LocalExecutor and Verus. The harness
checked 78 items including imports. Both missing registration and missing
slot restoration failed at the expected obligations. Stable E2E and runtime
tests passed 20/20, Ohm E2E passed 7/7. Pointer equality, synchronization,
lease invocation and unbounded progress remain external assumptions.

## 2026-12-26 — Compact fast path and integrated checks

[Compact](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md) defers waker creation, suppresses owner self-notification,
links vacancies in the registry and directly polls the root. In paired bursts
the first tick median fell from 14.78 to 4.87 microseconds and all 128 joins
from 33.08 to 11.72 microseconds. Reserved cold setup plus one task now uses
five allocations, including one for spawn. Keep opt-in pending retention
and contention tests. Verus checked three generation items.

Local extended checks with iRC11, fast Ohm, all-feature nextest and warning-
denied rustdoc passed. Stable and Ohm default suites each ran 96 tests,
all features ran 113, and the Loom suites ran 13 and 14 respectively.

## 2026-12-26 — Owned buffers across the file paths

[Driver ownership](files.md) now shares the executable buffer transfer and
length guards across native, manual and blocking dispatch. The Verus client
checks 23 items including imports. A reversed bound failed verification.
The [160-second local soak](soak.md) ran 1,109,976 operations on blocking
workers with allocation identity intact and eight descriptors before and
after. CI requires native execution. Kernel behavior is still trusted.

## 2026-12-26 — Ticket handoff and work stealing

The [E2E client](e2e.md) now composes publication, shard routing, retirement,
late delivery, free-list restoration and typed result observation across
slot reuse. Verus checked 100 items including imports. Three negative
controls reject missing registration, missing restoration and early reuse.
Assumptions include peer uniqueness, atomic linearization and fresh signals.

[Ticket workers](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-pool.md) now steal movable admissions before first
poll. The claiming worker owns all later polls. Stable ran 20 integration
tests, Ohm ran four new tests and Loom checked the rescan latch. The skew
batch measured 2.195 ms versus 2.114 ms for existing stealing. Keep opt-in.
The shared admission and steal operations still acquire inbox locks.

## 2026-12-26 — Native compact storage and integration

[Compact storage](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md) now pins the future and result in one owner
allocation. The all-feature runtime graph excludes async-task, which remains
in the independent perf project. Reserved immediate spawns allocated 24
bytes each in the single-task probe. The 128-task burst sampled peak fell
from 22,680 to 14,528 bytes. Overlap requires separate cross-thread signals.
The first pending round allocated 127 for 128 tasks, then ten rounds allocated
none. Verus checked six generation and result items. Pin projection, Arc
exclusivity and registry invariants are trusted.

Stable and Ohm each ran 103 default tests and 12 compact tests. Stable
all-feature nextest ran 123, Loom ran 13 and 15. All passed, including
the extended suite with iRC11, warning-denied docs and 50 repetitions
of 40 selected tests. The integrated 160-second blocking ticket soak
completed 1,105,056 file operations and 736,704 jobs. Descriptors stayed
at eight. Post-warmup RSS moved from 2,064 to 2,072 KiB. The separate
[two-hour native job](https://github.com/mkusaka/ritsu/actions/runs/51958064456)
started at 7e91617. Its result must be read independently of the short CI run.

## 2026-12-26 — P0 storage foundations

Added a ring, movable-entry deque, arena and concurrent slab to verus-memory.
The storage harness checks nine items including actual generation and count
decisions. Three native cases and the Loom crate's storage cases passed.
Underlying Arc, mutex serialization and the mapping to concurrent histories
remain trusted. Integration and benchmark status are tracked separately.

## 2026-12-26 — Integrated Linux core

The runtime uses native locks, channels and waiter registrations. The file
drivers consume native queues and permits. Linux readiness uses rustix and
the timer service owns its clock. Non-Linux readiness still uses async-io.
The worker inbox now consumes verus-memory's StealDeque. The submitted
future is pinned in the job allocation and no longer needs a nested Box.
JoinSet uses arena keys. A split abort handle is weak and allocated on
demand. All executor families establish a 64-operation cooperative budget.

The shared budget decisions feed the E2E dispatch, abort and cleanup trace.
The cost argument assumes eventual queue service and finite work. It
does not guarantee progress for arbitrary user futures. The four mutation
checks passed, as did 21 targeted runtime and cooperative tests.

## 2026-12-26 — Typed lock-free handoff

[BoxQueue](storage.md) transfers owned boxes through seven exclusive
slots. One destructive pointer exchange guards the sole Box::from_raw
site. Miri ran six cases, memory Loom ran eighteen, and the Verus client
checked 17 items including imports. The comparison favors concurrent-queue
under two producer/consumer pairs, so this candidate remains opt-in.

## 2026-12-26 — Admission regression

An arbitrary predicate search was slower than the reference deque. The
worker now keeps separate links for FIFO admission and the most recent
movable job. The [storage comparison](storage.md) includes before/after
samples, a 100k-step differential history and the remaining proof boundary.

## 2026-12-26 — Native foundations and retirement of Linux adapters

The [acceptance ledger](p0.md) records ownership and promotion gates.
Commits 8c84623c through 24011470 introduced native synchronization and
channels, a generational storage library, the indexed admission deque,
cooperative polling, pending-task cancellation handles, a Linux reactor
and timer, pooled file cursors and the single-owner submission ring.
Linux normal dependencies now exclude the runtime adapters even with
all features. Keep the separate comparison graph and non-Linux fallback.

[Checks at 24011470](https://github.com/mkusaka/ritsu/actions/runs/51961074404)
passed all eight jobs. The strict Linux job ran 21 tests and 160 seconds
with native files and ticket stealing. It completed 46,828 rounds, 749,248
jobs and 1,123,872 file operations with 372,929 file cancellations.
Descriptors were 7 before and after, sampled peak 8. RSS was 3,040 to
3,500 KiB. This short sample is insufficient for a leak verdict. The
earlier endurance job uses the old backend and cannot qualify this one.
Run bash scripts/check.sh uring on a permitted kernel. The local sandbox
rejects ring setup. The Miri job checks storage and synthetic completions.

## 2026-12-26 — Writer handoff under contention

The initial broadcast channel regressed substantially on four producers.
Selecting one writer per removal still created competing retries. Start
service on a full-to-writable transition and forward after a waited commit
if more space remains. See [contracts and three runs](primitives.md).
Run the contended perf target, scripts/sync-control.sh and the models suite.
The serial fill witness assumes no interference. Cancellation forwarding,
the actual queue lock and fairness under barging need stronger refinement.

## 2026-12-26 — Composition and native worker queues

At 77dca017 the finite checkpoint client verified 105 items including
imports, and the inductive queue partition verified 29 including imports.
The former assumes repeated service of the sole outstanding turn. The
latter assumes phase permissions and atomic cuts. See [E2E](e2e.md),
[compact measurements](https://github.com/mkusaka/ritsu/blob/77dca017/docs/compact.md), [bounded streams](buffered.md) and
the [remaining gates by component](p0.md).

The blocking pool and setup handshake now use native bounded channels.
The four-worker test requires concurrent receipt, a panic closing the
affected reply and subsequent shutdown draining a final result. Each
worker can receive without a shared outer receiver lock.

Local integrated checks on Linux x86_64 with stable 1.101.0 passed.
Use bash scripts/check.sh with extended, fast and miri separately.
The extended suite also used the locally built iRC11 verifier through
IRC11_VERUS. The positive publication proof passed and the relaxed
control failed as expected. This experiment does not verify the whole
queue. Check the separate Linux CI job for actual kernel completion.

| Evidence | Result |
| --- | --- |
| Stable default and Ohm default | 145 tests each |
| Stable workspace all features | 166 tests, kernel paths may return early on setup denial |
| Verus | 30 standalone proof files, plus temporal proofs and mutation checks |
| Loom | 18 memory and 25 runtime tests |
| Nightly Miri | 8 memory tests and one synthetic ring owner test |
| Format, Clippy, rustdoc with warnings denied | passed |
| Default, all features, development and comparison graph audit | passed on Linux |

Open work includes independent replication of the writer workload, verifying
an interfering generation during slot reuse, and proving bounded release
or recovery after fatal submission loss. No production qualification.

## 2026-12-26 — One allocation per reply channel

The [shared observer](e2e.md) removes one allocation per Ritsu one-shot.
An ordinary remote submission uses two channels, so this removes two
allocation calls from its construction. A remote task still has distinct
job, notification and result storage. The compact CI job checks the
channel allocation count separately from task body allocation.

The E2E harness verified 106 items including imports. Memory Loom now
passes 19 tests including the real observed slot. Additional nightly Miri
runs with Tree Borrows and strict provenance passed all four one-shot,
twelve compact, six cooperative and eight selected synchronization tests.
The two long contention cases run under stable and Ohm separately.

## 2026-12-26 — Slab allocation ownership

[Strong](storage.md) now owns the slab, entries and acquisition groups.
The checked retain and final-release decisions are shared with Verus.
The SC harness uses an atomic permission and a linear pointer permission
for the same allocation. It does not derive the physical NonNull invariant
or relaxed Rust CAS ordering from the SC trace. The slab is still opt-in.
Seven storage tests passed on stable, Ohm and Miri, including Tree Borrows
with strict provenance. Memory Loom passed 21 tests with a negative
ordering control. The premature final release mutation was rejected.
The measured clone/drop median was 140 microseconds against 124 for Arc.
Do not substitute this type throughout the runtime.

## 2026-12-26 — Frozen SQ and late completions

The baseline [two-hour run](https://github.com/mkusaka/ritsu/actions/runs/51963464608)
at 139c1e68 uses the previous driver. Logs are kept per revision.
[Recovery](uring.md) now seals admission, separates unsubmitted requests,
attempts cancellation, and drains late CQEs without replay. The local
Verus harness checked 10 items and both mutations were rejected. Six
ring Loom cases and two synthetic Miri tests passed. The real SQ tests
require permissive Linux CI. A permanently absent final CQE or reaper
creation failure remains a retention risk.

## 2026-12-26 — Wait map, remote control and pointer claims

The runtime now executes the checked ordered registration, refresh,
withdraw, oldest selection and detach bodies. The wait map harness
verified twelve items, including cancellation and batch composition.
Two Loom cases passed for the map. Contended channel medians were
94.871 ms and 96.622 ms for the reference on this shared host. Ranges
overlap. See [waiter evidence](primitives.md).

[Remote control](runtime.md) now shares one result and cancellation
allocation. A separately pinned job owns the user future. Measured
admission went from three allocations to two and splitting an abort
handle from one to zero. [Ticket signal reuse](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-executor.md)
requires unique Arc ownership after quarantine. Warm sequential ticket
launches used one allocation each. Escaped signals can require another.
The E2E client verified 113 items including imports. See [bounds](e2e.md).

The [queue pointer witness](storage.md) transfers a nonzero-sized
allocation through a checked SC exchange, rejects duplicate claims and
returns the corresponding linear deallocation permission. It does not
verify the production AcqRel exchange or the native allocator.

## 2026-12-26 — Returned credits, late CQEs and retry rights

The [recovery endurance job](https://github.com/mkusaka/ritsu/actions/runs/51964389284)
at f6c6434f passed its two native recovery tests before beginning a separate
two-hour soak. Results belong to that revision. After that start, a late
CQ thread creation failure now keeps the drain on the original owner.
This trades an indefinite wait on a lost CQE for avoiding unconditional
loss of the allocation when a new thread cannot be created. A synthetic
Miri test forces the fallback.

Ordinary capacity returns now publish atomic credits. See the
[runtime section](runtime.md) for the full-worker rescan protocol and
the limits of its benchmark. A lost batch mutation fails verification.
The [memory suite](storage.md) now runs separate iRC11 publication, last
release and queue-reuse clients when IRC11_VERUS is set. All three passed
their positive and negative checks locally. CI uses the pinned regular
Verus distribution for SC witnesses and keeps iRC11 optional.

## 2026-12-26 — Integrated retry coverage

[Channel retry coverage](primitives.md) now checks both sides of a
bounded queue with arbitrary capacity. The 26 verified items include
map imports. Interference includes cancellation and barging, with
explicit ghost counts for selected futures. Connecting the counts to
all future lifetimes and proving individual starvation freedom remain
open. The related P1 VersionedEvent drains its final revision before
closure and never wraps. Its comparison and general liveness are open.

On the integrated sources, the stable and Ohm default suites passed
156 tests each. Stable all features passed 181 tests. These counts include
conditional native cases on a kernel denying ring setup. Verus checked
36 standalone clients. Runtime Loom passed 35 tests and memory Loom 22.
Miri checked 10 memory tests with Tree Borrows and strict provenance,
plus three synthetic ring recovery cases. Clippy, rustdoc and the extended
checks passed. Linux CI checks out the triggering SHA. The two-hour runs
are separately scoped in [soak](soak.md). See the [component ledger](p0.md)
for independent functionality, proof, comparison and trust gaps.

## 2026-12-27 — FIFO service, ticket stealing and lost completion recovery

The grant client projects the rank of a live ticket in the actual ordered
map. The cancellation mutation that retains an abandoned ticket fails.
Continued releases and repolling remain conditions of eventual service.
The first IndexQueue implementation packs owner-only and movable tickets
in one CAS word. The owner pops oldest and a thief claims the newest
movable entry before closure. Queue integration with pool admission is a
separate obligation.

The [ring owner](uring.md) now uses a pointer-free drain marker when the
SQ has no unentered data. Success retires prior unresolved operations
without guessing whether a write succeeded. The marker is prohibited
behind even one queued write. Fifteen Verus checks including imports,
four mutation controls, seven ring Loom tests and four synthetic owner
Miri tests passed. The hardware-dependent test intentionally loses a
write completion and checks the later overwrite survives. Only strict
Linux CI can establish the real syscall result in this environment.

## 2026-12-27 — Continuous integration across four tracks

[All eight checks](https://github.com/mkusaka/ritsu/actions/runs/51967345085)
passed at 2b90f13f. This covers strict Linux drain recovery, the explicit
partition membership lemma after a CI proof failure, the inline task and
the atomic park token. The following changes extend that baseline.

- A. Isolate callback panics during broadcasts. Verify subscription refresh
  and retirement. The waiter benchmarks still show room for improvement
  against event-listener. See [primitive measurements](primitives.md).
- B. Check affinity, publication, close, reserve and return at atomic cuts.
  Arbitration was faster in the three-thread trial and slower with one
  thread. See [raw contention samples](../perf/affinity_contended.csv).
  A complete weak-memory proof of the composed scheduler remains open.
- C. The optional inline task measured one allocation and 104 bytes instead
  of two and 112 during held-worker admission. This excludes ready signals.
  Miri exercises the new trusted projection. The default remains unchanged.
- D. Pass the loan through manual, blocking and native file paths. Exercise
  the same slot after losing a reply, with and without a drain. File proof
  checks passed (24 including imports), as did the bad-length mutation,
  eight ring Loom tests and five synthetic Miri tests. An eight-second
  blocking run completed 52,704 file requests, with 5 descriptors before
  and after. This is a local smoke test. Earlier native endurance runs
  predate the pooled workload and cannot validate its reclamation behavior.

## 2026-12-27 — Atomic worker integration and native comparisons

- A. The temporal permit client checks eventual service with finite
  barging and continued polling. Capacity-one channels still lag the
  comparison implementation. See [channel data](../perf/channels.csv).
- B. The typed SC [lifetime witness](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/crates/verus-memory/proofs/index_lifetime.rs)
  covers publication or rejection, claim and exactly one final release.
  Its single-slot result does not establish a full execution history.
- C. The opt-in atomic stealing backend connects lane admission, affinity,
  destination reservation and inline cleanup in a stolen-task witness.
  Three atomic pool and four ticket pool tests passed Miri alongside the
  four projection tests. One-producer admission was slower than inline
  alone. Keep both paths opt-in. Slot try-lock, observer locks, callbacks
  and thread parking remain trusted. See [runtime](runtime.md).
- D. The [file comparison](files.md) exercises four local paths. Linux
  CI adds two strict native variants. The [pooled endurance job](https://github.com/mkusaka/ritsu/actions/runs/51967952548)
  passed the initial native recovery tests and started its two-hour run.

## 2026-12-27 — Ownership histories, terminal readiness and intervals

The memory history now retains tracked payload permissions across finite
operations on all seven cells and drains a closed queue. The SC proof
requires exclusive authority between operations. Runtime witnesses cover
worker reuse, six re-enqueuing peers and a destination closing before
installation. They do not derive Linux scheduling fairness or prove
the Rust memory model for every interfering execution.

The Linux reactor now reports terminal wait errors to both directions and
allows a replacement for new registrations. Two isolated reactor tests,
three readiness Loom checks and nine Verus obligations passed. A shared
periodic schedule advances both virtual and monotonic time. Six proof
checks cover its arithmetic. Stable and Ohm each passed 19 timer, I/O
and descriptor tests. The first [native comparison](files.md) measured
20.53 microseconds at p50 for a cached page, versus 20.59 for Ritsu's
blocking path. Queue depth one did not demonstrate a speedup.

## 2026-12-27 — Failure isolation, leases and cancellation

[CI at b5cecb92](https://github.com/mkusaka/ritsu/actions/runs/51968905919)
passed all eight suites including the bounded one-slot channel probe and
the iRC11 stolen lease control. The next changes add reset events, a
single-allocation cancellation source with [embedded listeners](cancellation.md),
and split SC queue transitions with linear rights across suspended steps.
The atomic invariant still requires a caller to supply the open resources.

Each ring now consumes a distinct generation for each batch. Stale tokens
cannot retire a newer owner at the same index. Nineteen Verus obligations,
five mutants, nine Loom and six synthetic Miri cases passed locally.
A separate atomic-stealing soak started with the local blocking backend.
The strict Linux suite also exercises atomic admission with native files.

## 2026-12-27 — Conditional cleanup and borrowed concurrency

- A. A pinned temporal registration proof checks the sticky wake and
  one-shot handoff under explicit scheduling assumptions. Its stalled
  registration mutant failed. [CPU samples](../perf/channel-cpu.csv)
  show lower CPU time on the multicore host. Single-CPU tail latency
  remains a tuning item.
- B. After close and the last reservation, the [SC progress proof](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/crates/verus-memory/proofs/index_progress.rs)
  bounds productive steps by 28 for seven cells. It assumes outstanding
  rights receive service. Arbitrary stalls have no wall-clock bound.
- C. The new [borrowed combinators](futures.md) cover left-biased races,
  join, fail-fast join and ordered bounded admission. Three tests exercise
  retained output, sibling drop and cancellation. Three Verus items check
  result placement. General future scheduling is outside that proof.
- D. File callbacks cannot abort the rest of a manual drain. Targeted
  native-feature tests passed locally (36), with six Miri ownership cases.
  The [wave benchmark](files.md) uses the new collector at depths 8 and 32.

## 2026-12-27 — Wake selection, FIFO removal and batch dispatch

- A. The writer installs one observer behind the turnstile. The last
  reader signals after the shared reference retires. Cancellable drain
  tests cover overlap between physical and reported references.
- B. The runtime uses the verified slice bodies for wrapped push, pop
  and selected removal. Tests compare boxed identities and all positions
  in small wrapped queues. Arena iteration skips holes.
- C. The atomic scheduler selectively signals an eligible thief. A peer
  scan still precedes parking. The [worker samples](https://github.com/mkusaka/ritsu/blob/ffd08200/perf/atomic-workers.csv)
  are noisy. Parking, fairness and the full weak-memory composition remain open.
- D. The driver now detaches a FIFO per batch. The swap proof and its
  mutation passed. Ten ring Loom tests and seven Miri owner tests passed.
  New stream cursors retain confirmed progress and reject invalid counts.
  The [previous comparison](files.md) records both strict native depths.

## 2026-12-27 — Physical retention, alignment and join notifications

The intermediate arena iteration method was unused in the Loom build.
The new hole-and-reuse case exercises the method. [All eight checks](https://github.com/mkusaka/ritsu/actions/runs/51970610650)
passed after the correction. Subsequent commits add permit accounting,
slab group retirement and a [completion FIFO](join-set.md). Dormant
JoinSet repoll is much faster. Sequential abort latency remains open.

The SC ring witness retains both allocation rights when a final event
is absent. The 23 ring and three alignment checks passed locally, along
with seven mutation controls, two strict-provenance alignment tests and
a required O_DIRECT round trip on the blocking backend. CI exercises
the native variant. Handling an arbitrary kernel implementation and
proving eventual reaper service remain open.

## 2026-12-27 — Conditional retirement and failure observability

- A. Reusable barrier, countdown latch and wait group use native wait
  tickets. Release comparisons cover cancellation and notification costs
  separately. See [primitive comparisons](primitives.md).
- B. A retired slab group reaches its last decrement assuming finalizer
  service and refreshed retries. The shared group transitions use a
  linear ownership map. System scheduling is outside the guarantee.
- C. Flattened atomic lanes avoid unused inbox allocations. At four
  workers and 1024 slots per worker the lifecycle measurement went from
  1821 to 646 allocations. [Samples](https://github.com/mkusaka/ritsu/blob/93730020/perf/worker-cold.csv) include
  thread startup and teardown, excluding application tasks.
- D. The native monitor survives worker exit without retaining descriptors.
  The mixed-loss case deliberately discards three of eight actual CQEs
  before invoking recovery. The local host denies ring setup. Only the
  strict job can exercise the full cancellation and deferred-drain path.

### Recovery service and worker cleanup

- A. OnceCell rechecks publication under a permit. Condvar registers
  before unlock and forwards cancelled selections across the verified
  broadcast boundary. OnceLock and actual wake delivery remain trusted.
- B. Admission removal preserves FIFO and the movable subsequence.
  Wrapped growth transfers boxes directly and keeps identity. See
  [storage](storage.md) for the executable cuts and mutation controls.
- C. Inline ticket words reduced four-worker, 1024-slot setup from 646
  to 134 allocations. [Cleanup tests](../crates/ritsu/tests/worker_cleanup.rs)
  cover unwinding across five backends. Aborting and overlapping panics
  remain outside the recovery contract.
- D. [Recovery progress](uring.md) separates kernel arrival from fair
  consumption. The [two-hour baseline](soak.md) completed 53,180,952
  file operations. Mixed completion loss passed separately on Linux.
- A. Selected retries now recheck availability and transfer payloads
  under the same channel lock. [CPU samples](../perf/retry-cpu.csv)
  show mixed costs even where elapsed time improved.

### Queue service and completion

- A. Bounded broadcast reports lag. Watch keeps immutable snapshots.
  The shared eviction decision has a Verus check. Concurrent subscription
  progress remains open.
- B. Packed index and ticket operations retain the reference semantics.
  See [storage](storage.md) for the remaining gap to concurrent-queue.
- C. TaskGroup can drain in submission order with cancellation-safe
  observer registration. [Measurements](../perf/task-group.csv) still
  show a gap to Tokio and Smol. Worker cleanup now isolates panic payloads.
- D. [Blocking completion](io.md) connects the shared job, FIFO and
  publication transitions. Service depends on worker and job progress.
  Strict Miri caught secondary payload leaks in the first draft. String
  payloads are now reclaimed. Unknown recursive payloads remain a risk.
- D. Epoll terminates interrupted retries after failure. Guards isolate
  hostile wake payloads on driver threads. Stable and Ohm passed the
  four Linux reactor tests. Loom checked the three readiness scenarios.
  The driver proof imports the executable listener and retry decisions.
- A. The uncontended OnceCell path no longer allocates in the
  [cold comparison](../perf/fanout.csv). It still trails Tokio.
- B. The ticket proof composes packed updates with an arbitrary SC
  history. This leaves the physical weak-memory implementation open.
- C. [Owner service](e2e.md) now covers an arbitrary shard and cursor,
  conditional on completed worker ticks. [Receipt pairs](../perf/receipt-pairs.csv)
  measure earlier release after observation. First registration now takes
  a second lock.
- Integration. The Ohm run passed 239 tests and stable all-features
  passed 270 on the workspace during integration. Rustdoc passed with
  warnings denied. Native Linux cases still require the strict job.

### Physical lifetime and buffer return

- A. Native zero-capacity rendezvous pairs FIFO senders and receivers.
  The matching proof checks payload ownership. Fair service across
  cancellation remains open.
- C. Tracked rights reach final strong and weak reclamation under the
  SC control contract. [Escaped weak rights](../perf/weak-release.csv)
  can retain a large inline allocation after payload destruction.
- D. [Buffer return](io.md) now includes executable clearing and
  cancellation accounting. The verified loop matched the previous
  p50 across three sizes. A secondary panic during observer cleanup can
  no longer interrupt unrelated file completions. Synthetic ring cleanup
  passed Miri, with kernel execution checked separately on Linux.
- A. A bounded byte pipe implements the shared stream traits. Tests
  cover cancellation, wrapped transfers, EOF and reader loss.
- B. StrongWithWeak uses a separate anchor. [Upgrade samples](../perf/weak.csv)
  show a substantial cost relative to Arc. Keep this extension opt-in.

### Integrated pool, recovery and cancellation

- A. Dynamic Phaser membership and the conditional reader drain proof
  extend synchronization coverage. Writer service needs eventual retirement
  and repoll.
- B. The nonfinal anchor release can avoid a mutex. [Samples](../perf/weak.csv)
  still favor Arc, so the weak extension remains opt-in.
- C. Compact abort handles optionally retain a small relay. For a 4 KiB
  capture the [retained bytes](../perf/weak-release.csv) fell from 4,200
  to 32 at the cost of an extra allocation when requested.
- D. One mutex now covers grants and cached allocations. Stable, Ohm,
  Loom and Miri exercised cancellation and callback reentry. The
  [recovery proof](uring.md) connects terminal evidence to clearing and
  credit transfer. The 288-test local all-feature run does not establish
  kernel behavior. Atomic native endurance is tracked separately.

### Bounded stream progress

- A. Bounded priority dispatch preserves FIFO within ties. Actor requests
  carry a single-use reply. Caller cancellation can abandon that reply.
- B. The anchor proof now includes stale observations and weak-memory
  reclamation. Packed removal preserves the pinned prefix. See [storage](storage.md).
- D. [Delimiter scans](buffered.md) check first-match order, byte contents
  and service under a finite budget. The scalar experiment regressed and
  was replaced before integration. Local all-feature and Ohm suites passed
  298 and 267 tests respectively.
- C. Timer registration and cancellation recheck the advertised sleep.
  [Paired samples](../perf/clock-pairs.csv) show cheaper cancellation and
  slightly higher registration cost. The due-set argument assumes service.

### Cursor loans and worker interference

- A. [Message comparisons](../perf/messages.csv) cover the byte pipe
  and reply channels. Piper is confined to the benchmark workspace.
- B. Packed owner claims refine the reference queue through CAS.
  Finite interference still assumes slot initialization and monotone
  closure. It does not guarantee fairness under unbounded conflicts.
- C. The idle scan and movable word publication are composed with
  competing claims, cleanup and weak release under SC assumptions.
- D. [Owned file operations](fs.md) retain a caller-supplied vector
  across completed syscalls, including short reads and errors. The
  matched cycle reduces requested bytes from 8,664 to 560. Pre-admission
  cancellation drops the closure. The syscall itself remains trusted.
- A. One-shot publication and observer registration now use one mutex.
  [Fused samples](../perf/messages-fused.csv) reduce pending handoff
  time from 1.249 to 0.550 ms for 16,384 calls in this comparison.

### File gate interference and wake delivery

- A. Coalesced parker publication now has an iRC11 acquisition control.
  Observer cleanup guards preserve an existing unwind across batch
  notification and grant return.
- B. The ticket retry proof accounts for interference even across ABA.
  The failed observation relation is shared with the file gate. The
  pinned failed-CAS wrapper limitation remains open.
- D. The file gate uses a shared failure handler. Losing to two legal
  modifications precludes another retry. The [weak-memory checks](uring.md)
  reject relaxed observation. [Allocation measurements](files.md)
  include checkout and retirement per read.

### Physical slot access and drain retries

- A. Physical mutex, semaphore and notification transitions now project
  to conditional FIFO service. Membership and caller repoll assumptions
  are explicit in the [ownership proof](../crates/verus-async/temporal/ownership.rs).
- B. Scoped slab access borrows the arena. Identifier issue and final
  release have separate iRC11 obligations. Logical removal can precede
  physical destruction.
- C. [Atomic slots](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/docs/atomic-slot.md) remain opt-in. Measured worker
  performance varies by CPU placement. Review the new UnsafeCell contract
  in the [TCB ledger](tcb.md).
- D. A queued drain marker survives interrupted submission. The strict
  test injects errors before and after entry. [Same-run comparisons](files.md)
  now include pooled native reads at depths eight and 32.

### FIFO service and sparse execution

- A. [Listener](../crates/verus-async/temporal/listener.rs) and
  [Parker](../crates/verus-async/temporal/parker.rs) checks separate
  notification from eventual repoll or timeout.
- B. SC handle permissions now connect slab clone stacks to a physical
  counter. The linear client covers stale counts and final release
  by an owner distinct from the initial one.
- C. [Sparse self-wake comparisons](https://github.com/mkusaka/ritsu/blob/c7444250/perf/sparse-pairs.csv) show lower
  4096-slot scan costs. Capacity seven gets slightly slower. Forced
  scans retain coverage when publication hints are stale.
- D. Buffer return and actual wait-queue poll now refine FIFO service.
  A missing pop fails the selected waiter's postcondition. Stable and
  Ohm passed locally, along with 96 runtime Loom cases.

### Disconnection, admission and endpoint service

- A. Physical pending tickets and live retries now contribute to the
  service rank. The graceful-close then discard case also checks payload
  conservation. The ticket and delivery proofs passed with 47 and 59
  verified items. The temporal permit check passed with 70.
- B. Retain and queue ordering choices are shared with the linear and
  iRC11 checks. These do not prove the allocator or the Rust memory model.
- C. Closed admission preserves the cursor across drain retries.
  At capacity 4096 the local single-CPU median fell from 2511 to 225 µs
  for the atomic pool. See [before](../perf/drain-before.csv) and
  [after](https://github.com/mkusaka/ritsu/blob/29a29675/perf/drain-after.csv). Shutdown overlap and unstarted
  cancellation are included in the SC checks.
- D. [Native interruption tests](https://github.com/mkusaka/ritsu/actions/runs/51976811652/job/160703955377)
  passed on 2782c3b8, including missing completion without replay.
  The later asynchronous recovery monitor passed 13 ring Loom tests,
  strict Miri on listener disposal and the Verus registration checks.
  The monitor supplies no additional kernel guarantees.

### Priority service and retirement accounting

- B and C. The atomic pool rotates priority lanes across victim sweeps
  and takes the oldest movable entry in a priority lane. Pinned entries
  stay on their owner. The service bound in [runtime](runtime.md) is
  conditional on victim visits and successful claims. [Alternating
  pairs](https://github.com/mkusaka/ritsu/blob/a809bbec/perf/victim-pairs.csv) do not establish a throughput win.
- D. The physical count and listener checks passed with 24 verified
  items. The combined retirement check passed with 60 including imports.
  Omitting occupied slots from the report fails the loop invariant.
  [CI for f258a386](https://github.com/mkusaka/ritsu/actions/runs/51977868919)
  passed all eight jobs including the native recovery monitor.

### Endpoint lifetimes, inline transport and network comparison

- A. SPSC and MPSC endpoint construction now uses one and two allocations
  respectively. The final endpoint proof separates release from cleanup,
  and close detaches both retry maps once. The unbounded lifetime of a
  forgotten endpoint remains outside the service assumptions.
- B. InlineQueue keeps seven arbitrary values in owned cells and shares
  the ledger with boxed transport. Overlap checks cover delayed publication
  and close rollback. The raw strong header witness includes a deallocation
  permission. Allocator and production pointer correspondence remain open.
- C. Abandoned results and displaced parent registrations are disposed
  outside locks with panic isolation. Cancellation notification has a
  conditional [service proof](../crates/verus-async/temporal/cancellation.rs).
- D. [Loopback measurements](io.md) retain broadcast as default because
  the two-CPU paired p50 regressed. The optional direct registration
  passed two strict Miri tests, four readiness Loom tests and the
  executable and temporal checks. The third [native run](soak.md) passed
  two hours. [CI on 55fd6d8d](https://github.com/mkusaka/ritsu/actions/runs/51978411007)
  passed eight jobs including the physical retirement count.

### Closed transport and service across components

- A. AtomicWaker registration, detach and callback delivery now have
  separate temporal checks. Blocking single and batch receivers share
  enrollment. Pending notifications and spurious returns are explicit.
- B. Closing a transport seals reservations. Rejected producers can no
  longer add shutdown work after the seal. Both inline and boxed variants
  share a conditional progress argument. Stalled owners can still block.
- C. [Abort progress](https://github.com/mkusaka/ritsu/blob/b502fffb/crates/verus-async/temporal/abort.rs) checks
  service through the packed FIFO and retained join. The SC history
  includes peer rotation, cancellation and a delayed stale ticket.
- D. [Cursor service](fs.md) passed with 41 verified items including
  imports. Reversing lease release failed the linear permission check.
  [CI on 247b6d03](https://github.com/mkusaka/ritsu/actions/runs/51979140694)
  passed all eight jobs.

### Batch reception, shard placement and stall detection

- A. The ring now uses the public blocking batch receiver. In the
  [four-producer test](../perf/blocking-receivers.csv) the median
  dropped from 12.49 to 5.20 ms per 16,384 transfers. Batching remains
  explicit because the one-CPU result depends on producer count.
- B. [ShardedSlab](storage.md) provides explicit placement and per-shard
  leases without a global routing counter. This is a P1 building block.
  Unrestricted P0 memory refinement remains open.
- C. [Embedded wakes](https://github.com/mkusaka/ritsu/blob/509f5117/perf/embedded-wakes.csv) reduce allocations
  for 256 retained wakers from 511 to 256. The 4 KiB capture case holds
  about 1 MiB after shutdown. Keep this mode opt-in.
- D. The [optional stall timer](uring.md) spends a fixed budget across
  interrupts. It cannot authorize retirement. Verus checked 35 items
  including imports, 14 ring Loom tests passed and renewal without
  progress failed the negative control. Native execution is a separate
  CI gate. [0291f713](https://github.com/mkusaka/ritsu/actions/runs/51979757634)
  passed all eight jobs before the timer change.

### Serial grants and bounded wake placement

- A. Live handle registries and staged permit transfer cover unwind,
  delivery and finite discharge. The physical map and drop order remain
  distinct from runtime callback and scheduler assumptions.
- B. The P1 wheel checks horizon bounds and neighbor changes. See
  [wheel data](../perf/wheel.csv). The timer driver still uses its tree.
- C. A 512-byte embedded-wake limit kept the small batch at one
  allocation per job and reduced 4 KiB escaped-waker retention from
  1,083,480 to 10,328 bytes. Large tasks used 512 allocations for 256
  jobs. [Measurements](https://github.com/mkusaka/ritsu/blob/509f5117/perf/embedded-wakes.csv) include both layouts.
- D. The combined serial and worker cursor check verified 87 items
  including imports. The selected predecessor cancellation test passed
  on stable and Ohm. OS-level work remains outside the proof.

### Guard ownership, peer service and timeout disposition

- A. Mutex restoration and the RwLock turnstile now use the same
  checked guard return. The combined gate check verified 77 items.
- B. Typed raw permissions can be borrowed across another handle's
  release. The last owner needs the recombined permission. Bitmap
  checks also cover wheel traversal and strict progression.
- C. Under continuous local admission a ready peer previously waited
  for 96 local jobs. The regression test requires service within 33.
  [Paired measurements](https://github.com/mkusaka/ritsu/blob/c7bde016/perf/priority-pairs.csv) show placement
  sensitivity. A first-tick priority variant was rejected.
- D. Absolute and relative timeout disposition is shared. Verus-TLA
  checked 18 items, four deadline Loom tests and the strict Miri tie
  test passed. The ready-value loss mutation failed. The new unified
  file driver can adopt the native owner's wait policy. Stable all
  features passed 343 tests and Ohm passed 306 before driver adoption.

### Resource lifetime and stream handoff

- A. Writer service now covers FIFO gate admission, active reader
  retirement and final repoll under fair releases.
- B. Weak ownership checks follow both allocations into finalization.
  The slab witness consumes a generation-checked group token before
  deallocation. The allocator and raw pointer implementation remain trusted.
- C. Local observer withdrawal isolates abandoned outputs and callbacks
  during child unwind. Strict Miri exercised 18 executor tests.
- D. A variadic ioctl argument mismatch under Miri led to Linux flag
  setup via fcntl. Idle reactor shutdown now releases the worker between
  lifetimes. All five transfer tests passed strict Miri with leak checking.
  Stream copy preserves the unwritten suffix across cancellation. The
  omitted-count mutation failed. Live syscall behavior remains external.

### Observer panic regression and copy comparison

[Stable CI on 5d3a7337](https://github.com/mkusaka/ritsu/actions/runs/51981971612/job/160720287694)
caught a swallowed callback panic on successful join publication.
The local sender now preserves ordinary propagation and protects the
original unwind. Stable and Ohm each passed 27 focused tests. Strict
Miri passed all three join tests including the failing case.
The [copy comparison](io.md) retains cooperative checkpoints. A single
slice borrow lowered short-write median latency, with a remaining gap
against smol. The transfer progress check verified 21 items.

The fourth [two-hour native run](soak.md#pooled-ticket-stealing-run)
passed on 4a52a898. The endurance validator now rejects absent, duplicate
and mismatched stall records when the workflow requires bounded waits.

Added terminal retirement accounting and a concurrent native stall
fixture. The retirement proof verified 25 items. Local Miri passed 11
portable cases including a mixed CQE and drain with a panicking waiter.
Actual concurrent drain timings require the strict Linux job.

A failed owner could keep unsubmitted queued requests alive throughout
a synchronous recovery. The native receiver is now uniquely owned and
dropped before recovery. The new regression checks permit and buffer
counts before reaping. Stable and Ohm passed 18 local cases each,
strict-provenance Miri passed 12 and the swapped-drop mutation failed
the linear permission check. Native quota injection is gated separately.

The [positional duplicate witness](fs.md#positional-duplicates-across-close)
verified 38 items including dependencies. Miri exercised a legitimate
short read. The regression checks only the returned prefix. The worker
now holds the cursor permit through explicit close. Wake and abort
visibility have separate iRC11 controls under scripts/memory.sh.

[Repeated edges](io.md#immediate-edge-retries-and-the-inline-event-head)
now yield on exhausted budgets. Both registration implementations passed
the deterministic retry test under Miri. Default Event and embedded
readiness showed zero median exchange allocations. Single-CPU latency
remains open. [Native recovery](uring.md) now has 32 concurrent fault
measurements from 7d6c0df9.

Shared submission bounds and the SQ plan now connect the typed allocation
to terminal recovery. Verus verified 35 items and the zero-length mutation
failed. Miri passed 13 synthetic cases. The normal models suite skips
iRC11 without an explicit binary. A separate weak-memory workflow now
requires that verifier and both sets of controls.

The SC file gate now checks the shared CAS loop against a persistent
per-gate history, including competing terminal outcomes. The composition
with a submitted write verified 40 items. Stable and Ohm passed 62
focused cases each, Loom passed 16 and Miri passed 13. The negative
control writes the old phase back on a successful CAS.

The dedicated [weak-memory job](memory.md#weak-memory-automation)
passed on 1df282db. The next file-gate proof derives a two-miss bound
under explicit history premises. The [reaper proof](uring.md#disconnect-during-handoff)
verified 53 items with imports. The disconnected closure regression
passed in stable, Ohm, Miri and the separate Loom queue model.

Idle timers can now be joined and restarted. Clock ownership checked
17 Verus items and the busy shutdown mutation was rejected. Five deadline
Loom cases and the real worker race under strict Miri passed.

## 2026-12-26 — Registration, storage and readiness

- A ties suspended payloads to conditional service and tests secondary
  destructor panics during cancellation under strict Miri.
- B checks shared slab headers and group debits with iRC11. C checks
  stale worker disposal and skips empty blocks in sparse ticket scans.
- D replaces macOS async-io readiness with safe poll snapshots. Linux
  exercises the worker with sockets and cancellation under stable and Ohm.
  Verus checks key arithmetic and retirement decisions. Loom explores
  competing removals. Neither establishes OS progress or descriptor lifetime
  refinement. Apple execution and performance require the macOS workflow.

## 2026-12-26 — Failure boundaries and measured contention

- A compares revision, Notify and barrier handoffs across two executors
  and two CPU placements. The raw samples live in perf/notification-handoff.csv.
- B checks claim acquisition and retirement on physical slab shares.
  C links region occupancy to stale receipts and retirement. The iRC11
  controls require the expected postcondition failures.
- D passed the first Apple CI run. Its allocation and UDP gaps motivated
  snapshot reuse. Linux passed 100 real control-stream fault iterations,
  two Loom tests and four Verus checks. Timer and inline edge cancellation
  preserved the primary panic under strict Miri.

## 2026-12-26 — Reclamation and delayed delivery

- A defers event allocation until suspension on additional wait paths.
- B checks slab service under bounded interference and raw box permissions
  for zero-sized values. C follows a worker admission through cancellation
  and a delayed publication through stale disposal in separate witnesses.
- D adds a bounded second IO_DRAIN for lost data and marker completions.
  Verus checked 33 ring obligations and Loom passed 18 ring tests.
  The native fixture suppresses both CQEs and requires the original
  allocation and unchanged overwrite. Strict kernel evidence remains
  separate from local synthetic tests. Apple CI confirmed fewer allocations
  with snapshot reuse but both protocol medians still trailed smol.

## 2026-12-26 — Integrated ownership checks

- A ties mailbox suspension and closure to service. B checks mask and
  ticket histories across physical box reuse. C composes the initial
  worker round with typed remote result delivery.
- D links allocation, SC admission, partial submission and reaper fallback
  in a 63-check Verus client. The ring controls reject premature marker
  acceptance and a skipped countdown. Strict native CI passed 65 tests
  including loss of both the data and first drain notifications.
- Endurance validation now cross-checks intermediate samples against
  endpoint totals and recomputes the RSS slope from the printed log.
- The two-hour atomic scheduler run on 5306d0bd passed full-series replay
  with 52,514,136 native operations, seven descriptors at each endpoint
  and 0.00 KiB/hour estimated post-warmup growth. See [soak](soak.md).

## 2026-12-26 — Repeated recovery and sticky cancellation

- A isolates callbacks after committed transfers. B connects reservation
  masks to shutdown and initial box ownership. C connects receipt delivery
  to the worker lease and cleanup visibility.
- D adds a dedicated 30-minute double-loss workflow with ordinary and
  denied thread creation. Real recovery timings require native execution.
- Reconciled the existing cancellation progress theorem with the P0 table.
  Sixteen iRC11 checks now cover flag history and conditional observation.
  Weakening the swap breaks the publisher visibility assertion.

## 2026-12-26 — Transfer and recovery composition

- A connects admitted messages to linear FIFO payload permissions.
- B checks fair head service for the ring and both deque variants and
  composes indexed dispatch with worker accounting.
- C connects accepted and rejected steals to destination credits, typed
  cells and remote outcomes. The two cases have separate iRC11 controls.
- D checks aligned subrange ownership and conditional recovery progress.
  An unwinding buffer waiter now isolates secondary callback failures.
  Strict Miri passed the unwind scenario and all three alignment tests.
  The 30-minute repeated loss run is tracked separately from normal traffic.

## 2026-12-26 — Fair service and descriptor costs

- A tracks each suspended channel future with a distinct permission for
  its live ticket and payload. B binds seven cell histories to one queue
  and shortens wrapped deque removal.
- C proves service for each scheduled turn under fair posting and owner
  service. Finishing a future still needs an eventual terminal result.
- D reduced Linux registration from six to two allocations per Unix
  pair. [Paired measurements](io.md) include the initial single-CPU UDP
  tail regression and the repeat with a checked empty notification path.
  Forty runtime and fourteen Loom tests passed alongside strict Miri
  on repeated ready edges. Apple readiness also passed on 55699a8c.

## 2026-12-26 — Ownership across completion

- A checks which role closes on final endpoint drop and late commits
  after the last decrement. B tracks box generations through teardown
  and ties successful packed publication to a cell permission.
- C derives steal and offer grants from packed CAS results. Fault
  controls distinguish failed steals and unrecorded successful offers.
- D shares both slice bodies with Verus. A short update preserves
  padding and the unread suffix. Counts cannot include padding.
  The changes add no dependency. Performance acceptance still requires
  matched measurements and the kernel write remains a modeled effect.

## 2026-12-26 — Retirement after disconnection

- A isolates implicit endpoint cleanup from callback failures. Closed
  queues no longer require a spare ticket in the service proof.
- B checks owner removal and return of a packed cell. C preserves local
  affinity across interfering worker cuts and bounds successful priority
  steals before removal. Successful visits remain a service assumption.
- D checks the complete disconnected loan through prefix update, frozen
  ownership and cache publication. The shared retirement loop scans
  once. Stable nextest passed 67, Ohm 53 and Miri 10 owner tests.
  These are local results. The longer native runs cover earlier heads.
  No throughput improvement is inferred from the scan count.

## 2026-12-26 — Interference and repeated loss

- A relates detached channel maps to observer rights and conditional
  dispatch after a panic. B checks reservation through reuse and
  rollback. C follows withdrawn workers and stale signals across reuse.
- D verifies the production suffix loop, generation lookup and
  retention after two arbitrary completion sequences. Stable passed
  68 cases, Ohm 54 and Miri 11. The repeated fault job now measures
  wave percentiles. Callback effects and OS ordering remain trusted.
- All eight primary checks passed on c2e1969b. The independent iRC11
  job passed on ba5574b0. Neither result qualifies later revisions.
- The local recovery scan now supplies the loop guard after withdrawal.
  The projection of a live slot through the actual batch operations
  passed 54 temporal-client checks and a skipped-drain control. This
  still requires a terminal arrival and fair local service.

## 2026-12-26 — Remote notification and recovery evidence

- A checks live observer and guard rights through dispatch and reader
  retirement. B connects mask and FIFO ownership to weak atomics.
  C checks shutdown sweeps, stale observations and producer rollback.
- Local and compact tasks release signal locks before notification.
  [Matched remote handoffs](recycler.md#remote-publication-through-join)
  identified and addressed the borrowed wake allocation regression.
  Four park Loom checks and seven strict Miri cases passed. This does
  not close migration, allocator or general fairness obligations.
- D completed [8,697 fault waves](soak.md#repeated-fault-timing)
  on f673b544. The newer recovery loop is being tested separately.
- Independent visibility and storage controls now run concurrently.
  Both passed locally on the a2e04df8 proof inputs in 481 seconds.
  The previous weak-memory CI job on c2e1969b also passed.

## 2026-12-26 — Recovery diagnostics and safety inventory

- Stable CI on ba12c3a5 caught a stale lexical entry after moving
  Box reconstruction into the shared non-null branch. The destructive
  exchange and Box provenance contract are unchanged. All 28 safety
  entries, 352 default tests, doctests and examples passed on local
  replay after correction.
- Recovery details distinguish failed thread creation, returned work
  and dedicated reaping. Monitor counts are diagnostic only. The
  updated retirement client passed 35 checks. Kernel tests are separate.

## 2026-12-26 — Admission, reuse and physical drain

- A tracks reader retirement and semaphore delivery, including a
  rollback that merges a notification. B composes the mask, FIFO
  and slot ledger through both seals. Permanent emptiness still
  depends on service of outstanding reservations and claims.
- C saves eight bytes per ticket slot. [Startup and warm data](https://github.com/mkusaka/ritsu/blob/38ba38c9/docs/ticket-executor.md)
  include the noisy retained-capture timings. The new reuse proof and
  controls check that an escaped signal cannot be reset.
- D connects the weak gate to owned buffer dispatch. The 51 checks
  keep actual failed observations as a separate premise. Loom now
  exercises coherent backup and scan snapshots. This fixes the
  unused macro failure in the models job on fae7c610.

## 2026-12-26 — Ordered notifications, close and reply ownership

- A verifies source order and conditional fair service for listener
  and channel batches, including the individual observer identities.
- B connects the packed FIFO to two concurrent closers and checks
  mask observations across reservations. The earlier checkout control
  hit the solver limit on fae7c610. The smaller claim_published check
  in 84cce13b rejects the mutation directly.
- C relates priority scans to victim selection and a decreasing pass
  rank. The theorem assumes opportunities for service.
- D verified 57 weak-memory checks through file reply publication and
  a unique owner witness. The lost-reply control fails at the terminal
  frontier. OS ownership and actual failed-CAS observations remain open.

## 2026-12-27 — Reuse and disconnected ownership

- A links detached listener tickets to the shared batch traversal.
  The proof requires total callback and secondary disposal contracts.
- B checks that a stale empty observation alone cannot establish a
  current empty word. The combined queue verifier includes each prior
  positive client and keeps isolated mutation checks.
- C connects withdrawal to immediate seat reuse. The new test checks
  both embedded and distinct signals, including stale wake after shutdown.
- D links 70 weak checks through disconnection, generation matching
  and permission return. An unarmed drain fails the retirement contract.
  The SC proof uses the same history and still checks raw deallocation.
- The integrated stable run passed 402 tests and both Loom suites
  passed 45 and 146 tests. Native execution remains a separate CI gate.

## 2026-12-27 — Observer generations and recovery timing

The eight regular checks on 09092773 passed. The local weak suite
on 84cce13b completed in 12m14s including the narrowed checkout control.

- A now checks overlapping registration generations. Negative controls
  cover leaked receipts and lost secondary failure disposal.
- B checks when a full observation can still justify rejecting a push.
  Concurrent interference is distinct from an exclusive current word.
- C shares the locked resolution and withdrawal bodies with the
  worker proof and the Loom projection.
- D separates delayed data from lost data in the six-lane Linux fixture.
  The local sandbox cannot establish strict native behavior. The
  workflow validates the report and checks dedicated and fallback
  ownership independently.

## 2026-12-27 — Bounded wait and recovery evidence

- A checks one-shot cancellation, reentry and failure interpretation
  under the session projection. Independent recovery is required if
  a callback fails to wake its observer.
- B connects historical queue capacity to failed-CAS retries. Actual
  returned bytes still require the separate observation relation.
- C checks the stored task address through an in-place clear with
  exclusive permission. Pin projection and destructor unwind remain open.
- D links the gate and generation to multiple scans. The 76 weak checks
  reject accepting a marker before it was consumed. The temporal job
  on d80c1787 omitted the extracted completion client in a temporary
  buffer fixture. The fixture now copies it alongside the ring proof.
- [Native endurance](soak.md) passed the two-hour series check with
  51,112,200 file operations. The second four-lane fault run passed
  with 34,780 requests and a 207 ms wave p99. Neither result covers
  the later six-lane delayed CQE fixture.
- Integrated local testing passed 403 stable, 358 Ohm and 191 Loom tests.

## 2026-12-27 — Raw retirement and bounded stream copy

- A adds exclusive endpoint receipts. After budget admission, SPSC
  operations and MPSC receives need readiness and fair polling without
  finite barging. Shared endpoints still require interference bounds.
  Delayed notifications hold independent rights until callback retirement.
- B connects the seven placement cells to checked typed recovery and
  rejected placement rollback. The weak pointer events and their
  correspondence to actual exchanges remain explicit premises.
- C links in-place payload retirement to actual weak Release decrements
  and last-owner Acquire fences, including deferred weak reclamation.
  The counter history and the standard Arc implementation remain trusted.
- D now carries the same initialized raw allocation witness from gate
  admission to repeated reaper scans. The weak verifier passed 80 checks.
  The bounded stream copy checks reject sending a buffered suffix beyond
  the requested target. A TCP test reads the next delimiter before EOF.
  Both cancellation and short-frame tests passed strict Tree Borrows Miri.
- The local integrated weak checks on d80c1787 passed. After a reporting
  failure during disk pressure the full Loom rerun passed 45 and 147 tests.

## 2026-12-27 — Active CQ service and pool publication

- A exercises stale blocking grants and aligns Parker atomics with
  the executable projection. External scheduler service remains assumed.
- B links both queue frontiers to seven physical cells and a fair
  drain. The physical clients still require exclusive access at teardown.
- C connects a pending poll, abort and later receive to the temporal
  service relation. An escaped reference still requires eventual release.
- D derives the timeout rank from claimed CQEs and occupancy. The
  pool cut checks clearing and reinsertion before returning a permit.
  A process-local descriptor limit checks EMFILE. Strict native
  recovery under that limit still needs the Linux CI result.
- The previous revision passed all eight regular checks and macOS.
  The integrated local build passed 408 stable, 362 Ohm, 45 memory
  Loom and 148 runtime Loom tests. The worker and queue weak clients
  passed 513 and 267 checks respectively. All-feature Clippy, TCB,
  rustdoc and strict Miri on reordered completion accounting passed.

## Writer service, teardown and bounded transfers

- A93–95 connect the shared parker operations and mutex service view
  to their proof clients. B133–138 frame unrelated queue cells through
  reclamation and exercise physical teardown over 128 survivor subsets.
- D87 checks terminal loss through raw retirement and permit return in
  iRC11 (100 checks). Head eligibility still comes from the SC ledger.
  The bounded copy loop now reuses the write boundary across short writes.
  Median sample p50 fell from 6,319.5 to 5,828 ns on the 251-byte case,
  still above smol at 4,922.5 ns. See io.md for sampling limits.
- bf320eb6 passed all eight checks including 76 Linux ring tests with
  actual descriptor exhaustion. Local integration passed 410 stable,
  364 Ohm, 46 memory and 148 runtime Loom tests, Clippy, TCB and docs.
  Three bounded-copy tests passed strict-provenance Tree Borrows Miri.

## Handoff and ownership across cancellation

- A96–98 connect FIFO writer selection, refreshed observers and the
  reader ledger through cancellation and a final exclusive mutation.
  The temporal drain client passed 164 checks.
- B139–141 follow the sealed publication history through FIFO selection
  and final disposal. Delivery and rollback have distinct debt decreases
  across intermediate machine states. The iRC11 client passed 287 checks.
- C94 proves the sparse scan cannot skip the target under its occupancy
  invariant. The integration script now rejects an empty summary for a
  busy region. Concurrent visibility is a separate obligation.
- D88 adds a native Linux allocation comparison for startup, first read
  and a burst, counting through owner join. Local Clippy passed with the
  native feature. Real ring samples require Linux CI.
- Local integration passed 413 stable, 365 Ohm, 46 memory and 148
  runtime Loom tests, temporal and E2E controls, Clippy, TCB and docs.

## Mixed failures and demand-sized staging

- A99–100 cover cancellation inside a detached final-reader callback
  and distinguish service inputs from unrelated events. B142–143
  connect drain receipt to physical ownership exclusion and check a
  late publication after sealing.
- C93–95 retain the ticket executor's existing ownership route. A
  borrowed alternative cost 1.38 times as much on the repeated two-worker
  inline workload despite its isolated gain. The weak scan checks the
  synchronized target word. See ticket-executor.md for the decision.
- D89–91 allocate batch storage on demand. The shared preparation step
  composes with frozen-prefix recovery (53 Verus checks), with a negative
  control for slot-zero reuse. Sparse growth, cancellations and reverse
  completion passed strict Tree Borrows Miri with file access enabled.
  Native allocation results are still pending.
- The six-lane 30-minute Linux run verified 52,164 writes and stable
  endpoint FD and thread counts. See soak.md for class maxima and limits.
  d99b3e26 passed all eight checks. Local integration passed 414 stable,
  367 Ohm, 46 memory and 148 runtime Loom tests, Clippy, TCB, rustdoc,
  temporal and ring controls.

## Sealed retries and real descriptor pressure

- A101 checks guard restoration and exclusive access. B144–145
  bound failed strong CAS attempts under a sealed FIFO history and
  account for refreshing the expected word. C96–98 connect target
  dequeue and stale observers through final release. The integrated
  worker client passed 521 iRC11 checks.
- D92 runs repeated descriptor exhaustion in a separate process
  alongside mixed fault injection. The report rejects short samples,
  positive idle FD growth and thread leaks. The local ring is unavailable,
  so the Linux pressure result remains open.
- Local checks passed 415 stable, 368 Ohm, 46 memory and 148 runtime
  Loom tests, TCB, rustdoc and Clippy. The pre-change native comparison
  on 76710a39 measured 45,951 bytes at idle with capacity 256.

## Exact slot ownership at completion

- A102 covers the reentrant retirement of a refreshed observer. B146–148
  use production slot operations for an iRC11 create, write, read and
  destruction path. C99–100 check observer release with an escaped wake
  and the partition of worker capacity.
- D93–94 connect receipt, raw release and duplicate rejection to the last
  staged write, with 57 Verus checks. Twelve owner tests passed Miri
  with strict provenance and Tree Borrows. Miri uses synthetic events
  with file access enabled. Linux CI supplies real kernel completions.
- The d99b3e26 parallel weak run passed both suites including 513 worker,
  280 boxed queue and 100 credit checks. All eight regular checks passed
  on 76710a39. Integrated local checks passed 416 stable, 369 Ohm, 46
  memory and 148 runtime Loom tests, Clippy, temporal, TCB and docs.

## Conditional lock admission and recovery accounting

- A103–105 avoid taking a permit on a blocked try_write and check
  cancellation and rollback against the selected FIFO prefix. B149–155
  share the packed transport projection and carry acquired cell views
  through all three removal policies. C101–106 share sparse selection
  with the worker and preserve a paused publication across two bursts.
- D95–96 check all 256 slots of the last usable generation, including
  reversed and duplicate receipts. Exhausting the tag space returns
  every unstarted loan. The narrowed callback precondition passed 58
  Verus checks. A smaller fixture passed strict Miri.
- The 6a322907 Linux job passed 78 tests. One real EMFILE recovery
  took 206 ms with six idle descriptors before and after. Startup
  allocation fell at high capacity but timing is unresolved across
  runners. See uring.md and perf/ring-start.csv. The paired benchmark
  builds its eager control in a temporary source tree.
- Local integration passed 419 stable, 371 Ohm, 46 memory and 150
  runtime Loom tests, Clippy, rustdoc, TCB, E2E and sync controls.

## Frozen debt, active callbacks and worker exclusion

- A106 requires registered callbacks in mutex, semaphore, notification
  and inventory tickets. B156–158 frame inline slot release with the
  preserved word archive. C107–109 derive exclusion from physical
  same-word gaps and the positions removed by FIFO draining.
- D97–98 hold a real completion across disconnection with a second
  unentered write. The Linux test covers both reaper paths. Its native
  result is pending. The temporal client passed 71 checks and rejected
  erasing the outstanding inventory on expiration. Progress still
  depends on receiving terminal evidence.
- Integrated checks passed 420 stable, 372 Ohm, 46 memory and 151
  runtime Loom tests, temporal, buffer and synchronization controls,
  Clippy, TCB and rustdoc.

## Burst policy, callbacks and producer leases

- A107 makes registration mandatory in channel, barrier and group
  queues. B159–162 connect close, dispatch, retry and rollback with
  physical inline slot leases. C109 retains the physical drain frame
  from the previous snapshot.
- D99 restores eager allocation as the default. On the same host the
  median 32-read startup burst took 165,584.5 ns eager and 184,328 ns
  on demand. Both orderings favored eager. Sparse users can select
  Staging::OnDemand, including with a stall timeout. The comparison
  now alternates both policies in the same binary.
- Integrated checks passed 420 stable, 372 Ohm, 46 memory and 151
  runtime Loom tests, TCB, Clippy and rustdoc. The earlier a86e2ec0
  snapshot passed all top-level local Verus proof clients.

## Observing owner completion

- A108 transfers the registered callback argument to guard ownership.
  B163–164 share a seven-cell terminal bijection. C110 distinguishes
  receipts from different generations of the same packed word.
- D100 publishes a stable result on native owner exit. An asynchronous
  drain waits separately for frozen recovery. The owner client passed
  37 checks and rejected an overwritten result. Two monitor tests passed
  strict Miri. The Linux integration test still requires CI.
- 422 stable, 372 Ohm, 46 memory and 152 runtime Loom tests passed with
  Clippy, TCB, temporal, sync, E2E and rustdoc checks.

## Cross-backend file drain

- A109 extends the selected callback argument to free and reserved
  signal credits. B165 shares the historical capacity bound between
  inline and boxed transports. C111–114 decode ordered foreign
  activity and exercise full-word reuse across three generations.
- D101 adds asynchronous drain to the common file driver, preserving
  synchronous join and manual semantics. The latch client passed
  33 Verus checks and rejected a duplicate worker exit. Strict Miri
  passed the worker unwind test. Loom checks failure visibility.
- Integrated checks passed 426 stable, 376 Ohm, 46 memory and 153
  runtime Loom tests, E2E, synchronization controls, rustdoc, TCB
  and Clippy. The alternating native startup results are recorded
  in perf/ring-alternating.csv and uring.md.

## Ordered recovery observation and checked buffer inventory

- A110 links aligned, cleared storage, live permits and registered
  callbacks. B166–168 account for failed admissions after closure,
  stable queue state and exclusive destructor inputs. C115–117 derive
  predecessor identities and the six-entry bound from a fixed roster.
- D102–103 test expiry with another live drain observer under Miri.
  The two-phase progress client passed 85 checks and rejects reopening
  owner service. Its second phase permits any finite callback prefix.
- Local integration passed 427 stable, 377 Ohm, 46 memory and 153
  runtime Loom tests, temporal, ring and buffer controls, Clippy, TCB
  and rustdoc. The a86e2ec0 weak clients passed 541 worker, 293 boxed
  queue and 186 inline checks.

## Timed candidates and typed slot return

- A111 relates oldest-live ticket selection to held capacity. B169–170
  trace a typed inline input through publication, immediate dispatch
  and empty teardown. C118–119 connect an installed worker to the
  synchronized queue observation and its initial receive attempt.
- D104 adds ordered TCP candidates, host resolution on the caller's
  file pool and absolute deadlines. The shared attempt and timeout
  client passed 17 checks, and a loopback test exercised refusal,
  fallback, first success, DNS pool dispatch and deadline ties.
- Integrated checks passed 429 stable, 379 Ohm, 46 memory and 153
  runtime Loom tests, TCB, Clippy and rustdoc. Strict Linux on
  6c429aff passed 86 tests, including delayed prefix retirement
  with an unentered suffix. The a86e2ec0 weak run passed both suites.

## Unwind cleanup and receiver retry

- A112 isolates callback panics during unwinding in the atomic waker
  and detached waiter paths. B171–172 track interrupted private slot
  ownership and exclusive teardown. C120–121 separate the conditional
  13-attempt service rank from the single-receiver append argument.
- D105–106 protect readiness repoll cleanup during unwind. Seven edge
  checks cover the shared refresh decision and the pointer client.
  The stale parking control failed as intended. Four focused tests
  passed strict-provenance Tree Borrows Miri.
- Local checks passed 431 stable, 380 Ohm, 46 memory and 153 runtime
  Loom tests, Clippy, rustdoc and the TCB check.

## Ordered retirement and cyclic service

- A113 shares the unwind decision for single observers. B173–174
  preserve the value or private repair debt across interruptions and
  bound retry consumption. C122–124 project physical probe outcomes to
  the search rank and charge intervening words in the cursor tour.
  The positive weak worker client passed 587 checks, the temporal
  tour 11. These are conditional on the stated service assumptions.
- D107 runs the production candidate loop with injected pending futures.
  Both timeout cleanup before retry and outer cancellation passed Miri
  with strict provenance and thread leak checks. The fixtures explicitly
  shut down the idle timer after use.
- Integrated checks passed 433 stable, 382 Ohm, 46 memory and 153
  runtime Loom tests, Clippy, TCB and rustdoc.
- The [30-minute pressure job](https://github.com/mkusaka/ritsu/actions/runs/52001757334/job/160783414100)
  passed 8,711 mixed waves and 8,721 real EMFILE recoveries in a
  concurrent child. Endpoint counts were six descriptors and two
  threads in each process, unchanged. See [scope and maxima](soak.md#sustained-descriptor-exhaustion).

## Physical mutex service, slot leases and recovery pressure

- A114 composes physical mutex observer, guard and callback transitions
  with fair unlock, forward and repoll assumptions. B175 separates
  private leased swaps from public CAS and checks the lease view.
  The two-pair shared-host comparison regressed from 2840 to 3017 ns
  per transfer while one and four improved. Repeat under isolation.
- C125–126 add the physical sparse cursor projection and the finite
  Pending service client. The iRC11 tour passed 597 checks. The
  earlier full verification run on fc641928 passed 6,439 checks across
  153 clients, with eight CI jobs green on 46959d2d.
- D108 embeds the file worker latch, saving one allocation and 16
  bytes in both measured sizes. D109 links the timeout and retry
  decisions to a fair service argument. D110 adds paired recovery
  under one descriptor limit. Only the earlier separate-process
  pressure result is established here.
- Local checks passed 435 stable, 384 Ohm, 47 memory and 153 runtime
  Loom tests, E2E and synchronization controls, TCB, Clippy and rustdoc.

## Recurring service and callback safety

- A115 checks a selected mutex ticket before cloning a replacement.
  A pinned handoff experiment improved four spurious polls from 89.74
  to 76.53 ns. Replacing the observer cost 67.06 ns versus 62.98 ns.
  Keep that case in the benchmark. B176–180 verify typed delivery and
  closed FIFO and mask retry suffixes. Both weak suites passed locally
  on the earlier D103 snapshot.
- C127–134 tie an abort-pending worker to service, recurring epochs and
  a terminal cut. The cumulative iRC11 client passed 613 checks. Epoch
  progress assumes fair worker service and the stated trace premises.
- D111–112 guard every asynchronous drain poll, including migration to
  a blocking worker or a reentrant buffer callback on the native reaper.
  Eight Miri tests, the shared guard contract, its inversion control
  and the Loom drainer identity check passed. Low-level monitor users
  must avoid synchronously blocking the recovery thread.
- Local checks passed 439 stable, 386 Ohm, 47 memory and 156 runtime
  Loom tests, E2E and synchronization controls, Clippy, TCB and rustdoc.
  All eight CI checks passed on fc641928.

## 2026-12-27 — macOS kqueue readiness

- D replaces the linear poll scan with one edge-triggered registration per
  descriptor. [Measurements](io.md#macos-readiness) show latency no longer
  growing with idle connections. Three macOS runs passed 378 tests and the
  inline-readiness build passed 331. Linux production code is unchanged.
- The new driver adds one unsafe kevent call. It has native tests but no
  proof. The shared poll proofs now cover only the retained fixture.
- [Current priorities](plan.md#current-priorities) put panic reporting and
  rejected future ownership ahead of new proofs and backends.

## Physical service and paired descriptor retirement

- A116 checks transitions from concrete mutex ownership, observer
  and predecessor inputs. B181–185 verify provisional weak upgrades,
  gate exclusion, nested destruction and anchor retirement under the
  mutex and view premises. C135–137 separate publisher and owner
  service from join observation and account for escaped waker clones.
- D113–115 add bounded peer shutdown for TCP and Unix streams, with
  five shared and trace checks. A zero-byte probe mutant was rejected.
  The descriptor and loan client passed 122 checks, including imported
  clients. Its premature retirement mutant failed as intended. Fourteen
  synthetic owner tests passed strict Tree Borrows Miri.
- Local checks passed 442 stable, 389 Ohm, 47 memory and 156 runtime
  Loom tests, synchronization, buffer and temporal controls, Clippy,
  TCB and rustdoc. All eight checks passed on 2f11af08. The paired
  pressure run on 7c1d9d66 is tracked independently.

## Worker completion and independent progress

- A117 separates predecessor, release, callback and target service
  for the registered mutex. B186–190 connect physical weak construction,
  retained upgrades and reentrant teardown. C138–140 retain old storage
  permissions across replacement and delayed cancellation.
- D116–119 share the worker latch with the blocking pool and filesystem.
  A panicking queued sender cannot interrupt closure. The common exit
  sequence also runs in Loom. The iRC11 client passed 52 checks and
  rejected dropping the latch view. The mutex view handoff is assumed.
  The [cold shutdown comparison](fs.md#cold-one-job-comparison) records
  raw samples and notes the different runtime construction scopes.
- Local checks passed 445 stable, 392 Ohm, 47 memory and 156 runtime
  Loom tests, targeted Miri, Clippy, TCB, rustdoc, temporal and sync
  controls. The D115 tree passed 6,588 Verus checks over 156 clients.
  Both local weak suites passed for D107. All eight checks passed on
  7c1d9d66. Native endurance is a separate job.
- Fixed the BoxQueue coverage check after a shared script edit caused
  it to request the inline mask proof. The two clients use distinct
  roots. The earlier D112 storage suite stopped at this check.

## Shared admission and recovery

- A118 extends independent service to registered credits. B191–192
  check repeated physical upgrades with the same production clone
  order. C141–143 share worker cleanup with the SC and iRC11 clients.
- D120–122 add RingBudget. The debit and refund body and competing
  reservation passed five checks. Miri passed four lifecycle tests.
  Loom interleaved a replacement with exit and terminal recovery.
  Native setup and notification delivery are separate Linux checks.
- Local integration passed 452 stable, 394 Ohm, 47 memory and 157
  runtime Loom tests, temporal and E2E controls, Clippy and rustdoc
  before integrating the concurrent kqueue and workspace updates.

## 2026-12-27 — Reentrant retirement, parked workers and recovery

- Integrated upstream kqueue, workflow quoting and workspace changes.
  The first weak-memory sweep exposed a stale tuple shape in strong_retire.
  The corrected owner and callback path passed 67 checks at that root.
  The broader mutation sweep is a separate gate.
- A119–120 connect permit peer service and local writer retirement.
  C144–148 distinguish genuine parked intervals from demanded epochs.
  These results still assume service for enabled work.
- D123–124 bind mixed recovery losses to an outstanding-flight scan.
  Settlement controls reject ignoring a live flight. The parallel Linux
  descriptor-pressure soak remains a separate check.
- Local integration passed 454 stable, 396 Ohm, 47 memory Loom and 157
  runtime Loom tests, Clippy, rustdoc and ring and synchronization controls.
- The new worker_tcp comparison completed 81 rows on a loaded Linux guest.
  Fixed and embedded medians were 30.81 and 30.96 microseconds. Split
  Tokio rose from 26.36 to 32.31 microseconds with a dedicated I/O thread.
  Shared Tokio reached 4.97 microseconds with migration allowed. The
  distinction matters for placement. Quiet-host replication remains open.

## 2026-12-27 — Paired pressure and integration with the concurrent API work

- [Native recovery](soak.md#paired-same-process-descriptor-pressure)
  passed 8,697 six-lane waves and 8,697 pairs under descriptor exhaustion
  in 30 minutes. Both processes ended at six descriptors and two threads.
  The last occupied flight now connects descriptor and loan ownership to
  the slot reservation. The shared proof passed 166 checks. It assumes the
  last occupied slot is accurately identified.
- The isolated storage sweep passed 182 negative controls. The later
  physical anchor suite passed 19, covering denied upgrades before final
  release. The worker proof now composes pair resolution and withdrawal.
- [Wake storage](https://github.com/mkusaka/ritsu/blob/be98496f/docs/wake-limits.md) has 1,760 samples on the fixed-placement
  revision. Measure placement separately before promotion. The Linux
  sampling job now reports host noise, raw rows and medians.
- A local integration of typed join failures, rejected futures, capacity
  waits and an HTTP example was tested separately. These APIs overlap
  Group L's active paths. This revision keeps main's existing API and
  records no acceptance credit for the local variants.
- The source inventory counts conditional files before expansion. At the
  integration base, ritsu has 200 macro definitions and 127 includes,
  verus-async 15 and 8, verus-memory 66 and 47, ritsu-macros zero of each.

## 2026-12-27 — Linux worker controls

The [isolated job](io.md#linux-placement-decision) passed the low-noise
screen. Separating the Tokio driver from fixed endpoints increased the
median by 13.61 µs, while the Ritsu layout spread was 0.66 µs. Test
worker-driven readiness next. No scheduler default changed. The baseline
with entry point attributes passed 461 stable, 403 Ohm, 48 storage Loom
and 157 runtime Loom cases. The CI comparison, weak-memory checks and
cross-platform checks are separate gates.

## 2026-12-27 — Broadcast reclamation and opt-in diagnostics

- Broadcast history now follows reader frontiers, including receiver
  abandonment. Three initially failing regressions now pass, alongside
  five earlier cases, two Loom tests and the shared frontier proof.
  This does not prove all concurrent receiver histories.
- [Diagnostics](diagnostics.md) add six opt-in counters and a named
  future wrapper. Five tests cover lifecycle and callback failures.
  Disabled LLVM output contained no diagnostics symbols. A whole-runtime
  task dump remains open.
- The merged snapshot passed 469 stable, 406 Ohm, 48 memory Loom and
  158 runtime Loom tests, Clippy and rustdoc. Raw TCP samples and the
  measured placement decision are linked above.

## 2026-12-27 — Registry reuse, reader progress and placement controls

- [Registry transitions](io.md#registration-proof-boundary) passed 20
  Verus checks. Both a stale routing mutation and a leaked reservation
  failed as expected. Linux and macOS now share checked table operations.
  The kqueue path attempts cleanup even when a change failed without
  returning both receipts. Kernel behavior and Weak upgrades are trusted.
- [Broadcast retention](../perf/broadcast-retention.csv) tracks cold
  storage separately from steady operation. Capacity one now reserves
  just one entry at first send. Writer service uses per-reader fairness.
- [Bounded LIFO](../perf/wake-order.md) reduced pair latency but increased
  background dispatch delay. Keep FIFO. The [started-job skew experiment](../perf/started-skew.md)
  found a real cost for pinned jobs. Moving them requires a separate
  wake and pinning argument.
- Before the concurrent HTTP and combinator integration, 470 stable,
  407 Ohm, 48 storage Loom and 159 runtime Loom cases passed, plus Clippy,
  rustdoc, six readiness interleavings tests and the comparison checks.
  The earlier combined iRC11 sweep completed both suites successfully.
- After integrating HTTP and combinators, 571 stable and 508 Ohm tests
  passed with Clippy and rustdoc. The stream cancellation test now pins
  its local future on the stack to meet the warning gate.

## 2026-12-27 — Ownership induction and HTTP integration

- The [worker invariant](worker-induction.md) covers arbitrary finite
  interleavings at locked admission, transfer, execution, cancellation
  and exit cuts. It assumes a serialized transfer. Atomic lane publication
  and user poll termination need separate arguments.
- A weak retain between a losing unlocked probe and the locked final debit
  preserves the surviving owner. The iRC11 cycle passed 87 checks. The
  21 Strong negative controls and the concurrent storage case passed.
- HTTP now checks cumulative extension length and validates the connection
  field before output. Both regression cases failed before correction.
  The [framing proof boundary](http-framing.md) separates these tests
  from the subsequent executable proof.
- The snapshot passed 574 stable, 511 Ohm, 49 memory Loom and 159 runtime
  Loom tests with Clippy and rustdoc. The [native macOS run](https://github.com/mkusaka/ritsu/actions/runs/52011753745/job/160815520358)
  passed after the filter rollback and token changes.

## 2026-12-27 — Parked epoll baseline

- Added the [endpoint-only experiment](io.md#parked-endpoint-experiment).
  The local 27-row run passed rotation and ordering checks but failed the
  idle criterion. Its medians were 41.07 µs shared, 41.13 µs dedicated
  and 22.23 µs parked. No application task uses the private wait loop.
- The native event dispatch path is shared by the benchmark and the
  production driver. Workspace gates passed 575 stable, 512 Ohm, 49
  memory Loom and 159 runtime Loom cases, Clippy and rustdoc.

## 2026-12-27 — Low-noise repeat and executable framing

- [Parked epoll](io.md#parked-endpoint-experiment) reduced the median
  from 56.32 to 33.73 µs with private reactors on both sides. These
  measurements exclude the experimental external-wake extension.
- The shared [HTTP framing decisions](http-framing.md) passed 21 checks
  and rejected four mutations. Host parsing and I/O remain external.
- Reviewed and refreshed the [coverage inventory](proof-coverage.md).
  The portable poll fixture and optional readiness optimizations are now
  distinguished from default runtime behavior in the ledger.
- The pre-Windows-update snapshot passed 576 stable, 513 Ohm, 49 memory
  Loom and 159 runtime Loom tests, plus Clippy and rustdoc.

### Interruptible worker experiment and future service boundaries

- A worker driving a single root now has a test-only interrupt path for
  timers and external wakes. Escaped wakers hold weak references. The
  existing placement timings exclude this mode.
- Added HTTP head scanning checks and finite strong-owner pulse proofs.
  The future service checks cover six temporal and fifteen iRC11 results,
  with source-order guards. The guards do not establish refinement of the
  full Rust future. Both models and the test-only interrupt are recorded
  separately in the coverage gaps.
- Before the parallel TLS and process update, passed 577 stable, 514 Ohm, 49 memory Loom and 162 runtime Loom tests,
  Clippy, rustdoc, temporal and synchronization controls. The refreshed
  coverage inventory checks 176 shared bodies and 372 proof roots.

### Descriptor retirement, worker service and protocol boundaries

- Verus checked 21 registry results. The actual macOS rollback and drop
  paths invoke the same deletion hook. Mutating either side of that call
  failed its precondition. Successful kernel deletion remains an assumption.
- A self-waking single root starved a subscribed socket in the Linux
  experiment. A nonblocking dispatch after 32 polls fixes the reproducer.
  The four-mode sampler checks all 48 observations and rejects a missing
  or mislabeled row. This remains outside the default driver.
- The HTTP scanner and payload checks passed 41 Verus results and eight
  mutations. Strong resume passed 64 iRC11 results. The worker induction
  passed 131 Verus results and rejected duplicate leases. See
  [the induction notes](worker-induction.md) for assumed physical cuts.
- The integrated suite passed 637 stable, 552 Ohm, 49 memory Loom and
  162 runtime Loom tests and rustdoc. After the starvation correction
  Clippy and all three parked tests passed on the targeted rerun
  (Clippy on stable, tests on stable and Ohm).

### Shared return protocol and pre-poll I/O fallback

- Replaced the rescue store with a release exchange. A first drain
  avoids arming for credits already visible. This preserves a dense gate
  history. The [matched measurements](storage.md) show 8.89 to 6.65 ns
  with a return on every attempt. No handoff speedup is claimed.
- Shared the actual rescan and return operations with iRC11 (14 and 52
  verification results). Four direct coverage gaps closed. The OS wake
  and eventual worker service remain separate obligations.
- Shared the HTTP integer encoder with its proof. All 54 results and ten
  controls passed. Added [Linux measurements](io.md#parked-endpoint-experiment)
  and tested shared fallback before constructing the root. The
  [macOS job](https://github.com/mkusaka/ritsu/actions/runs/52013462466/job/160820980621)
  passed with the shared retirement hook.
- With the parallel timer changes and before the isolated stdio test
  serialization, 659 stable, 560 Ohm, 49 memory Loom and 163 runtime
  Loom tests passed, along with Clippy and rustdoc. Coverage checked
  178 shared bodies and 376 proof roots.

### Physical worker claims and writer service

- The atomic worker client now carries an affine claim from the mask CAS
  through slot consumption, shutdown reconciliation and publication
  rollback. Physical slot identity and observation premises remain
  explicit. Unique return-credit publication passed 58 iRC11 results.
- The writer proof composes queue enrollment, drain, reservation and
  notification under stated service assumptions. The interrupt swap
  and remote signal decision passed 14 iRC11 results. Reversing the
  local test failed its postcondition. The fixture is still test-only.
- Before upstream stdio test edits, passed 659 stable and 560 Ohm tests,
  49 memory and 164 runtime Loom tests, Clippy and rustdoc. Coverage
  checks 178 shared bodies and 378 proof roots. Both interrupt macros
  remain listed as having no production consumer.

### Local FIFO placement and admission accounting

- Added the local FIFO to the interruptible worker experiment. A separate
  mixed workload drives four concurrent tasks. The sampler accepted all
  fifty rows in ten balanced rotations locally. Production queue waiting
  still uses the condition variable.
- The admission increment shares a body with the worker credit proof
  (61 iRC11 results). Destination selection and insertion remain outside
  that body. The [child process check](process-proof.md) projects wait,
  kill and orphan retention, with seven results and three controls.
  The coverage script records the process template as lacking a direct
  source include. Its source projection is checked by the E2E script.
- Passed 660 stable, 561 Ohm, 49 memory and 164 runtime Loom tests,
  Clippy and rustdoc. Coverage checks 178 shared bodies and 379 roots.

### Native subscriptions and listener delivery

- The [loop projection](readiness-loop.md) and default event storage
  passed 43 Verus results including their dependencies and rejected
  three mutants. Listener identity service passed 184 results. The
  preexisting channel subscription proof remains a distinct root.
- The conditional peer-visit bound and finite credit lifecycle passed
  500 and 63 iRC11 results respectively. The earlier combined weak
  suite completed both partitions. This does not cover later additions.
- The five-way [Linux repeat](io.md#parked-endpoint-experiment) placed
  local FIFO at 23.23 µs p50 and dedicated at 38.97 µs. The two
  comparisons on this host passed their respective noise screens.
- With the upstream WebSocket addition the integrated run passed 697
  stable, 598 Ohm, 49 memory Loom and 164 runtime Loom tests, Clippy and
  rustdoc. The subsequent WebSocket port transfer extraction passed 37
  tests on each compiler and four Verus results. The writer and current
  chunk survive an arbitrary number of failed acquisitions and a return.
  The mutex, notification delivery and actual write count are premises.
  Coverage checks 179 shared bodies and 382 roots.

### Shared Strong operands and receipt service

- The reference-counted allocation now selects the same raw owner for
  the decrement and terminal disposition. Retain and fast release share
  CAS inputs and orderings. The raw SC proof passed 15 results, the weak
  cycle 93 and failed-observation replay 66. The [storage log](storage.md)
  lists both Miri borrow models, Loom and the remaining wrapper assumption.
- Added per-receipt callback service and a conditional owner visit bound.
  Fair notification and physical capacity remain premises.
- Before the parallel builder and spawn API merge, 697 stable, 598 Ohm,
  49 memory Loom and 164 runtime Loom tests passed with Clippy and rustdoc.
  After the merge the coverage ledger flags the new vacancy protocol and
  inline rejected-future reclamation. Run the integration suite again
  against the new API before treating it as validated.

### Recheck after the runtime API merge

- Replaced two heap pins in the waiting-spawn test following Clippy.
  Passed 717 stable, 618 Ohm, 49 memory Loom and 169 runtime Loom
  tests, Clippy and rustdoc with the merged API. The coverage ledger
  checks 180 shared bodies and 382 roots.
- The io_uring enter decision now shares an executable body with Verus
  and Loom. The ring proof passed 36 results and rejected unconditional
  reentry. See [the marker contract](uring.md#marker-enter-permission).
  The previous 30-minute soak predates this extraction.
- Checked the actual busy-turn driver against the merged worker code.
  The drive projection passed 15 results and two controls. BoxQueue
  pointer exchange passed both Miri borrow models and the physical
  weak-memory client. Pointer-to-view correspondence remains trusted.

### Admission wait and unstarted future recovery

- Integrated the [waiting spawn projection](vacancy-proof.md). It passed
  12 Verus results and three controls. Sequentially consistent fence
  semantics remain a premise. Run the projection scripts for process and
  vacancy in the proof gate so templates are always populated before use.
- The inline runner shares its freshness test and guarded body take with
  Verus and Loom. The inline proof passed 187 results. Removing the guard
  failed verification. The rejected-future test passed strict-provenance
  Miri with both borrow models. The exclusive runner, stable Arc, dynamic
  type and pin projection still require review. The returned body proof
  tracks a logical option, not the allocation address across polling.
- The queue CAS and physical Strong interference clients are described
  in [storage](storage.md). Stable passed 717 tests, Ohm 618, memory Loom
  49 and runtime Loom 170. Coverage checks 180 bodies and 384 roots.
  Vacancy is projected from source, so it is still listed as lacking a
  direct include. The coverage report also lists its unexpanded template.
- The recovery workflow now requires native marker and unentered-suffix
  checks before the thirty-minute pressure run. No new soak result is
  claimed here.

### Unobserved panic handling and HTTP load

- Reproduced a panic escaping cancellation of join_all after partial
  collection. Disposal now isolates each unobserved result. The regression
  includes three hostile destructors on every worker layout. The
  [ownership check](join-payload.md) passed 53 results and three controls.
  Also reproduced a locked payload during reentrant formatting. String
  panic text is copied before invoking an arbitrary formatter.
- The integrated run before those last fixes passed 718 stable, 619 Ohm,
  49 memory and 170 runtime Loom tests plus Clippy and rustdoc. The
  affected worker, runtime, spawn and join suites passed 43 tests on both
  compilers. The formatting regression also passed on both. Coverage
  checks 180 shared bodies and 386 roots.
- Producer rollback now models typed recovery at the inline gate. The
  corresponding weak client passed 471 results. See [the HTTP load
  record](soak.md#local-http-verification-load) for six million verified
  responses and the remaining memory question.

### Closing the lease and cancellation gaps

- Applied isolated disposal to the collected outputs of try_join_all.
  Tests cover both a later child error and cancellation with multiple
  panicking destructors. This does not cover unfinished children.
- Checked the normal cursor execution path against its distinct file
  and permit permissions (36 results). Both the wrong borrow and reversed
  release order fail. The direct cursor lease coverage gap closed.
- The typed rollback and vacancy clients passed 155 SC, 471 iRC11 and
  16 projected results. AtomicSlot now checks repeated public operations,
  BUSY exclusion and wrong-occupancy restoration. The storage notes
  distinguish public and leased exchange premises.
- Passed 721 stable, 622 Ohm, 49 memory Loom and 170 runtime Loom
  tests, Clippy and rustdoc. The ledger checks 180 bodies and 386 roots.
- After integrating the shared readiness loop, verified both async and
  poll-based projections (43 results each, four mutations rejected).
  Rechecked Clippy, rustdoc, 751 stable and 644 Ohm tests. Local Unix
  pathname binds returned EPERM, so two tests were excluded locally
  only. CI retains both. The combined G81 weak-memory run also passed.

### FutureSet recovery and admission handoff

- Protect child and output disposal independently, including ordered
  results. Restore a popped key if the yield callback unwinds before
  polling the child. Five source mutations failed. The payload proof
  also checks set and ordered group delivery (76 results).
- Bound shutdown and cancellation handoff for a finite cohort under
  weak fairness. The temporal client uses the shared detached batch
  model, so the coverage report counts it as indirect. The source
  projection separately checks the queue edits.
- Checked interference across leased BUSY exchanges and restoration
  after finite rival batches. The latest two storage clients passed
  258 obligations with three rejected mutations.
- Passed stable (756), Ohm (649), memory and runtime Loom (49 and 170),
  formatting, Clippy and rustdoc. The same two pathname cases still
  need the unrestricted CI host.

### Admission, shared futures and Hyper task ownership

- The Shared poll guard preserves the first panic across a second
  destructor failure and marks the state before other observers resume.
  Both regressions previously aborted in isolation. Eight source
  mutations were rejected across Shared and FutureSet.
- The vacancy projection passed 27 results and five negative controls.
  [Admission measurements](../perf/spawn-wait.md) compare 168 batches
  with a Tokio permit on a shared host. These are exploratory results.
- Composed finite clone retries across both counters through upgrade
  and rollback. The proof does not derive eventual success from CAS
  failure. The weak clients passed 96 and 70 results.
- Hyper now rejects exhausted task identities. Five Verus results
  check the actual successor, reservation, publication and retirement
  bodies and transfer a linear handle through both publication orders.
  The mutex, atomic update, mutable lookup, scheduler and destructor
  calls remain trusted. Both lost-handle and wrap mutations failed.
- Before the stress suite integration, 758 stable, 650 Ohm and 219
  Loom tests passed. Two pathname tests remained CI-only locally.
- Both blocked pathname cases passed on the [Linux stable job](https://github.com/mkusaka/ritsu/actions/runs/52016815223/job/160832801454)
  at 61a2c64f. After importing the stress suite, fixed three Clippy
  pinning diagnostics. Passed 834 stable and 713 Ohm tests plus the
  previously ignored broadcast release regression separately. Enabled
  that regression by default. Thirteen ignored cases in the original
  counts included two deliberate harness failures. The five new direct
  coverage entries belong to the stress harness.

### Protect abandoned values and preserve neighboring flights

- Nine new regressions failed before the cleanup changes. Buffered
  futures, stream collection, chunks and supervision now isolate
  discarded values on cancellation and secondary panic.
- Shared the Strong initializer, checked clone retry and fast release
  bodies across production and verification. Targeted checks included
  both Miri modes and Loom. Pointer conversion is still trusted.
- The io_uring framed client checked 167 results. A mutation hiding
  neighboring live slots after successful retirement failed. Peers
  enter as an exclusive snapshot, without a proof of their history.
- Passed 220 Loom tests and the temporal suite. After the HTTP close
  integration, passed stable (876), Ohm (762), Clippy and rustdoc.
  Fourteen skips include the two local pathname cases. Recorded the
  changed pool and budget coverage gaps. A full proof rerun uses
  an immutable snapshot after an upstream script update interrupted
  the earlier shell during its final dispatch.

### Retirement callbacks and first dispatch

- Linked the charged ring reservation to a single refund callback.
  The framed proof passed 168 results. Five mutations failed, including
  suppression of the callback and substitution of a zero live count.
  All four budget tests passed strict-provenance Tree Borrows Miri.
- The admission-to-first-receipt iRC11 client passed 669 checks and
  rejected three mutations. Shipment, continued activity and installation
  order remain premises. Strong borrow checks now cover retirement of a
  predecessor while a successor is borrowed.
- Checked indexed result placement and disposal for distinct keys.
  Sixteen source controls failed as intended. The preceding immutable
  snapshot passed the E2E and buffer control scripts.
- Passed 877 stable, 763 Ohm and 220 Loom tests, Clippy and rustdoc.
  Twelve tests remain ignored upstream and two pathname cases were
  filtered only on this local host.

### Queued backup retries and registry ownership

- Verified the backup drain dispatch (37 ring results). The new
  mutation retries with a fresh NOP and fails the callback precondition.
  The next endurance job includes interrupted replacement enters and
  the mixed eight-slot preflight. Native results are pending.
- FutureSet admission and removal now share the registry body with
  Verus. The 89-result payload client derives distinct keys for private
  joins. StrongWithWeak release dispatch passed 97 weak-memory checks
  with six mutations rejected.
- Passed 877 stable, 763 Ohm and 220 Loom tests plus ring controls.
  See the [HTTP rerun](soak.md#http-load-after-half-close-integration).
- Held back the separate cooperative acquisition changes. Nine stress
  cases exposed stale observers on a budget-deferred re-poll. Exact seed
  replays passed after refreshing those observers. Longer stress testing
  continues before integration.

### Batch ownership and readiness histories

- The [paired 30-minute run](soak.md#paired-recovery-after-the-marker-enter-check)
  passed both native preflights and checked 52,164 six-lane requests
  plus 17,388 pressure recoveries. The interrupted backup run is separate.
- Shared ManuallyDrop construction and extraction with the paired loan
  proof (127 results). Swapping two descriptor permissions failed. All
  14 owner tests passed strict Miri with Tree Borrows and file access.
  Mutable dereference during SQ preparation remains outside this proof.
- Checked all finite serializations of the default event operations
  around a selected registration, including late cancellation after
  detach (29 results). The lost-batch mutation fails.
- The immutable pre-HTTP G90 proof pass completed 173 roots. Rechecked
  this batch with 878 stable, 764 Ohm and 220 Loom tests. The Hyper
  reuse test now waits for sender readiness and passed 100 consecutive
  runs. The TLS integration then passed 67 all-feature stable and 57
  Ohm tests plus Clippy, with ten direct coverage gaps recorded.
- The extended cooperative prototype passed all 61 enabled stress cases
  at eight seconds per model. Its integration and further combinator
  changes await the parallel branch landing described in the plan.

### Admission receipts and event history composition

- Both shared retry loop projections now take a finite queue history
  for each completed wait. The event client checks 31 results, each
  projection 48. Losing a detached batch or omitting a key breaks the
  invariant. The visitor assumes ordered map iteration. Different waits
  are not yet linked by a single system-wide trace.
- Projected AtomicWaker retirement and final take through the receipt
  ledger (68 temporal checks) with 14 source mutation controls. The
  public observer adapter issue is still tracked in follow-ups.
- Checked a synchronized cursor and a selected physical receipt across
  first dispatch (677 iRC11 results), pinned replacements and rollback
  after close. Progress assumes active service.
- Passed 901 stable, 786 Ohm, 50 memory Loom and 171 runtime Loom tests
  with Clippy and rustdoc. The two local filters and twelve upstream
  ignores remain separate from the pass counts.

### Sealed drain, stale callbacks and loaded epoll

- The parker expiry proof and source checks now cover a signal racing
  the timeout. The queue client follows both seal operations through
  ordered extraction of stored payloads. The worker client follows
  cancellation and stale callbacks after ticket replacement. Full
  verification of the reconstructed sources and new drain client is
  pending on CI after a workspace disconnect.
- Hand polling now refreshes a live registration when the budget yields
  before an operation or following an interruption. The original
  regression woke the previous caller. The repaired paths passed both
  local readiness configurations before reconstruction. The source
  check and physical ticket client cover different obligations.
- Linux worker TCP at `c0197d29` passed all three harnesses. See
  [the 36 loaded epoll samples](io.md#loaded-epoll-placement). CPU idle
  missed the noise threshold. No default driver change.

### Native endurance and parallel verification

- [Interrupted backup submission](soak.md#paired-recovery-with-interrupted-backup-submission)
  passed three native preflights and both concurrent 30-minute workloads.
  The 47,676 lane requests and 15,892 descriptor-pressure recoveries
  ended with unchanged FD and thread counts.
- All twelve CI jobs started concurrently. The local proofs and temporal
  commands still run their full suites. Fixed a stream test pinning lint
  and replaced an executable branch on ghost membership with the real
  refresh result. The corrected revision is under verification.

### Guarded callbacks, physical credits and parallel checks

- [Stable on eb2e756f](https://github.com/mkusaka/ritsu/actions/runs/52024114107/job/160855003947)
  passed 851 tests with 12 skipped. The extra diagnostics and compatibility
  runs passed 5 and 9. This covers observer replacement during unwind and
  terminal self-wake in Shared with one hostile observer and one sibling.
- The memory client links equal allocation addresses to separate counted
  rights and follows a weak owner through rollback. The index progress
  root passed 194 obligations. The memory Miri suite passed 37 tests.
  The [Loom and proof suites](https://github.com/mkusaka/ritsu/actions/runs/52024114107)
  use separate queues from each Miri suite. End-to-end weak-memory
  refinement of scheduler admission remains open.
- The WaitQueue temporal client checks owner withdrawal before and after
  detach, including ordered callback failures. Guarded delivery and
  deferred socket refresh source controls passed on `068c4446`. Miri
  checked the committed hand-poll result with a panicking old observer.
- [The TLS repeat](https://github.com/mkusaka/ritsu/actions/runs/52023508477)
  passed 20 runs per transport. Split elapsed times ranged from 0.19 to
  0.20 seconds, unsplit from 0.21 to 0.26. The earlier combined timeout
  remains unexplained.

### Cross-worker measurements and delayed readiness

- [All 15 suites](https://github.com/mkusaka/ritsu/actions/runs/52026875313)
  passed at `3b2d735a`. The two native subscription projections checked
  62 obligations each. The later [registry checks](https://github.com/mkusaka/ritsu/actions/runs/52027394698)
  also carry embedded counters and overflow registrations through a trace.
- [Loaded TCP controls](https://github.com/mkusaka/ritsu/actions/runs/52026875283/job/160863802449)
  measured median latency of 27.74 µs for Ritsu and 11.23 µs for Tokio with
  one competitor per worker. The private epoll fixture measured 11.65 µs
  against 28.11 µs shared. These are separate experiments. Keep the default
  until fairness, fallback and external wakes are tested together.
- [The native soak](https://github.com/mkusaka/ritsu/actions/runs/52019055408/job/160838842677)
  recorded 47,676 requests and 15,892 recoveries in 30 minutes. Descriptors
  and thread counts stayed at six and two. See [limits and evidence](soak.md).
- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52027860114/job/160866958173)
  passed after synchronizing the abandoned-result test with receiver drop.
  The storage proof suite passed the physical length and claim repairs.
  Neither check covers weak-memory progress. A separate native test now
  holds upgraded interests across repeated reuse and delivers in reverse.

### Worker readiness and deferred observers

- [All 15 suites passed](https://github.com/mkusaka/ritsu/actions/runs/52029637208)
  at `99562680`. The hand-poll witness checks the same physical key
  across pending returns. The projections passed 71 obligations each
  and rejected clearing the pending observer.
- [Worker measurements](driver.md#128-live-sockets-on-linux) cover yielding
  competitors, 128 sockets and one-second idle windows. Worker polling
  remains experimental. Linux stress uses a separate release job with
  RITSU_STRESS_IO=worker, two test processes and the run ID as base seed.
- Guarded observer replacement and the one-shot budget race passed
  [stable tests](https://github.com/mkusaka/ritsu/actions/runs/52030321588/job/160874952850).
  The discarded-observer regression passed on
  [16e819ec](https://github.com/mkusaka/ritsu/actions/runs/52030633735/job/160875995332).

### Worker checks and fifteen-second idle windows

- [All 15 checks](https://github.com/mkusaka/ritsu/actions/runs/52031236163)
  and the [weak-memory run](https://github.com/mkusaka/ritsu/actions/runs/52031236181)
  passed at `b59f919a`. Later changes require separate verification.
  The [driver token checks](https://github.com/mkusaka/ritsu/actions/runs/52033175752/job/160884259720)
  rejected three protocol mutations. The explicit interrupt request is
  conditional on queue lifetime and modification order.
- The [Linux replay](https://github.com/mkusaka/ritsu/actions/runs/52033815140/job/160886343639)
  used fresh servers with 128 sockets. All nine [idle samples](../perf/idle-e397fe0e.csv)
  reported no increase in scheduler runtime, timeslices or process ticks
  over 15 seconds. Both Ritsu modes retained two server threads, Tokio one.
  Three rotations of [255 waves](../perf/many-e397fe0e.csv) gave median
  p50 / p99 in microseconds of 772 / 858 (thread), 568 / 784 (worker) and
  593 / 709 (Tokio). Server CPU time was 200, 120 and 120 ms at 100 Hz.
  This host ran faster than the one-second sample. Compare modes within
  each run only. The workload does not include skewed traffic or timers.
- The [Miri job](https://github.com/mkusaka/ritsu/actions/runs/52033175752/job/160884259216)
  includes memory unit tests and covers unwinding during a provisional
  weak upgrade. The locked scheduler now rechecks closure after transfer
  callbacks. Ticket and atomic workers also check after serving I/O before
  ticking a task.

### Cooperative budget regression and I/O recovery checks

- [All sixteen checks](https://github.com/mkusaka/ritsu/actions/runs/52035749971)
  passed at `b4d4298e`. The separate long native fault job exercises a
  four-ring descriptor-pressure process beside the six recovery lanes.
- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52036084650/job/160893748682)
  caught an extra yield after semaphore selection. At
  [dc6a53b6](https://github.com/mkusaka/ritsu/actions/runs/52036890127/job/160896331894)
  the original regression and 1,011 other workspace tests passed, three
  skipped. Blocked observers still refresh their wakers. The separate
  comparison suite failed Clippy on explicit destruction of a benchmark
  mutex, corrected at `19c5afad`.
- [Two owners](https://github.com/mkusaka/ritsu/actions/runs/52036421471/job/160894823212)
  racing a single rest passed in Loom with three preemptions.
  [Verus](https://github.com/mkusaka/ritsu/actions/runs/52036421471/job/160894823455)
  rejected six token and rest mutations. The rest projection covers one
  announcement, arbitrary claims during the scan and claims before the
  watchdog ends its wait. Delayed owners may already have passed their
  load. At most one exchange wins per announcement. The fence argument,
  complete owner registration, delivery of the requested interrupt and
  scheduling fairness remain premises.
- The [runtime controls](https://github.com/mkusaka/ritsu/actions/runs/52036890127/job/160896332179)
  include the atomic post-transfer check across lane reuse and callback
  abort. This is an SC client. Weak observations need separate evidence.
  No backend promotion or new throughput claim follows from these checks.

### Admission at capacity and frozen batch settlement

- A [shutdown run](https://github.com/mkusaka/ritsu/actions/runs/52037487148/job/160898230056)
  hit Full during setup with four workers and 128 tasks. A transfer can
  temporarily hold two seats. The benchmark waits for admission with a
  deadline outside the timed region and retains the original worker and
  task counts. The [replay](https://github.com/mkusaka/ritsu/actions/runs/52037995627/job/160899873392)
  completed all 32 full four-worker samples, eight per backend.
  This validates setup. For promotion decisions use the
  [matched comparison](defaults.md). Both defaults remain unchanged.
- The [stable job](https://github.com/mkusaka/ritsu/actions/runs/52038347701/job/160901004526)
  passed 1,014 workspace tests with three skipped, including new admission
  and lock order cases. Blocked first polls can register even at zero
  budget. [Library proofs](https://github.com/mkusaka/ritsu/actions/runs/52038347701/job/160901004766)
  include explicit nonempty failed-reservation words and preservation of
  sealed cell occupancy. These are SC obligations.
- [Frozen batch verification](https://github.com/mkusaka/ritsu/actions/runs/52038109485/job/160900249217)
  reported 112 verified and zero errors for drain_batch.rs. The same CQE
  history now feeds data and marker decisions. See the
  [scope and remaining assumptions](uring.md#frozen-batch-to-capacity-refund).
  Slot accounting does not independently prove kernel DMA termination.

### Proof execution and authority boundaries

- [All sixteen suites](https://github.com/mkusaka/ritsu/actions/runs/52040428530)
  passed on `87feeb89`. The independent weak-memory job rejected the
  unrelated-wake assumption but failed later on incompatible SC imports
  and ambiguous counter macros. These inputs were separated. Keep the
  combined weak run open until the replacement job passes.
- Two workers per proof job use the same root list and isolated processes.
  The [runtime](https://github.com/mkusaka/ritsu/actions/runs/52040910882/job/160909167388)
  checked 110 roots in 106.20 s. The [libraries](https://github.com/mkusaka/ritsu/actions/runs/52040910882/job/160909167219)
  checked 69 in 60.15 s. Set RITSU_PROOF_JOBS=1 to serialize. Failures
  in any position still fail the runner after the other roots finish.
- [Native checks](https://github.com/mkusaka/ritsu/actions/runs/52039234374/job/160903823393)
  include the slot-255 collision regression and archived recovery replay.
  [Mixed pressure records](soak.md#same-process-mixed-recovery) cover
  79,200 recoveries across both processes.
- The coverage ledger tracks ParentWait::drop as a new direct lock site.
  Its exclusive mutable borrow excludes replacement by another waiter.
  Cancellation removes only the parent registration. The actual lock
  order and any concurrent selection remain separate from the model.

## 2026-12-27 — Registration, physical retry and worker ownership

- [All 16 checks](https://github.com/mkusaka/ritsu/actions/runs/52042469641)
  passed. The [Miri job](https://github.com/mkusaka/ritsu/actions/runs/52042469641/job/160914182659)
  exercised deferred observer withdrawal racing terminal delivery and
  peer reuse under both configurations. The subscription proof follows
  the same physical ticket through replacement and peer history. OS
  delivery and a live registry remain premises.
- The [replacement weak run](https://github.com/mkusaka/ritsu/actions/runs/52041665353)
  passed after isolating the SC imports and disambiguating the count
  operations. This result predates the new producer and worker paths.
  The executable failed-CAS payload remains a separate obligation.
- Shared and FutureSet now expose registration and handoff steps to
  proof clients. The coverage scan removed eight direct sites and one
  file without a client. This is source linkage, not a proof of lock
  implementation or fairness. See [future service](future-service.md).
- The [driver replay](https://github.com/mkusaka/ritsu/actions/runs/52043021369)
  measures the poll time bound against the original decision limits.
  Results pending. Retain both existing defaults.

## 2026-12-27 — Polling replay and ownership checks

- The [replay](defaults-replay.md) records 1,500 socket windows, 1,320
  spawn samples and 88 memory records. Keep both defaults. Busy-owner
  latency passed, periodic timer p99 missed the limit on both hosts.
- [Randomized stress](https://github.com/mkusaka/ritsu/actions/runs/52043944517)
  passed both jobs. The [checks](https://github.com/mkusaka/ritsu/actions/runs/52044198370)
  passed models, stable and runtime proofs after replacing unsupported
  Option::replace with take and assignment. The temporal proof still
  needed an explicit driver identity postcondition. Recheck that change.
- The weak run exposed a missing ViewSeen import in strong_retry. The
  standalone root now imports it. The longer retry, reclamation and
  ownership compositions still require a successful combined weak run.

## 2026-12-27 — Poll limit and occupancy evidence

- [I/O controls](https://github.com/mkusaka/ritsu/actions/runs/52044880453/job/160921994058)
  rejected removing either poll trigger, dropping a deferred observer
  on a retained ticket and discarding a stale offer after selection.
- The first relaxed occupancy witness panicked in a child during Loom
  teardown. The reader now returns its sample before the parent checks it.
  [Models](https://github.com/mkusaka/ritsu/actions/runs/52045568483/job/160924221407)
  passed all 65 memory and 216 runtime tests. The Acquire observation
  saw the publication. Relaxing it admitted the expected stale value.
  This precedes the two new cross-word and recheck tests.
- The queue mark check distinguishes producer sets after a clear from
  the owner's repair after a nonempty observation. The iRC11 client
  and new controls still need CI. A full cyclic scan and the scheduler
  decision to sleep remain separate obligations.

## 2026-12-27 — Reaper history and verification throughput

- [All checks](https://github.com/mkusaka/ritsu/actions/runs/52046068404)
  passed for the split mark filters and relay race. The subsequent
  [runtime suite](https://github.com/mkusaka/ritsu/actions/runs/52046526662/job/160927332409)
  verified 115 items in drain_batch but failed in atomic_fleet.
  [The fix](https://github.com/mkusaka/ritsu/actions/runs/52046943502/job/160928684940)
  moved ghost expressions out of macro expansion. [The reaper control](https://github.com/mkusaka/ritsu/actions/runs/52046526662/job/160927332619)
  rejected retirement over a partial frozen submission. The direct
  composition from initial withdrawal through exit is newer.
- The storage part of [this weak run](https://github.com/mkusaka/ritsu/actions/runs/52044880410/job/160922749546)
  passed after 19 minutes. Visibility stopped on an unused occupancy
  method in a test import, subsequently exercised by the Loom tests.
  Weak CI now runs the unguarded storage tests once and executes every
  guarded group in a private tree. The parser matched 154 groups and
  all 355 verifier variable references including guards at bea1e1a9.
  Local tests cover malformed input and failure in each position. Set
  RITSU_STORAGE_JOBS=1 for one worker. Use the original check-controls.sh
  directly with IRC11_VERUS for comparison. Combined weak CI pending.

## 2026-12-27 — Native windows, clocks and cleanup

- [Supervisor Miri](https://github.com/mkusaka/ritsu/actions/runs/52047903467/job/160931761269)
  passed after joining the real timer in each real-clock case. Before
  that change the binary could pass 18 tests then exit with a live thread.
- [Native endurance](https://github.com/mkusaka/ritsu/actions/runs/52048003724)
  is repeating the mixed pressure protocol after moving confirmation
  into observe_marker. Require both slot 255 and same-window replay
  checks before starting the two timed processes.
- The simulated timer now distinguishes the last reachable nanosecond
  from an unreachable deadline. The rate limiter checks both deadline
  operations before issuing a permit. The connection decision is shared
  by both readiness platforms. Its composition with the deadline and
  the final consumer cleanup clients await the corresponding checks.

## 2026-12-27 — Timer decision, ownership and reentry

- The [timer comparison](https://github.com/mkusaka/ritsu/blob/2ee2e8b072c226d3f795db7c83ce0eb56cc0a764e6c1f901e690402aded13b3f/docs/time.md#jump-and-overflow-measurement) retains
  the tree. Faster short-range insertion does not offset the long sweep
  regression or the memory cost. The empty-word proof needs a separate
  bit-vector case. Check it alongside the randomized wheel test.
- The first [parallel weak check](https://github.com/mkusaka/ritsu/actions/runs/52049116945/job/160936134192)
  completed the verification script in 439 seconds. The SC controls
  passed. Visibility failed at worker_count.rs:93. Of 154 weak storage
  groups, 43 failed on unsupported NonNull operations. Rerun after the
  export correction and raw pointer cut. Keep the wrapper under SC
  and the tracked allocation permission in the weak client.
- The channel cancellation tests exercise independent unwinding of a
  private payload and an observer. The [pinned admission proof](vacancy-proof.md)
  assumes one credit without interference through dispatch. Neither
  result establishes progress under arbitrary callback interference.
- [I/O Miri](https://github.com/mkusaka/ritsu/actions/runs/52049589907/job/160937216671)
  exercised the selected deferred observer under both borrow models.
  The proof client required a registry reconstruction after moving its
  tail. The ordered reaper projection and this repair await verification.
  All nineteen ring source mutations were rejected locally.

## 2026-12-27 — Reaper replay and parallel checks

- [Ordered reaper replay](soak.md#ordered-reaper-recovery-replay)
  passed five preflights, both 30-minute processes and the stricter
  archive check. The six-lane maximum rose to 330 ms with unchanged
  p99. Keep monitoring it on later runs. This covers 39692a19 only.
- Added five source mutations covering reply withdrawal, completion,
  pool disposal and both failure handoffs. The raw ownership projection
  is a separate verifier check. It cannot certify the kernel.
- The [development toolchain](https://github.com/mkusaka/ritsu/blob/5f126d95/.github/workflows/ohm-iteration.yml)
  now has its own check. Stable, Clippy, nextest, Miri and Loom remain
  independent gates. Timer lookup passed library checks on 6b31df5c.
- Check first-registration service, locked fleet movement and peer
  release ordering separately. These projections and the new storage
  controls await CI.

## 2026-12-27 — Verification boundaries after replay

- [Ohm 1.100.0-18](https://github.com/mkusaka/ritsu/actions/runs/52051041158/job/160941898278)
  checked all targets and ran 1,077 passing tests with three skipped at
  05519e61. [Stable](https://github.com/mkusaka/ritsu/actions/runs/52050699709/job/160940814951)
  at 58fe9d12 had the same counts in its main nextest group, then
  two additional groups passed six and nine tests. These runs used
  different revisions and do not support a toolchain speed comparison.
- The [ordered scan controls](https://github.com/mkusaka/ritsu/actions/runs/52050699709/job/160940815133)
  rejected skipping data after a marker and counting an individual
  release twice. Subscription mutation checks passed there as well.
  Raw callbacks and whole-window temporal refinement are separate gates.
- The worker release operation observes the immediate predecessor in
  the atomic history. The updated thread view has a lower bound, not
  a proven equality. Recheck with the pinned weak verifier before
  claiming the combined result.

## 2026-12-27 — Raw flight history and fair queue evidence

- [Window service](https://github.com/mkusaka/ritsu/actions/runs/52051567250/job/160943605585)
  verified the finite terminal prefix client and rejected one-window
  early release. [Raw deallocation](https://github.com/mkusaka/ritsu/actions/runs/52051324502/job/160942821770)
  also rejected release based on arming alone. These are conditional on
  authentic observations and allocation rights at the write cut.
- [Runtime proof run](https://github.com/mkusaka/ritsu/actions/runs/52051877978/job/160944616981)
  passed drain_batch including the interrupted history, fair_channel
  and fair_payload. The run failed at the generated fleet mutation
  because the pinned verifier requires --verify-only-module when
  selecting a function. Recheck the corrected invocation.
- Parallel proof workers now take the three generated clients first.
  Stable ordering within groups preserves the input list including
  duplicates. Sequential order and proof settings are unchanged.

## 2026-12-27 — Parallel runtime checks and queue service

- [117 of 117 runtime roots](https://github.com/mkusaka/ritsu/actions/runs/52052245331/job/160945798226)
  passed in 132.65 seconds with two workers. The generated vacancy
  client finished in 51.22 seconds including checked_steal. This run is
  not a controlled speed comparison with the earlier revision.
- [Weak storage](https://github.com/mkusaka/ritsu/actions/runs/52051324463/job/160942953122)
  passed 153 of 154 groups. The remaining measured_cycle mutation
  exhausted the compiler thread stack after the positive proof passed.
  A verifier crash cannot count as rejection. Retry with the larger
  stack and the worker timestamp correction.
- Vectored cursor calls now preserve all input allocations across
  syscall errors. The new regression checks read-only failure and EOF.
  Physical queue ranks and full-map service are awaiting verification.

## 2026-12-27 — Readiness, worker visibility and storage controls

- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52052928772/job/160947991106)
  passed 1,082 tests with three skips in the main suite. The two
  smaller suites passed six and nine respectively. This includes
  vectored cursor allocation recovery after EOF and an I/O error.
- [Weak memory](https://github.com/mkusaka/ritsu/actions/runs/52052145520/job/160946317999)
  passed worker visibility and SC storage. The weak storage negative
  test at line 2553 again exhausted the stack. This revision predates
  the stack increase. Two independent partitions now run the storage
  guards, keeping the visibility and SC checks in separate jobs.
- The coverage review on c9b823a1 found 394 of 411 roots with a path
  to production. Reachability alone cannot establish refinement.
  New checks cover stale peer repoll during nested notification and
  the result or pre-poll cancellation of direct and stolen packets.
  Verification and comparative timings remain separate gates.

## 2026-12-27 — Split weak checks and nested callback evidence

- [Even](https://github.com/mkusaka/ritsu/actions/runs/52053696708/job/160951115031)
  passed 78 guard groups, all 69 Loom tests and the visibility checks.
  This includes the private reactor count and eight occupancy mutations.
  [Odd](https://github.com/mkusaka/ritsu/actions/runs/52053696708/job/160951114950)
  passed 77 groups and SC storage. The former stack failure passed in
  23.97 seconds. All 155 groups passed on this revision.
- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52054376380/job/160952612173)
  passed 1,089 tests with three skips plus the six and nine case suites.
  The nested broadcast regression passed [both Miri configurations](https://github.com/mkusaka/ritsu/actions/runs/52054376380/job/160952612152).
  [I/O controls](https://github.com/mkusaka/ritsu/actions/runs/52054376380/job/160952611440)
  rejected a substitution of the nested key for the outer key.
- The first combined backup countdown check lacked an explicit closure
  contract for failed publication. The revised proof uses advance_marker
  with both SQ observations and checks the issue contract. Keep this
  gate open until the positive proof and early countdown mutation pass.

## 2026-12-27 — Deadlines on a suspended native reaper

- [Strict native CI](https://github.com/mkusaka/ritsu/actions/runs/52055950764/job/160957698657)
  passed 180 tests with no skips. A parked reaper retained three of
  eight real loans across three elapsed waits. The pool recovered
  five credits before resumption and eight after it. A new full-depth
  ring opened after settlement. The sentinel write survived.
- [Runtime proofs](https://github.com/mkusaka/ritsu/actions/runs/52055950764/job/160957698785)
  passed all 117 roots in 152.15 seconds, including ring_settlement.
  [Prior controls](https://github.com/mkusaka/ritsu/actions/runs/52055773512/job/160957118963)
  rejected an early backup and a stale listener withdrawing a replacement.
- [Miri](https://github.com/mkusaka/ritsu/actions/runs/52055773512/job/160957119040)
  exercised suspended peer delivery with both readiness configurations.
  [Task checks](https://github.com/mkusaka/ritsu/actions/runs/52055538884/job/160956363696)
  covered stale seat reuse, busy abort and pinned cancellation. The
  executor callback environment and unconditional OS progress remain open.

## 2026-12-27 — Visibility partition and terminal listeners

- [Even](https://github.com/mkusaka/ritsu/actions/runs/52056593491/job/160960060909)
  ran 78 weak storage groups and 71 Loom cases. [Odd](https://github.com/mkusaka/ritsu/actions/runs/52056593491/job/160960061136)
  ran 77 groups and the ordinary storage controls. Both passed.
  From the first log timestamp to final group reporting the jobs took
  about 545 and 537 seconds, versus 883 seconds for the previous
  [longer job](https://github.com/mkusaka/ritsu/actions/runs/52055022649/job/160955176396).
  These runs span revisions and hosts. They measure CI latency only.
- [Loom](https://github.com/mkusaka/ritsu/actions/runs/52056770764/job/160960303706)
  passed 72 memory and 226 runtime tests including both detached-event
  schedules. The terminal writer model substitutes release/acquire
  for one-way error publication.
- [I/O controls](https://github.com/mkusaka/ritsu/actions/runs/52055950764/job/160957698916)
  rejected a timeout refund before retirement. [Library proofs](https://github.com/mkusaka/ritsu/actions/runs/52057320132/job/160962029462)
  passed 69 roots including both encoded chunk boundaries before the
  single-pass decoder change. Recheck the new decoder separately.

## 2026-12-27 — Closure, interrupted waits and decoder checks

- [Temporal checks](https://github.com/mkusaka/ritsu/actions/runs/52058601252/job/160966121643)
  passed the whole-queue budget proof and its control before priority
  service was added. Successful receives are a service assumption.
- [Storage](https://github.com/mkusaka/ritsu/actions/runs/52058909523/job/160967112168)
  passed 50 owner and 48 slab checks, then stopped on the outdated
  queue projection signature. The queue integration needs separate
  confirmation after the signature fix.
- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52058601252/job/160966121330)
  covered failed cleanup. The pinned pending-abort extension and
  right preservation across worker release need a fresh run.
- [Library](https://github.com/mkusaka/ritsu/actions/runs/52057465780/job/160962491042)
  passed 69 roots with the single-pass decoder.
  [I/O controls](https://github.com/mkusaka/ritsu/actions/runs/52058362252/job/160965366344)
  passed the corrected delimiter diagnostic and the [second prefix
  comparison](http-framing.md). Neither test measures full HTTP service.
  Driver withdrawal and weak early-wake visibility are separate obligations.

## 2026-12-27 — Peer cancellation and storage replay

- The [queue replay](https://github.com/mkusaka/ritsu/actions/runs/52059068047/job/160967612150)
  passed 50 owner, 48 slab and 54 queue checks. A subsequent change
  needed a positive unsaturated count invariant in claim_quiet.
  Track that revision separately.
- [Weak visibility](https://github.com/mkusaka/ritsu/actions/runs/52058362211/job/160965834976)
  rejected both dropping a required interrupt and forgetting a watchdog
  claim. The job failed in the older storage projection. It predates
  the early wake history.
- [Stable](https://github.com/mkusaka/ritsu/actions/runs/52059252120/job/160968198362)
  passed 1,107 checks with three skipped and separate sets of six and
  nine. [Library proofs](https://github.com/mkusaka/ritsu/actions/runs/52059517046/job/160969056093)
  passed 69 library roots. The separate [runtime proof run](https://github.com/mkusaka/ritsu/actions/runs/52059517046/job/160969056239)
  passed 113 of 117. Four roots include the same settlement loop.
  Preserve the exact singleton map inside the loop for freshness and
  retained membership. Recheck all four roots.
- The callback reentry regression reads terminal retirement from each
  observer. The first then panics. Forty local source mutations cover
  settlement and guarded delivery, including head and tail dispatch.
  Kernel tests, interpreter checks and mutation rejection are independent.

## 2026-12-27 — Integration evidence and remaining boundaries

- [Linux](https://github.com/mkusaka/ritsu/actions/runs/52060001794/job/160970621145)
  passed all 184 tests including retained drain notification and
  reentrant terminal reads after a contained panic.
  [I/O controls](https://github.com/mkusaka/ritsu/actions/runs/52060001794/job/160970621264)
  rejected releasing a live loan at a deadline, cancelling the other
  monitor and claiming a withdrawn announcement.
- [Owner and group checks](https://github.com/mkusaka/ritsu/actions/runs/52059655406/job/160969509204)
  passed 50 owner, 52 slab and 54 queue obligations after the count
  invariant fix. These results do not establish weak-memory retry.
- [The pre-integration check](https://github.com/mkusaka/ritsu/actions/runs/52060628802/job/160972583187)
  passed the retirement delivery client after moving executable
  operations out of assertions. It exposed two more issues, a missing
  ticket-order instantiation and a duplicate eligibility predicate.
  [Weak checking](https://github.com/mkusaka/ritsu/actions/runs/52060737504/job/160972924922)
  also exposed a macro scope conflict in slab observation. Require a
  clean affected check on the combined revision before updating main.
- The Loom terminal writer test now starts with an armed observer.
  The detached batch must include that callback first and the new
  callback exactly when its refresh succeeded. Kernel delivery and
  termination of arbitrary user callbacks remain trusted.

### Integration follow-up

- The [delivery suite](https://github.com/mkusaka/ritsu/actions/runs/52061600895/job/160975682225)
  rejected stale cancellation against the detached batch and skipping
  the second retirement callback after a contained panic.
- [Slab observation](https://github.com/mkusaka/ritsu/actions/runs/52061843920/job/160976463969)
  passed the pinned weak verifier after scoping refresh_word and naming
  closure arguments. This run still failed two rendezvous premises.
  The proof needs an explicit equality between the empty map and its
  prefix through the first ticket.
- The affected suite checks the exact candidate against its main base.
  Workflow-only preview commits do not belong on main. Run the full
  interpreter, Loom and platform suites on the integrated revision.
- The [combined candidate](https://github.com/mkusaka/ritsu/actions/runs/52062048732/job/160977107889)
  passed affected checks including the selected reader equality before
  main advanced to 5a2d79d. This is separate from full runtime CI.

## 2026-12-27 — Integrated checks at 5a2d79d

All 16 [Checks jobs](https://github.com/mkusaka/ritsu/actions/runs/52062208508)
passed. [Stable](https://github.com/mkusaka/ritsu/actions/runs/52062208508/job/160977610146)
reported 1,115 passes with three skipped, then six diagnostics and nine
compatibility tests. [Runtime proofs](https://github.com/mkusaka/ritsu/actions/runs/52062208508/job/160977609888)
reported 117 of 117 including the shared settlement loop.
[Loom](https://github.com/mkusaka/ritsu/actions/runs/52062208508/job/160977610244)
passed 74 memory and 224 runtime tests, including the preexisting
terminal listener. [Miri](https://github.com/mkusaka/ritsu/actions/runs/52062208508/job/160977609979)
passed retirement reentry. These results precede the worker deadline
changes at 9c6d86b. Weak memory runs separately.

## 2026-12-27 — Late virtual registration beside worker timers

The [compact suite](https://github.com/mkusaka/ritsu/actions/runs/52063212637/job/160980805801)
timed out while waiting for worker tasks. A second worker could start
after both manual advances, leaving its relative deadline in the future.
The test now forces late registration and runs the clock while joining.
The ordinary worker sleep after each scope still uses the native driver.
[Pre-main testing](https://github.com/mkusaka/ritsu/actions/runs/52063457477/job/160981579935)
passed 15 clock cases and 25 standalone repetitions without extending the
120 second outer limit. This fixes the harness and makes no claim about
timer latency. The [Linux peer test](https://github.com/mkusaka/ritsu/actions/runs/52062998741/job/160980166720)
passed after the worker changes, with only the replacement and writer
notified behind a faulting first reader.

## 2026-12-27 — External submission latency

[First poll](https://github.com/mkusaka/ritsu/actions/runs/52065785127/job/160988959083)
at 5ffb6ba on Linux, Xeon Platinum 8370C, rustc 1.101.0 release.
One worker, no stealing, one outstanding submission. The timestamp
ends inside the task before sending a receipt to the caller. There
are nine rotating rounds per label, 20 warmups then 201 samples.
The idle workload sleeps for 2 ms before submission. It does not check
whether the worker entered the kernel. Each cell below is the median
of nine nearest-rank per-round quantiles in microseconds.

| Runtime | Immediate p50 | Immediate p99 | Idle p50 | Idle p99 |
| --- | ---: | ---: | ---: | ---: |
| Ritsu reactor thread | 11.386 | 22.420 | 18.086 | 42.057 |
| Ritsu worker driver | 11.726 | 24.201 | 18.203 | 41.416 |
| Tokio | 11.402 | 25.083 | 17.967 | 38.470 |

[Samples in observation order](../perf/first-poll-5ffb6ba.csv) and
[round quantiles](../perf/first-poll-rounds-5ffb6ba.csv) are in ns.
Idle p50 ranges overlap (15.54–19.58, 16.19–19.19 and 16.08–21.06 µs).
A shared runner and one outstanding task do not establish equivalence
or explain the earlier batch regression. Keep the default unchanged.
Reproduce with `cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin first_poll`.

## External submission by batch size

[Raw measurements](../perf/batch-scale-65b4662.csv) from [job 160989934198](https://github.com/mkusaka/ritsu/actions/runs/52066098751/job/160989934198) at 65b4662, shared AMD EPYC 7763 runner, Rust 1.101.0 release. Two workers, Ritsu stealing disabled. Each cell warms up with 8192 ready tasks then measures 8192 more. Batch sizes and variants rotate across nine rounds. Median nanoseconds per task, submission / through last join:

| Batch | Dedicated reactor | Worker driver | Tokio |
| --- | --- | --- | --- |
| 1 | 3320 / 18545 | 4040 / 19728 | 3231 / 21726 |
| 16 | 504 / 1437 | 748 / 1602 | 481 / 1703 |
| 256 | 325 / 387 | 385 / 440 | 198 / 268 |

The largest batch shows a gap during submission. Timing alone cannot distinguish wake overhead from interference by consumers. Run `python3 scripts/spawn-probe.py` on Linux to count submitter-side unpark attempts and parked driver claims in a disposable copy of HEAD. Instrumentation perturbs scheduling, so use uninstrumented builds for timing. The default remains unchanged.

## Driver notifications and external bursts

The [terminal delivery client](uring.md#reentrant-retirement-delivery) passed
[37 checks](https://github.com/mkusaka/ritsu/actions/runs/52069051526/job/160999413890).
Finite batch coverage assumes an already detached queue and a total callback adapter.

The mutex executor uses Queue::notify. The first probe counted a different
executor and its route counts are excluded. Before plain sleeps, the corrected
[probe](../perf/wake-probe-0518715.csv) measured median per-round notification
costs of 771 ns (condition variable) and 1035 ns (driver) for batches of one.
The earlier [ready](../perf/spin-cc003d6.csv) and [4 KiB](../perf/spin-4k-2ddc214.csv)
experiments compared fixed budgets of 32 and 128 to zero.

After 8206fc2, [run 52068752809](https://github.com/mkusaka/ritsu/actions/runs/52068752809)
compared zero, 128, and a budget of 128 after at least two dispatches since
the last parking decision. The experiment instruments a temporary build.
All variants pay the extra thread-local counter cost in the spin experiments.
Two workers, no stealing. Times below are medians in ns/task across eight
rounds. Wall time covers submission through joining the last result. CPU
time charges the entire child process to both warmup and measured tasks
(8192 each), including startup and shutdown. Each cell runs in a new process.

| 4 KiB capture | Dedicated | Worker | Worker burst | Worker 128 |
| --- | ---: | ---: | ---: | ---: |
| Single wall | 26605 | 28068 | 28481 | 26546 |
| Single CPU | 17828 | 18510 | 19548 | 17523 |
| Batch 256 wall | 2003 | 2126 | 1773 | 1563 |
| Batch 256 CPU | 3690 | 4087 | 3676 | 3463 |

Run `python3 scripts/spawn-probe.py` for [wake counts](../perf/after-plain-wakes.csv),
`--spin` for [small ready tasks](../perf/after-plain-ready.csv), and
`--cpu` for [4 KiB captures](../perf/after-plain-4k.csv). The modes used
separate shared runners. A parked claim can now use a condition variable.
It does not imply an eventfd write. Large bursts improved on this runner,
but single-task results vary and the burst heuristic increased CPU cost
for singles. No default changes. Idle CPU, mixed I/O and timer tails still
need evaluation before enabling any nonzero budget.

## Concurrency, reclamation and group withdrawal at cb33359

| Area | Execution | Verification | Performance | Trust and remaining work |
| --- | --- | --- | --- | --- |
| FIFO | Fair reservation checks and callback dispatch now share runtime steps. | [Fair queue and payload clients](https://github.com/mkusaka/ritsu/actions/runs/52070359329) check ownership at selected push and pop. Tests exercise cancellation, reentry and hostile wakes. | No new throughput comparison in this change. | Standard maps, lock exclusion and callback isolation still underpin the argument. |
| Storage | Two publishers compete for the last queue slot across close. A live observer hands off the same allocation twice. | [Native, Loom, Miri and iRC11](https://github.com/mkusaka/ritsu/actions/runs/52070359329) exercise the handoff. [Close controls](https://github.com/mkusaka/ritsu/actions/runs/52070287738) check rollback. Once closed, only the owner can remove accepted items. | No new allocation or latency baseline. | The handoff proof assumes the mailbox transfer and an isolated pair of participants. It does not justify replacing admission locks. |
| Runtime | Worker cleanup includes outstanding count reads during destructor reentry. | [Temporal discharge](https://github.com/mkusaka/ritsu/actions/runs/52069879358) follows the actual withdrawal log through claims and migrations. The control retaining an obligation fails verification. | No new migration benchmark. | Progress requires fair service. Partial result collection and physical reclamation need separate evidence. |

The [driver decision](defaults.md) now includes two successful performance
runs. The earlier microbenchmarks diagnose submission costs. The separate
shutdown issue in the [plan](plan.md) still needs its own regression check.

## Readiness, capacity and channel contracts through d7cb2a0

| Component | Implementation and tests | Proof scope | Comparison | Dependencies and remaining trust |
| --- | --- | --- | --- | --- |
| Channels | [Production, Loom and temporal checks](https://github.com/mkusaka/ritsu/actions/runs/52076443388) cover rendezvous, retry, mailbox and endpoint changes. | Executable pairing and slot operations now carry their own contracts. Fresh registration, replacement and cancellation preserve the observer map. | No new channel timing. | Fair service and arbitrary callbacks remain external. |
| Storage | The [owner, storage and Miri run](https://github.com/mkusaka/ritsu/actions/runs/52076101080) exercised retired generations. | Projection checks connect arena operations to source. Last-release and orphaned handoffs have bounded concurrency checks. | No new storage timing. | Allocator, raw pointer boundaries and arbitrary histories remain open. |
| Worker | Spawn and cleanup cover callback reentry. [Miri](https://github.com/mkusaka/ritsu/actions/runs/52076048442) can again start the harness after the default driver changed. | Fleet proofs track overlapping cancellation and partial withdrawal. Full composition through deallocation is open. | Submission measurements are separate from socket service. | The Miri constructor avoids the unsupported Linux timer syscall. Native tests exercise the worker driver. |
| Readiness | A [real epoll batch](https://github.com/mkusaka/ritsu/actions/runs/52076386212) survived descriptor replacement without waking either replacement listener. | The [routing argument](readiness-loop.md) separates upgraded stale interests from fresh registrations. A [wrong-token control](https://github.com/mkusaka/ritsu/actions/runs/52075623367) was rejected. | Poll interval and waiter comparisons are in progress. | OS delivery, weak upgrades and callback scheduling remain assumptions. |

The next integration check is whether an interrupted retirement can lose
a debit when a competing operation updates the count. Keep the kernel
recovery workload separate from these user-space proofs.

## Sparse readiness, reclamation and busy socket measurements

- **Implementation.** The [Linux regression](https://github.com/mkusaka/ritsu/actions/runs/52079177243)
  refreshed 129 callbacks and withdrew every third reader, including the head.
  Each survivor received one callback despite a panic during delivery.
  Both waiter features passed. Storage and capacity work at 132edd1
  also passed [the integration checks](https://github.com/mkusaka/ritsu/actions/runs/52078309452).
- **Proof.** The [dispatch log](readiness-loop.md#sparse-detached-batches)
  covers every earlier ticket and leaves the suffix intact. The
  [negative control](https://github.com/mkusaka/ritsu/actions/runs/52078780548)
  detects skipping a live entry. The rank decreases after each selection.
  Time to run a callback and actual kernel progress are assumptions.
- **Performance.** [Three polling comparisons](polling.md) leave the
  existing settings in place. At 1,000 connections the small-message
  case still trails Tokio. No storage speedup follows from these results.
- **Recovery and trust.** [Two concurrent workloads](soak.md#recovery-during-capacity-reuse)
  recovered 79,390 requests at 6b1df6bf. This predates the default driver
  change. Native recovery still requires eventual kernel evidence and
  service. The proof uses ordered map semantics, leaving the standard
  iterator inside the trusted boundary. No runtime dependency was removed.

## Admission, join cancellation and native settlement

| Area | Production code and tests | Verification | Performance and remaining trust |
| --- | --- | --- | --- |
| Channel | The [unread reply regression](https://github.com/mkusaka/ritsu/actions/runs/52082930467) failed on the previous receiver and passed after the change, including Miri. | The stored value follows the guarded disposal path. A normal destructor panic still propagates. | Rust unwinding remains external. No timing claim. |
| Memory | [Targeted peer cancellation](https://github.com/mkusaka/ritsu/actions/runs/52082022810) leaves the other child available. | [Projected join and abort paths](https://github.com/mkusaka/ritsu/actions/runs/52082361974) exercise ready queue ownership and remote disarm. | The owner checker can run two isolated mutation families concurrently. This changes proof latency only. |
| Runtime | Repeated credit returns exercise pinned and shared admission. | [Weak return and pending scans](https://github.com/mkusaka/ritsu/actions/runs/52082361974) use an explicit ordering hypothesis. A relaxed count may come from an older edit. | Physical reclamation across all scheduler paths and unconditional progress are open. |
| I/O | [Shared native tests](https://github.com/mkusaka/ritsu/actions/runs/52080375191) run on epoll and kqueue. | [Ring credit steps](uring.md#synchronous-replacement-attempts) carry direct contracts and a callback conservation proof. | [Inlining measurements](polling.md#cross-crate-inlining) left the production path unchanged. No OS or allocator assumption was removed. |

## Sender unwind, worker histories and completion ownership

| Area | Production and regression evidence | Verification boundary | Performance and dependency status |
| --- | --- | --- | --- |
| Channels | [Unpolled and deferred senders](https://github.com/mkusaka/ritsu/actions/runs/52083691841), [private inputs](https://github.com/mkusaka/ritsu/actions/runs/52084294299) and [actor inputs](https://github.com/mkusaka/ritsu/actions/runs/52084981832) failed in subprocesses before the guard and passed after it, including Miri. | The admission body and modeled disposal path cover ticketless cancellation. Compiler-generated future destruction and unwind remain trusted. | No new dependency or throughput claim. |
| Memory | [Sparse JoinSet withdrawal and storage tests](https://github.com/mkusaka/ritsu/actions/runs/52085558500) exercise pending and unpolled children. | The checked walk tracks occupied ranks. Direct contracts cover lookup, generation and reference count decisions. OS locks and allocation remain external. | Existing comparisons still need a matched rerun after changes. |
| Runtime | Worker transfers can overlap with publication and shutdown. | The counter history assumes a legal prior trace. Verification of a complete interfering scheduler execution and unconditional progress remain open. | No scheduler default or dependency change. |
| I/O | [One-hour recovery](soak.md#one-hour-of-concurrent-recovery) checked 158,400 returns. [Targeted checks](https://github.com/mkusaka/ritsu/actions/runs/52085382234/job/161051535577) cover reversed CQEs under Miri and 25 Loom cases. | [Direct contracts](uring.md#native-completion-boundary) cover frozen pairs and status conversion. Actual kernel ownership and eventual completion evidence are premises. | The endurance workload measures recovery under faults. It does not establish comparative performance. |

## Exclusive retries, drain polling and full queues

| Area | Implementation and tests | Verification and limits | Performance and trust |
| --- | --- | --- | --- |
| Channels | A new exclusive borrow can replace the observer that a forgotten SPSC or MPSC future left behind. [Three regression cases](https://github.com/mkusaka/ritsu/actions/runs/52087070125/job/161056872356) failed before the fix. | The replacement reuses the sole outstanding ticket. Miri ignores the intentional leaks only in these forget cases. A lost future may retain its private storage. | The change adds no lock. No latency claim for ticket replacement. |
| Storage | Ownership tests cover nested references and retirement. | The scanner tracks weak, strong, slab and shard wrappers separately from the verified decisions and owner projections. Calls to Arc helpers cannot clear these gaps. | Native allocation, Drop and reclamation across all interfering owners remain open. |
| Scheduler | [Indexed histories](vacancy-proof.md) update the physical counters and track delivery across workers. | SC replay of enabled events does not establish an OS schedule or a weak-memory linearization. | No lock-free backend promotion. |
| Native and blocking | [The Miri replay](https://github.com/mkusaka/ritsu/actions/runs/52086386771/job/161054710435) kept a reissued loan intact after a duplicate, stale generation and reserved tag. | [Drain history](../crates/ritsu/proofs/drain_poll.rs) checks each poll through refusal, readiness or a finite pending prefix. The caller supplies thread identities and readiness. A worker must still return for eventual drain. | [Matched jobs, shutdown and cancellation](blocking-comparison.md) used stable release builds. The guarded input fast path retains secondary panic isolation. |

## 2026-12-27 — Interference, handoff and recovery

| Component | Implementation and verification | Performance and remaining assumptions |
| --- | --- | --- |
| Synchronization | The draining writer checks readiness before cloning its observer. Replacing a waker requires a locked recheck. | [Paired writer measurements](../perf/writer-probe.csv) favor the probe. The [earlier release experiment](../perf/writer-paired.csv) had mixed results and was excluded. The data lock remains. |
| Storage | Public queue replay distinguishes equal IDs by position. Weak address histories track suspended publication. | Native pointer lifetime and time to reclamation remain open. |
| Workers | Repeated returns route saturated thieves to a blocked worker. The replay projects counters and registry identity. | Progress still assumes service and callback return. |
| Native files | [Active recovery](uring.md#active-window-and-recovery) verifies the shared claim and debit through typed ownership transfers. The [proof run](https://github.com/mkusaka/ritsu/actions/runs/52091677967/job/161071715857) checked 136 obligations and rejected losing a delivered value. That run later failed formatting on unrelated files. | CQE authenticity, native access and callback behavior remain trusted. The previous one-hour test predates this change. |

## 2026-12-27 — Cancellation, final owners and descriptor evidence

- [Guard unwind](https://github.com/mkusaka/ritsu/actions/runs/52093692244/job/161078192206) passed guard and future cancellation cases under stable and Miri after fixing secondary-panic aborts. Owned constructors capture the owner before first poll while retaining deferred admission.
- [Queue teardown](https://github.com/mkusaka/ritsu/actions/runs/52094664136/job/161081302728) exercised final-owner release under native tests, Loom and Miri. Tracked exchange clients do not establish arbitrary concurrent raw pointer reclamation.
- [Executor replay](https://github.com/mkusaka/ritsu/actions/runs/52093837785/job/161078666849) exercised slot reuse from the retiring destructor with both wake orders. Task mobility remains a separate design decision.
- [Typed native replay](https://github.com/mkusaka/ritsu/actions/runs/52094304644/job/161080136898) includes two descriptor permissions, out-of-order delivery and stale and duplicate tags. [Recovery evidence](soak.md#repeated-recovery-and-shared-readiness-shutdown) separates the successful pressure test from the failed default shutdown measurement.

## 2026-12-27 — Blocking isolation and unwind ownership

- [General worker pressure before isolation](https://github.com/mkusaka/ritsu/actions/runs/52096819606/job/161088297431)
  timed out at five seconds. [Shared file and resolver work](runtime.md#shared-blocking-worker-admission)
  now has independent queue and worker capacity. The [two-host comparison](blocking-comparison.md#shared-worker-isolation)
  measures the cost of the extra worker. No dependency or unsafe code was added.
- [Guarded job, task and timer runs](https://github.com/mkusaka/ritsu/actions/runs/52096539402)
  cover the closure before its first poll. [Initializer tests](https://github.com/mkusaka/ritsu/actions/runs/52097473908)
  cover dropping the unstarted factory or the pinned future during an unwind.
  The mixed panic tests rely on Rust unwind behavior. They do not protect against aborting callbacks.
- [Owner projection and visits](https://github.com/mkusaka/ritsu/actions/runs/52097695107)
  check survivor order after refill, sparse registry cleanup and callback failures.
  [Generated histories](https://github.com/mkusaka/ritsu/actions/runs/52098134413/job/161092509222)
  cover cancellation and reuse in the executor and wake-only channel progress.
  These finite runs do not establish unconditional liveness.
- The [buffer mutation harness](https://github.com/mkusaka/ritsu/actions/runs/52097431550)
  now mirrors the proof support directory so payload and descriptor modules
  are present before checking that the mutated program fails for the expected reason.

## 2026-12-27 — Recovery and capacity changes

- [Typed recovery](uring.md#disconnection-after-a-typed-claim) connects
  an active descriptor claim to repeated windows and exact depth retention.
  Liveness still assumes a terminal witness and fair reaping.
- Raising the general blocking limit used to leave accepted jobs behind
  [a busy worker](https://github.com/mkusaka/ritsu/actions/runs/52098493427/job/161093662821)
  until another submission. The pool now attempts only the missing launches
  up to the new ceiling. A refused launch keeps the queued job and permit.
  [Verus and Loom](https://github.com/mkusaka/ritsu/actions/runs/52098809021)
  check the deficit and the race with submission. OS thread creation is
  still external. Existing busy workers must eventually return.
- The [initializer comparison](https://github.com/mkusaka/ritsu/actions/runs/52099220658)
  favors keeping the ready check in the outer future. Moving it into a
  separate ready enum or delegating to the fallible initializer increased
  steady-state cost on both hosts. The protected slow path costs more
  on first initialization. Recheck it separately from repeated reads.

## 2026-12-29 — Two-worker screen and outstanding checks

The [per-worker queue experiment](task-core-shards.md) ran on free Linux hosts.
The x64 screen used `474d7581` and arm64 used `52e5f180`. For each scenario and metric, reject a host
with fewer than three valid pairs out of five. Exclude closed samples above
90% client saturation. Require the duplicate shared-core controls to agree
within 3% on **each** of three hosts. Take the median of within-host median
paired ratios. The numbers below compare against current Ritsu alone.
Apply the [replacement rules](task-core.md#conditions-for-replacing-the-present-core)
separately, including Tokio.

| Run | Scenario/metric pairs passing duplicate check | CPU/reply examples vs current Ritsu |
| --- | --- | --- |
| [x64](https://github.com/mkusaka/ritsu/actions/runs/52438932340) | 28/77 | paced-1000 1.057, single-20000 1.076 |
| [arm64](https://github.com/mkusaka/ritsu/actions/runs/52453911151) | 33/77 | even-paced 1.114, one-worker-paced 1.341 |

To reproduce the tables, download each run with `gh run download RUN -D DIR`,
using directories named `x64`, `arm`, `abl-x64` and `abl-arm`. Run
`python3 judge-shard-screen.py DIR` with the [archived worker script](https://github.com/mkusaka/ritsu/blob/7fb5d78e/perf/judge-shard-screen.py).
The first three regenerated judge.csv files matched the originals byte for byte.

Other pairs remain undecided. The [x64 ablations](https://github.com/mkusaka/ritsu/actions/runs/52470164738)
at `f42ba488` cleared the duplicate check for 8/29 pairs. Removing the lookout
and delivery threads together (`c576e947`) took CPU/reply to 0.809 of the
unchanged candidate on even-paced and 0.817 on single-5000. This diagnostic
loses blocked-worker support. It cannot identify the cost of either thread
alone. The [arm64 run](https://github.com/mkusaka/ritsu/actions/runs/52480928237)
cleared 6/29 pairs. Only single-20000 cleared the CPU check, with a ratio
of 0.972 for the same intervention. The [final report](https://github.com/mkusaka/ritsu/blob/82ee2b5d/docs/task-core-shards.md)
records the misses and why the larger run should wait. The Linux blocked-worker test with 1, 2 or 8
workers reported a worst socket delay of 0.779 ms and timer lateness of
0.080 ms. These observations do not establish a bound. Miri used scans in
place of nested epoll. Neither run proves shutdown.

- [HTTP/2 step 5](http2-design.md) through `ae2bea31` passed 39 tests.
  Verus verified 15 items and rejected three negative controls. This covers
  scalar transitions. Collections, event order, field validation and timers
  still rely on tests. The [hyper pilot](http2-measure.md) used the compatibility
  layer. It did not measure the new protocol code. Repeat the client-limited
  cases and the multi-connection teardown after the driver fix.
- `8f828ab9` tests reader notification before a blocking eviction timer.
  `09ea039a` wakes an accepted sender before retiring the receive waker.
  The exhausted-budget path already unlocked in the right order. All six
  rendezvous tests passed. Revisit the remaining [callback orders](mutation-gaps.txt).
- The 90-minute nightly seeds job stopped during signals, before sim and
  hostile_shuttle. Meeting took 21m50s, mailboxes 13m02s and endpoints
  11m22s. The [five-way draft](https://github.com/mkusaka/ritsu/blob/4dc71360/scripts/nightly-seeds.sh)
  assigns each integration target once. Keep the same first seed and scale
  across jobs and time all five before adopting it.
- [Client admission](fair-admission.md) recovered 1,000/1,000 probes from
  3/1,000 at 0.27% lower flood goodput in the two-client CPU test.
  HTTP fairness and scaling to more tenants remain unmeasured. The worker reported a separate baseline Clippy warning in `probe.rs`.

## 2026-12-29 — Callback order in the present runtime

The [six remaining partitions](https://github.com/mkusaka/ritsu/actions/runs/52471012593)
at `a9f3b6de` finished with a failing inventory check. Of 145 viable
reorderings, the tests detected 37 (including seven timeouts). Of the other
108, 30 matched existing entries and 78 needed review against the inventory
at `1e88d860`. These counts predate the new tests. A survivor need not
change observable behavior. The [feature run](https://github.com/mkusaka/ritsu/actions/runs/52495171096)
uses inline readiness and the test clock at `cc0b0265`. It also predates
the tests below and covers overlapping cases. Keep its counts separate.

Four unit tests cover deferred pipe reads, priority-channel budget accounting
in both directions, readiness failure and worker eviction. Ten
[public API tests](../crates/ritsu/tests/observer_order.rs) check what a
callback observes on shutdown, replacement, cancellation and drop. The
channel tests record whether notification preceded disposal, even if
the implementation catches a destructor panic. Run
`cargo +1.101.0 test --locked -p ritsu --lib --test observer_order`.
Reversing the order locally failed the deferred-read, metered send,
metered receive, broadcast eviction and priority discard checks.
These are regression tests, with no change to runtime code or proof coverage.
Recount on Linux before updating the inventory. The two parity checks in
the test harness still assign even seeds to random scheduling and even
clients to sending.

Local macOS validation with `bash scripts/check.sh` passed 1,769 workspace
tests (three skipped), 53 additional feature tests, two 20-second load runs,
doc tests, examples and 160/160 proof checks using the repository cache.
Nextest marked `ritsu-tls::websocket echo_and_close_over_tls` as leaky on
the workspace run. The test passed without that marker on an isolated rerun.
Clippy 1.101.0 also passed for `ritsu` on macOS and the Linux and Windows
cross-targets. No runtime tests ran on those cross-targets locally.

## 2026-12-29 — Experiment records

- The [task core overview](task-core.md) links the original latency gap to the
  [per-worker comparison](task-core-shards.md) and [decision 0198](decisions.md#decisions).
  All four regenerated comparison tables matched the worker files byte for byte.
  The [combined CSV](../perf/task-core-shards.csv) adds run and series labels.
- The [callback-order results](checking.md#callback-order-results) now include
  the feature run. Both counts describe revisions before the added tests.

## 2026-12-29 — Security audits and split nightly seeds

- **Protocols.** The [protocol audit](security-protocols.md) compared known attacks
  with the code. It found none that works on the shipped HTTP/1.1, WebSocket and TLS
  code. Three gaps in the HTTP/2 stream machine are fixed, each with a test that
  failed before. That machine has no driver, so no server used it.
- **Runtimes.** The [runtime audit](security-runtime.md) compared 158 advisories and
  fixes of Tokio, smol, their dependencies and std. Four defects in the prototype of
  the task core are fixed, each with a test that failed before. The equivalent code
  of `ritsu` was read and does not have them.
- **Limits.** Both are comparisons with known problems, not a search for new ones.
  Many rows rest on reading. Rows for io_uring, epoll and pidfd cite tests that
  were not run on Linux during the audit.
- **Nightly seeds.** The five parts [passed](https://github.com/mkusaka/ritsu/actions/runs/52523638709)
  at scale 20 with the shared first seed 20816000000. Each of the 20 targets ran once.
  `python3 scripts/test-nightly-seeds.py` checks that for every push.

| Part | queues | meeting | futures | remaining | hostile |
| --- | ---: | ---: | ---: | ---: | ---: |
| Job time | 15m16s | 16m11s | 12m20s | 13m49s | 16m30s |

The next question is whether the scheduled run stays below the limit of 90 minutes
for each job. One dispatched run cannot show the spread between hosts.

## 2026-12-29 — HTTP/2 step 6 on a simulated transport

The [driver](../crates/ritsu-http/src/h2/driver.rs) is private and compiled only
for tests. No public server, protocol selection or default changed. One owner
polls both directions. It processes at most 32 input frames, two field blocks
and 32 output frames per turn. A read split across turns delays launch until
its last reset. A join, not a reset, returns a child slot. An empty join set
completed immediately; polling that wait again panicked in the one-worker
short-I/O test. The driver now replaces the wait on wake.

- **Tests:** `cargo +stable test -p ritsu-http --lib h2::` exercises D1–D9 and
  D11–D14 plus cancellation, panic and shutdown, including 100 full response
  slots. `cargo +stable test -p ritsu-http-proto --test h2_clients` replays
  eight client event sequences. These are not interoperability results.
- **Model:** `cargo +stable test -p ritsu-check --test h2_mailbox` uses the
  same slot transitions under a Loom mutex. It checks conservation of one
  command across publication, selection, reset and close. It does not model
  transport delivery, the notifier or the executor. No new proof.
- **Limits:** The experiment reserves 5 MiB per connection before receiving,
  covering credit, page slack and scratch. It charges compacted heads, trailer
  reserves, encoded blocks and one outstanding command per stream. This is
  conservative admission accounting, not measured RSS. The response path uses
  at most 8 KiB per command and waits for flush before the next one. It uses
  bounded scans, not an optimized ready list. Cleanup assumes terminating
  polls and reports how many children remain after the wait.

Next: recheck on the replacement task core. D10 and real transport, differential,
soak and performance gates remain [step 7 work](http2-design.md#independently-landable-steps).

## 2026-12-29 — HTTP/2 in-memory peers and schedules

- `cargo +stable test -p ritsu-compat --features hyper --test h2_driver`
  runs the private driver against h2 0.4.21. Two 640 KiB echoes share one
  connection. The released client also checks HEAD, empty DATA, trailers,
  cancellation, early completion and drain. Two identical byte scripts against
  both servers agree: a missing method resets stream 1, stream 3 echoes body
  and trailers with 200, and GOAWAY ends at 3. DATA on stream zero instead
  ends the connection at 0 without dispatch (RFC 9113 §§6.1, 6.8, 8.1.1).
- `cargo +stable test -p ritsu-http --lib h2::` includes 48 seeded schedules
  and a sibling progressing past a zero window. A CONNECT 501 kept its head
  charge because no endpoint could return it. Release on flush only if no
  child or endpoint remains: a joined handler can hand its endpoint off.

These are tests, not proofs of fairness or interoperability on a network.
The raw replay uses the same HPACK decoder to observe both outputs, with
explicit expected fields. Next: a test listener for pinned h2spec and D10
before considering real transport.

## 2026-12-29 — HTTP/2 prior knowledge on loopback

`python3 scripts/h2spec.py` on macOS arm64 with the pinned v2.6.0 macOS
amd64 release: 146 tests, 139 passed, 0 skipped, 7 failed. The stable CI
suite checks the [case list and reasons](../scripts/h2spec.py) against
`target/h2spec.xml`, including unexpected passes. Five cases expect errors
instead of minimal processing on closed streams (including a skipped ID);
two expect rejection of deprecated self-dependencies. No change to the
protocol. A five-byte fixture lets the negative-window test run.

The ignored `h2_driver` test serves concurrent loopback connections on Ritsu
with independent simulated clocks. D10 checks rejection with the fixture
switched off and no HTTP/1.1 fallback or h2c upgrade when enabled. These
are default-suite tests, not proofs or a shipped server. They trust the
pinned tool and its JUnit ordering. Next: repeat on Linux and test ALPN
selection when a TLS entry point exists.

## 2026-12-30 — One service on the experimental HTTP server

`cargo +stable test --locked -p ritsu-compat --features unstable-h2 --test requests`
passed both loopback tests on macOS arm64. One exchange handler returned the
same 9,000 bytes over HTTP/1.1, h2 with ALPN and prior knowledge on TCP. Two
active TLS requests on different protocols finished during the same shutdown.
The [proposal](http2-api.md) keeps typed upgrades and the existing path separate.

`cargo +stable test --locked -p ritsu-http --lib` passed 32 tests with default
features. The existing `ritsu-compat --features hyper --test h2_driver` passed
27 with the h2spec listener ignored. These tests trust the loopback clients,
TLS configuration and runtime. They are not proofs or performance results.
Next: review the API and per-connection reservation before the adoption gate.

## 2026-12-30 — Idle admission on the experimental HTTP server

The [connection budget](http2-api.md#connection-memory) tests held 1,024
admission records per protocol separately at 512 MiB and 10,000 at 5 GiB.
Forty concurrent growers retained exactly 536,870,912 charged bytes before
release. The `idle_memory` test on stable 1.101.0, macOS arm64, counted
14,503 bytes per H1 connection and 40,121 per H2 connection in one run
(16 TCP connections each), below charges of 226,544 and 458,752 bytes.
These are allocator observations, not RSS bounds or timings.

Run the commands in the [proposal](http2-api.md#evidence-and-owner-decisions).
The HTTP library passed 35 tests, the driver 30 including TCP and TLS
(the h2spec listener runs separately), and requests 2. The accounting tests
trust the allocator and atomic operations; they are not a proof. Next: measure
how often page exhaustion interrupts healthy siblings under mixed load.

## 2026-12-30 — Native HTTP/2 comparison ready for Linux

`python3 perf/h2.py --native --smoke` passed on macOS arm64 with stable
1.101.0 for native and both hyper servers, plain and TLS. This checks replay,
not performance or full concurrency. The [screen](http2-measure.md) needs
at least three complete hosts per architecture. Will the client stay below
the pilot exclusion limits with 100 streams and the 1 MiB transfers?

## 2026-12-30 — Reuse confirmed empty stream reads

[Decision 0218](decisions.md#decisions) keeps the initial subscription and
retry but removes later idle receives from native stream polls. The owner
approved an exception after the [ARM repeat](http2-cpu.md): plain serial
CPU fell 3.5%, short of 5%; TLS fell 5.3%. The repeat's aggregate guards
held, but cell 10 TLS had only two complete hosts. No local timing.

Stable 1.101.0 on macOS arm64, `cargo +stable test --locked`:

- `-p ritsu --lib -- io::readiness idle_stream_ticket data_before_idle`:
  19 passed, 23 with `--features inline-readiness` before `--`. Includes
  real data before event delivery, migration, changed callbacks and wakers,
  budget deferral, interruption and driver failure. Two initial attempts,
  none over three idle polls. `-p ritsu --test split --test readiness`:
  21 passed including cancellation, competing readers, EOF and reset.
- `--manifest-path crates/ritsu/loom/Cargo.toml --test readiness`: ten
  model tests passed. `idle_skip_refreshes_or_consumes_the_edge` races
  detachment against replacement; removing refresh strands the new observer
  in the negative control. This models the queue, not kernel delivery or a
  proof of the flag. Progress assumes driver service and a later poll.
- `python3 scripts/subscription.py`: Verus verified 96 obligations per
  projection and the script rejected seven controls. These cover the retry
  protocol, not the decision to reuse the result.

Next: can a generation check [replace the subscription retry](http2-cpu.md#original-proposals-before-the-short-read-trial)
without adding more work than one receive costs?

## 2026-12-30 — HTTP/2 stream rate bounds

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/h2_streams.rs`
verified 35 obligations, including the production rate table over arbitrary
payment histories with monotone time. The stream section of `scripts/sync-control.sh`
rejected 15 production mutations and three false claims. `cargo +stable test
--locked -p ritsu-http-proto --lib h2::streams` passed 22 tests. These do not
prove every event pays the right bucket. Next: connect lookup and removal to
[the live table invariant](http2-proof.md) before composing frame processing.

## 2026-12-30 — HTTP/2 stream histories

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/h2_streams.rs`
verified 111 obligations on the production table, frame processing and history
clients, including cumulative wire credit conservation at every prefix. The
stream section of `scripts/sync-control.sh` rejected 30 production
mutations and three false assertions. `cargo +stable test --locked -p
ritsu-http-proto --lib h2::streams` passed 23 tests, including cancellation
between fragments with unread padded DATA. See [scope and assumptions](http2-proof.md).
Next: connect the frame and field adapters to the codec proofs. No driver
scheduling or performance claim follows.

## 2026-12-30 — Runnable ownership and wake obligations

[The queue and seat proofs](core-park-proof.md) cover the runnable multiset
and delivery obligations from publication under the lock to the chosen ring
endpoint. They do not prove when the system delivers a signal. With Verus
0.2026.12.27.fb52791, `python3 scripts/run-proofs.py --fresh` on
`crates/ritsu-core-proto/proofs/{queue,place,token,watch,room}.rs` verified
26, 28, 63, 197 and 7 obligations respectively, with no errors. The duty
proof uses tracked marks; the seat proof checks the shared Rust steps on
SC words. Source checks pin the calls between them. `bash scripts/check.sh
affected` passed all ten selected checks. Controls rejected 8 wrong queue
rules with the optional latest slot, 14 placement rules, 17 seat and
publication rules, 44 duty rules and 6 room rules.

The room proof establishes ordered grants, exact debits, corresponding
wake obligations and cancellation refunds under the lock. The combined
stock invariant remains open. Even for a freshly initialized `AtomicU64`,
the pinned std contract does not imply that `fetch_or(0, AcqRel)` returns
the initial value. How can we attach value permissions to the actual
Acquire/AcqRel operations without changing them to SeqCst?

Stable differential tests in `cargo +stable test --locked -p verus-memory
--test std_specs` compare drains, extension, guards and minimum entries to
plain models. These sample the [shared std assumptions](tcb.md#standard-collections-and-guards);
they do not prove them. `cargo +stable test --locked -p ritsu-core-proto`
with `--test runtime --test place --test room_check --test room_loom
--test call_loom --test runtime_loom` passed 38 tests, including bounded
Loom schedules. No performance claim.

## 2026-12-30 — Proof lanes, outside research and ARM on another machine

Merged since round 11, each with its own page and controls:
[HTTP/2 frames](http2-frame-proof.md), [WebSocket headers, limits and
encoder](websocket-proof.md), [scopes](core-scopes-proof.md) and the
[locked part of rooms](core-park-proof.md). These are executable proofs of
the production steps under the assumptions in [the trust list](tcb.md).
The balance of room units under weak memory is only a bounded model check.
It found an overflow in `Room::used`, a sampled count, now saturating.

Services got limits by default: one minute of grace for a child of a
supervisor and 30 seconds for a name lookup (decisions 0234 and 0235).

Five comparisons with other systems and papers kept the present shape:
[scheduler](research-scheduler.md), [HTTP/2 output](research-http2.md),
[limits for each connection](research-isolation.md), [I/O](research-io.md),
[ways to prove](research-verification.md).

Performance observation, not a promise: measurements on ARM now run on the
machine that `ARM_RUNNER` names. hyper on Tokio itself used 42 µs for each
small HTTP/2 reply there against 17 µs on the earlier machine, so ratios
from the two must not be compared.

Next: does a look only when movable work waits bring the new core to the CPU
of Tokio while help stays below 1 ms?

## 2026-12-30 — HTTP/1 wire boundaries across calls

The [HTTP/1 obligations](http-framing.md#http1-obligations) now distinguish
production scanner proofs from the outer protocol adapters. `head_size`
used the offered slice to reserve 4,096 bytes despite a 64-byte head limit.
It now sizes from the remaining budget plus bounded field prefixes. The
one-buffer test for a complete head still passes.

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/{framing,packed,field_line}.rs`
checks the shared code. Head and chunk folds preserve the wire debit across
splits; the encoder client reads back the normalized fields and framing with
an arbitrary suffix. This assumes a deterministic start-line callback,
validated application fields, a text-only Date and successful allocation.
`cargo +stable test --locked -p ritsu-http-proto --test proto --test chunk_boundary --test corpus --test properties`
passed 28 tests, including the public API paths and stored fuzz inputs.

Next: can the concrete start-line and Host checks be verified without
replacing the standard UTF-8 and IPv6 parsers?

## 2026-12-30 — Replace HTTP/2 streams before child join

`replace_at_100_concurrent_streams_before_join` failed on the first replacement
(100 children instead of 101). A closed stream's driver record still held its
receipt. Each false refusal spent one local reset; the 65th in a burst would
close the connection. Decision 0254 leaves the protocol and budgets unchanged.
Stable `cargo +stable test --locked -p ritsu-http --features unstable-h2 --lib h2::`
passed 28 tests, and `-p ritsu-http-proto --lib h2::` passed 41. Native smoke
and cell 2 completed plain and TLS in debug mode. These are tests, not proofs
or timings. Next: repeat all seven pairs on four Linux ARM hosts.

## 2026-12-30 — Accept HTTP/2 response pieces before flush

Decision 0256 stays open. Run `cargo +stable test --locked -p ritsu-http
--features unstable-h2 --lib pipeline:: -- --nocapture`. With ready writes
and full credit, a 64-byte reply took one transport write and one handler
wait instead of three each at `9456fa1d`. A 1 MiB download took 128 writes
and 65 waits instead of 130 each. Two full DATA frames plus framing exceed
the existing wire buffer. The two body copies remain. Counts assume a driver
turn after each pending handler poll, not a scheduler trace or timing.

The replay checks short writes, errors, cancellation, peer reset, sibling
progress, deadlines and charge release. The slot model checks only terminal
publication and close, not queue progress or transport delivery. Next: run
the [native screen](http2-measure.md) on both architectures and review the
[acceptance contract](http2-api.md#handler-contract) before adoption.

## 2026-12-30 — Share one HTTP/2 write across ready streams

In the [100-stream replay](http2-api.md#one-hundred-ready-replies), 61 turns
still cover admission, output and retirement. Compared with `86147cc6`,
mailbox locks fell from 7,249 to 1,300, child wakes from 198 to 100 and
transport writes from 109 to 10. A shared receipt withheld covered ends
on short writes (decision 0258); each stream now keeps its own terminal byte offset.
The native cell 2 smoke completed 6,400 replies
plain and over TLS with the client driver checks enabled. These tests do
not establish a CPU saving or prove concurrent wake delivery.
Decision 0257 awaits a repeat without client saturation.

## 2026-12-30 — Private HTTP/2 bulk replay

The [four-host screens](http2-measure.md#bulk-replay) on each architecture
missed the gate against hyper on Tokio. The server stays in tests and replay.
Use `cargo +stable test --locked -p ritsu-http --lib h2::` and
`cargo +stable test --locked -p ritsu-compat --features hyper --test requests --test h2_driver`.
`python3 scripts/h2spec.py` caught delayed connection credit after closed
DATA in 5.1/8 and 5.1/11. Immediate release restored the seven documented
differences without changing the check.

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/{h2_frame,h2_streams,hpack}.rs`
checks the frame paths, [stream machine](http2-proof.md) and HPACK. The driver must still
supply the exact DATA suffix, report real writes and enforce deadlines.
Can the [serial reply](http2-api.md#serial-reply-cost) transfer a charge
without double accounting or retaining uncharged bytes?

## 2026-12-30 — Timer delivery in the prototype

The [timer proof](core-timers-proof.md) checks the locked tree through a
whole due batch and the published minimum through alarm selection. Run
`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/timers.rs`
(41 verified) and `bash scripts/timer-control.sh` (19 rejected rules).
`cargo +stable test --locked -p ritsu-core-proto --test timers_loom --test alarm_loom`
checks eleven bounded cases including reentrant cancellation and an earlier
reset across stores. A wait longer than a day now rearms after the cap, and
the century fallback saturates near the end of the clock. No timing claim.

Next: connect the per-store observations to the concurrent waiter handshake.
The proof assumes clock arithmetic, fresh serials, correct lock and cursor
behavior and eventual driver and callback service.

## 2026-12-30 — HTTP/2 grant selection

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/h2_streams.rs`
verified 114 obligations including coalescing, queue admission and terminal
commits. `cargo +stable test --locked -p ritsu-http-proto --lib h2::streams`
passed 24 tests. The `h2_withhold` and `h2_lost_credit` negative clients
failed their assertions as intended. These are not production mutation runs.
The [proof](http2-proof.md) accounts for logical bytes, not storage lifetime.
Next: can the driver connect each page reservation to its final release
through cancellation and a short write?

## 2026-12-30 — HTTP/1 proof costs

[Two four-host comparisons](http-framing.md#http1-proof-costs) reject CPU
cost equivalence for round 16. The one-append mask passes at 125 B but not
4 KiB or 1 MiB. Chunked upload varied across hosts; the head/body loop change
alone exceeded the 3% gate. The subsequent empty-extension guard is untimed.
Run `python3 perf/h1cost.py` for counts, not speed. CPU measurements cover
in-memory operations, not sockets or end-to-end tail latency.

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/framing.rs
crates/ritsu-ws/proofs/{websocket,codec}.rs` checks the production paths under
the existing standard-library and allocation assumptions. Frame properties,
chunk boundaries and negative controls test those changes separately.
Next: measure the guard and recover single-pass masking without weakening the
append proof.

## 2026-12-30 — Mask bounds and HTTP/1 head results

[Assembly and counts](http-framing.md#mask-and-chunk-follow-up-obligations)
show a vector mask loop without the extra slice check and no intermediate
completed head return in the request parser. The append still copies first.
The same fresh proof command above reported 268, 58 and 134 verified,
zero errors and no new trust assumptions. Four mask, three scan and
one extension mutation were rejected. Targeted frame, property, client,
protocol and chunk boundary tests passed. Repeat the four-host comparison
before drawing a CPU conclusion.

## 2026-12-30 — Parallel negative controls

[Full Checks](ci.md#parallel-io-controls) on four CPUs reduced fresh I/O
controls from 1557 s to 280 s for the same round-16 workload. Sorting the
303 rejection lines from both logs gave no difference. A separate test
with a fake verifier checks that a successful mutant fails the pool. An
actual mixed solver-limit diagnostic also failed it. These are checks of
fault detection, not new proofs. The whole workflow still took 28 min 17 s.
Next: how does the larger round-17 set change the longest script?

## 2026-12-30 — HTTP/2 output links

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`
checks production stream selection and codec output together, including the
commit assertion, byte headroom over bounded selections, charged page
removal and the persistent terminal fact. See the [cuts and controls](http2-output-proof.md).
`cargo +stable test --locked -p ritsu-http --lib pipeline:: -- --nocapture`
reproduced 66 writes for 1 MiB and ten for 100 replies. These are replay
counts, not timings. The transport, Relaxed RMW effects, destruction and
same-authority relock are not proved. Can the mutex contract carry a
tracked mailbox authority through a suspended send?

## 2026-12-30 — Ready TLS reads and writes

[Source counts and reproduction](tls-proof.md#work-per-operation): 12 to 9
locks per ready read, 10 to 9 per small write. The two TLS roots verify
idle omission and first-batch conservation under the existing slot, queue
and FIFO contracts. All 37 controls were rejected and 67 targeted tests
passed. The alert, suspended close and rejection tests failed with deliberate
omissions. Neither lock implementation nor eventual wake delivery is proved.
Next: compare CPU and latency with the TLS case in `perf/h1cost.py`.

## 2026-12-30 — Interleaved TCP starts

[Dial trial and commands](dial.md): an immediate alternate-family answer now
wins at 250 ms after 1, 4, 8 or 16 silent entries in virtual time. The second
same-family server can lose one interval. The 2,000 generated races passed.
`python3 scripts/run-proofs.py --fresh crates/ritsu/proofs/connect.rs` verifies
stable permutation and first choices over the production steps; suppressing
the switch failed verification. This trusts the standard family query and
does not prove async scheduling. How often do isolated server failures rather
than family failures determine the remaining deadline in deployments?

## 2026-12-30 — Receiver slots and supervisor runs

[Proofs and commands](core-scopes-proof.md#reproduce): Verus checks restoration
of the task receiver, disposal on either side of finish, supervisor phase
changes and the sliding budget. Twelve new negative controls were refused.
`groups`, `rights`, `supervise` and `supervisor` passed; `group_check` checks
bounded schedules. Neither the ready-key contract nor a reported run end
proves concrete payload or destruction identity. Next carry that identity
through the waker, saved result and spawned-run adapters.

## 2026-12-30 — Redirect origin and header isolation

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/redirects.rs scripts/http-client-proof.py`
verified the [production steps](http-client-proof.md#redirect-fields) and rejected
10 new wrong rules. The header history covers arbitrary origin pairs and never
restores credentials. `cargo +stable test --locked -p ritsu-http --test client`
includes a return to the first origin. Authority parsing, text adapters and
async sequencing remain tested boundaries. Can a contract for derived key
equality connect canonical host bytes to pool lookup?

## 2026-12-30 — Waker call boundary

The [minimal probe](tcb.md#waker-identity-is-not-a-call-receipt) distinguishes
identity from a fresh notification. No axiom or runtime change. `python3
scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/{readiness,timers}.rs`
verified 111 and 41 obligations respectively, still only to sink or batch.
`cargo +stable test --locked -p ritsu-core-proto --test readiness --test timers_loom`
passed 5 native and 8 bounded tests. Can external specifications carry a
linear effect without changing the Rust signature?

## 2026-12-30 — Warm TLS sender work

[Counts and commands](tls-proof.md#small-exchange-work-counts): borrowing the
loan result and collecting both wakers at completion remove six 88-byte moves
and four locks per 125/125 exchange. The targeted TLS tests and six Loom cases
passed. Both Verus roots still verify the same contracts; concrete callback
delivery and transport behavior remain assumptions. Next rerun the four-host
CPU and p99 screen, including the two large transfers.

## 2026-12-30 — User package lists and compiler floor

`bash scripts/packages.sh` checked six Cargo lists and compared both licence
texts with the originals. This tests file selection, not delivery. On macOS
with the workspace lockfile, Rust 1.88 rejected `AtomicU64::try_update`
(E0658); the first stable version with that method, 1.95.0, checked the six
crates' tests and examples with `ritsu-compat/hyper,ritsu-tls/http` enabled.
On 1.95.0 and stable, `cargo test --locked -p ritsu-http --doc` exercised a
503 then 200 on loopback. `cargo test --locked -p ritsu-ws --test connection
chat_disconnects_only_the_stalled_reader` used bounded in-memory streams,
not kernel congestion. Which compiler and feature sets should the
[release checks](one-zero.md#api-comparison) support?

## 2026-12-30 — Idle HTTP input

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/client.rs scripts/http-client-proof.py`
verified 10 obligations and rejected five new [idle controls](http-client-proof.md#one-poll-input-check).
`cargo +stable test --locked -p ritsu-http --test client` passed 19 tests:
an exhausted checkpoint deferred but the first poll rejected waiting bytes.
The read and budget adapter is tested, not verified. Can a poll contract
show that the read itself supplied Pending?

## 2026-12-30 — Retained header storage

`python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/framing.rs`
verified 274 obligations, including [Headers::keep](http-client-proof.md#from-retain-to-compact).
Both new length controls failed as expected. `cargo +stable test --locked -p ritsu-http-proto --test proto retention_preserves`
passed, as did the client return-hop test. The name adapter still needs a
contract for mutable closure capture and the byte-to-text round trip.

## 2026-12-30 — HTTP/2 driver rearming

`cargo +stable test --locked -p ritsu-http --lib driver_poll_counts -- --nocapture`
[counted](http2-native-turns.md#counting-the-driver-after-rearming) 3 instead of 6
polls and no new timer operations per warm serial reply. At 100 streams it
counted 104 instead of 105 polls. The seeded schedules and TCP/TLS tests
exercise async sequencing; the output proof and controls cover synchronous
steps, not wake delivery. Does the lower serial count help CPU without
hurting p99 on both architectures?

## 2026-12-30 — HTTP/2 budget refunds

[Budget lifetime](http2-output-proof.md#budget-lifetime) now checks a
single address's live sum and the production grant and refund steps.
`python3 scripts/run-proofs.py crates/ritsu-http/proofs/h2_refunds.rs`
verified 13 obligations; `bash scripts/h2-refunds-control.sh` rejected four
wrong rules. `cargo +stable test --locked -p ritsu-check --test h2_budget`
passed three two-thread Loom cases including holder unwind. Can std RMW
contracts and scope-exit effects connect each actual subtraction to its
unique contribution without changing Relaxed ordering?

## 2026-12-30 — Informational API comparison

`RUSTUP_TOOLCHAIN=1.101.0 python3 scripts/api-diff.py origin/main` found no
breaks in 11 configurations against `af01a1c0`. In a temporary copy the
[controls](one-zero.md#api-comparison) exposed two breaks and a rustls
identity change; the latter needed locked metadata, not just rustdoc.
The [local cost](ci.md#public-api) supports running on changes pending a
cold Linux observation. These tests do not prove compatibility.

## 2026-12-30 — Direct wake requests by position

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/{timers,readiness}.rs`
verified 49 and 120 obligations. A due position now reaches one request on
normal drain after guard release. Selected readiness rows append in order;
the deferred deque drain is checked separately. The [one-call boundary](tcb.md#waker-identity-is-not-a-call-receipt)
assumes no polling or panic recovery. `bash scripts/timer-control.sh` and
`python3 scripts/readiness-proof.py` rejected 25 and 50 changes respectively.
`cargo +stable test --locked -p ritsu-core-proto --lib driver` passed 9 tests,
including repeated targets and a panicking callback. Can `Later` collection
and splitting preserve each position through shutdown?

## 2026-12-30 — HTTP/2 terminal relock

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`
verified 285 obligations and routines in the [output root](http2-output-proof.md#terminal-command).
Terminal success needs the command's covering flush; the first relock after
close fails under the [same-mailbox await contract](tcb.md#http2-driver-replay).
`bash scripts/h2-output-control.sh` rejected the four new production changes.
`cargo +stable test --locked -p ritsu-http --lib h2::` passed 60 tests,
including 36 reset, close and exit schedules. `driver_poll_counts` still
reported 3 and 104 polls. Can the std mutex contract carry the checked
resource through implicit guard drop without an async adapter assumption?

## 2026-12-30 — Local waits on the prototype core

The [local executor](local-executor-new-core.md) drives sockets and timers on the caller without a worker. Before promotion an idle or busy former owner stranded a read. `cargo +stable test --locked -p ritsu-core-proto --test local_executor --test local_park` passes all three handoffs including drop, nested and foreign waits, busy timer service and a Loom model of publication against a sticky interrupt. `--lib promotion_withdraws` checks the old key is gone with a second reader. These are tests, not an extension of the readiness or timer proofs; progress assumes kernel service and returning callbacks.

`--test task_cost local_wait_costs -- --nocapture` counted 32, 0, 0 owner allocations per 32 warmed spawns, timers and socket waits in both arms. Process call counts on macOS fell for both waits; see the [method and remaining cases](local-executor-new-core.md#counts-against-localexecutornew). No speed claim. How should another thread help a blocked private owner without adding a wake to every wait?

## 2026-12-30 — WebSocket refusals and cancellation cuts

`python3 scripts/run-proofs.py --fresh crates/ritsu-ws/proofs/{websocket,text,codec,port,ws_session}.rs`
passed all five roots. [Session histories](websocket-proof.md#session-obligations)
now include the production refusal step, the read-ahead expiry comparison and
an acquisition/return balance. `bash scripts/websocket-control.sh` and
`bash scripts/ws-session-control.sh` rejected the changed rules. The targeted
[WebSocket tests](websocket-proof.md#reproduction) passed 64 cases. Can the
verifier carry the lease return through implicit drop? The minimal scope-exit
postcondition still fails; destruction and wake delivery remain assumptions.

## 2026-12-30 — HTTP client pool boundaries

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/{client,idle,pool,redirects,url}.rs`
verified 89 routines and obligations across five roots. `python3 scripts/http-client-proof.py`
rejected 45 controls, nine new. `cargo +stable test --locked -p ritsu-http --test client --test url`
passed 27 tests. [Pool contracts](http-client-proof.md) cover keyed insertion and
checkout at an exact sampled age, not the map or the clock. The [adapter tests](tcb.md#http-pool-adapters)
include cancellation during connect and a reset after a stream write. Can a
reservation be tracked from the locked observation to creation of `Opened`
while also accounting for deferred drops?

## 2026-12-30 — TLS publication, suspended writes and loopback setup

The [TLS checks](tls-proof.md#reproduce) verified `transport`, `sender_history`
and `suspended_send` (27, 41 and 2 checks reported by Verus). The two
control scripts rejected 42 and 6 changes, including a premature completion,
missing guarded collection and two wrong resumed intervals. The slot proof
assumes the inner poll's physical prefix. Can the verifier connect it to
`Transfer` when the writer has moved bytes but has not returned a count?

`cargo +stable test --locked -p ritsu-compat --features hyper --test requests`
passed eight tests including the [loopback matrix](tls-proof.md#loopback-release-checks).
The targeted TLS library and nine test binaries passed 83 tests. These are
lifetime and protocol checks, not timing measurements or a proof of rustls.
ALPN defaults remain an owner decision.

## 2026-12-30 — Client open places

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/open_bound.rs`
verified 17 obligations. `python3 scripts/http-client-proof.py` rejected six
new controls. `cargo +stable test --locked -p ritsu-check --test pool_capacity`
passed three Loom tests; `cargo +stable test --locked -p ritsu-http --test client`
passed 24 client tests. The [count invariant](http-client-proof.md#open-capacity)
includes detached streams. Can the [atomic and destructor adapters](tcb.md#http-pool-adapters)
be connected to the two semaphore grant histories through cancellation?

## 2026-12-30 — Consumer archive rehearsal

`bash scripts/packages.sh` ran 23 example targets and 21 Rust snippets from
six packaged READMEs and the guide on macOS with stable Rust. The reader also
called the function-only snippets on loopback. These are tests, not proofs or
measurements. The [delivery plan](package-delivery.md) lists the local patches,
private replay manifest and repository fixtures that still separate this from
a registry install. Which runtime helpers should have their own public names?

## 2026-12-30 — Socket removal during delivery

The [prototype](core-readiness-proof.md#socket-removal-during-delivery) already
publishes a movable self-wake before source lookup. The [present core](driver.md#socket-removal-during-delivery)
could drop a forgotten read waker on the owner before requeueing its task.
Both listener implementations failed with the old removal body. Teardown
now takes those wakers when dispatch holds another reference.

`cargo +stable test --locked -p ritsu -p ritsu-core-proto --lib removal_during_delivery -- --nocapture`
passed on macOS, including the expected failure with a retained clone.
Repeat for `-p ritsu --features inline-readiness`. These are native schedules,
not proofs; they assume kernel service and returning selected callbacks.
Can the checked batch history cover the last source reference through removal?

## 2026-12-30 — Semaphore selections and requests

`python3 scripts/run-proofs.py crates/ritsu/proofs/semaphore_history.rs`
verified 53 obligations including dependencies. [Grant histories](record/primitives.md#semaphore-grant-histories)
are strictly increasing from registration; a budget-only pending poll is
not registration. `bash scripts/sync-control.sh` rejected lost capacity,
a free take at zero, skipping the head, dropped forwarding, stale replacement
and skipped dispatch. `python3 scripts/fair-queue.py` checks unlock order.
`cargo +stable test --locked --manifest-path crates/ritsu/loom/Cargo.toml --test credit`
passed 11 bounded models including panic and cancellation. These do not
prove implicit Drop, callback containment or scheduling. Can the generated
cleanup across both HTTP admission waits be connected to these steps?

## 2026-12-30 — Shared queue when every worker blocks

`cargo +stable test --locked -p ritsu-core-proto --test lookout --test lookout_park`
passed seven native cases and eight Loom/Shuttle checks including six
expected failures. All six socket/timer cases timed out at `ce4c8278`.
With `--features counters --test counters` the settled idle second had no
worker looks or lookout wakes. `python3 scripts/run-proofs.py
crates/ritsu-core-proto/proofs/lookout_park.rs scripts/lookout-control.sh`
verified ten obligations and rejected eight wrong steps. The
[production gate](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue)
proves arming and sampled eligibility, not scheduling or callback return.
Does the [extra cost per sleep](task-core-blocked.md#counts-not-timings)
fit the CPU and p99 limits on both architectures?

## 2026-12-30 — Paired HTTP/2 DATA

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`
verified 301 obligations; `bash scripts/h2-output-control.sh` rejected the
[output controls](http2-output-proof.md#paired-ownership). Destruction,
transport and row dispatch remain [adapter obligations](tcb.md#http2-driver-replay).
The [warm replay](http2-measure.md#warm-download-replay) counted 34 instead
of 66 writes per MiB plain and below TLS. The serial small and 100-ready
controls did not grow. Does the native screen show a CPU gain without a
p99 cost, and which Linux syscall counts change?

## 2026-12-30 — Channel and lock histories

Run `python3 scripts/run-proofs.py crates/ritsu/proofs/{fifo_requests,reply_history,handoff_history,rwlock}.rs`
and `bash scripts/history-control.sh` for the [serialized histories](record/primitives.md#channel-and-lock-histories).
`cargo +stable test --locked -p ritsu --test reader_requests` exercised two
refreshed readers sharing a panicking target. `cargo +stable test --locked --manifest-path crates/ritsu/loom/Cargo.toml --test observer_history`
passed four bounded races. Neither proves implicit destruction, callback
containment or repoll. Can the journal track overdue identities through a
same-ticket retry without treating physical space as admission?

## 2026-12-30 — First HTTP/2 receipt check

[Replay](http2-native-turns.md#first-receipt-check) saved one mailbox lock
on a warm reply and on the response to a MiB upload. No timing inference.
`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`
verified 301 obligations including direct acquisition and a stale signal;
`bash scripts/h2-output-control.sh` rejected the negative controls.
[Wake delivery](http2-output-proof.md) remains an adapter assumption.
Can page consumption cost fewer probes without relying on the next caller
being another read?

## 2026-12-30 — HTTP/1 connection permits

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/{http_server,client}.rs scripts/http-{server,client}-proof.py`
for the [server history](http-server-proof.md#across-requests) and
[checkout from Poll](http-client-proof.md#one-poll-input-check).
`cargo +stable test --locked -p ritsu-http --test server --test close --test upgrade --test client --test duplex`
exercises async wiring, not all schedules. The TCP future layout check is
separate from CI's idle memory limits. Can a coroutine contract relate the
pinned, unconstrained read to the same stream on cancellation? Actual polls,
timers, panic capture and decoder observations remain adapter obligations.

## 2026-12-30 — One report before a new wait

`python3 scripts/run-proofs.py crates/ritsu-core-proto/proofs/readiness.rs`
checks the exact ticketed store at unlock; `python3 scripts/readiness-proof.py`
rejects losing a refused ticket, ignoring a live one or returning the wrong
side. `cargo +stable test --locked -p ritsu-core-proto --lib attempt_tests`
replays [one intervening clear](core-readiness-proof.md#one-report-without-a-retry)
with and without promotion. The per-report assertion fails, not a proof
of stranded data. Kernel delivery, atomics and the moves map remain
[boundaries](tcb.md#new-core-attempt-boundary). How should an operation
retain retry debt after another reader clears readiness?

## 2026-12-30 — Location bytes to the next request

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/{redirects,url}.rs crates/ritsu-http-proto/proofs/framing.rs`
verified 84, 11 and 284 obligations respectively. The [redirect history](http-client-proof.md#redirect-fields)
uses the production parser, permits, text closure and packed pass. The shared
framing context exhausted the solver budget in `read_head`; a separate solver
for that routine passed without changing its contract or budget.
`python3 scripts/http-client-proof.py` rejected 67 changes, including hiding
an origin change from the closure. `bash scripts/http1-control.sh` rejected
both length mutations. `cargo +stable test --locked -p ritsu-http --test client redirect`
exercised the async path, including a scheme change at a fixed IPv6 host and
port. The [string contracts](tcb.md#http-redirects) and Rust ownership remain
boundaries. Can the same history cover lookup and request serialization?

## 2026-12-30 — HTTP/2 budget owners

`python3 scripts/run-proofs.py crates/ritsu-http/proofs/h2_{refunds,output}.rs`
checks [live slots](http2-output-proof.md#budget-lifetime) over completed
ledger calls, including non-LIFO shrink, page handoff and final debit.
`bash scripts/h2-refunds-control.sh` rejects reusing a slot, retaining the
old amount or spending a page twice. `cargo +stable test --locked -p ritsu-check --test h2_budget`
exercises the atomic adapter under bounded Loom, not all histories. Can a
Relaxed RMW contract open the invariant at the actual successful update?
The [adapter and implicit destruction](tcb.md#http2-driver-replay) remain
outside the proof.

## 2026-12-30 — Immediate shutdown and local event checks

`cargo +stable test --locked -p ritsu-core-proto --lib -- immediate_refusal long_local_turn inventory_excludes hostile_wakers`
reproduced a queued body running between E1 and E2, a missed local look after
50 µs, a retired entry counted as live and a panic escaping timer cancellation.
All four now pass. The local test backdates the last look, not a measurement.
`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/closing.rs scripts/closing-proof.py`
verified 34 obligations and rejected 21 wrong rules. [Worker decisions](task-core-shutdown.md#results-and-remaining-checks)
assume phase visibility and returning callbacks; the proof does not cover
worker exit. What do the extra clock reads cost with a busy local queue?

## 2026-12-30 — Observed empty before a quiet wait

`python3 scripts/run-proofs.py crates/ritsu-core-proto/proofs/readiness.rs`
checks the last clear at a quiet row and the [first failing generation
distance](core-readiness-proof.md#observed-empty). `scripts/readiness-proof.py`
rejects refreshing the snapshot and shortening the generation. `cargo +stable
test --locked -p ritsu-core-proto --lib attempt_tests` exercises competing
reads, replacement and cancellation across promotion; `--test sockets
successor_watch_reports_data_already_present` checks a new kernel watch.
These are not proofs of migration. Can a pre-call observation be bound to
its source without assuming a [snapshot lifetime](tcb.md#new-core-attempt-boundary)?

## 2026-12-30 — FIFO admission and overdue tickets

`python3 scripts/run-proofs.py crates/ritsu/proofs/fifo_requests.rs` checks
[one journal](record/primitives.md#channel-and-lock-histories) from empty
through a lost retry, rejection at one free slot and acceptance in order
1, 3, 2. `bash scripts/history-control.sh` rejects ignoring reservations,
changing the retry key and recovering a ticket twice. `cargo +stable test
--locked -p ritsu --test native_sync -- losing_a_race exclusive_orphan`
exercises both directions. The range adapter and exclusive borrow remain
[assumptions](tcb.md#channel-and-lock-adapters). Can the linear session
record a forgotten handle without recovering its payload permission?

## 2026-12-30 — TLS publication and WebSocket terminal reports

`python3 scripts/run-proofs.py --fresh crates/ritsu-tls/proofs/{transport,suspended_send}.rs crates/ritsu-ws/proofs/ws_session.rs`
verified 30, 2 and 176 obligations. Run `bash scripts/tls-control.sh`,
`bash scripts/tls-send-control.sh` and `bash scripts/ws-session-control.sh`
for the alternate handle, resumed cursor, phase and conversion controls.
The [TLS checks](tls-proof.md#open-compositions-and-attempted-checks) preserve
an owned handle, not the identity behind its mutex or the physical effects
of a pinned poll. [WebSocket reports](websocket-proof.md#shutdown-and-peer-waits)
preserve distinctions by I/O kind; the adapter and actual timer service are
tested. Can a poll contract relate the registered deadline and physical
progress before and after cancellation, rather than just the final result?

## 2026-12-30 — HTTP/2 upload probes

`cargo +stable test --locked -p ritsu-http --lib warm_upload_counts -- --nocapture`
replays a [warm POST](http2-native-turns.md#one-less-probe-between-upload-pages)
with 63 fewer mailbox locks. `python3 scripts/run-proofs.py crates/ritsu-http/proofs/h2_output.rs`
checks when the last page may give a wait hint, not delivery by `Notify`.
Does that saving register on both architectures with real window remainders?

## 2026-12-30 — HTTP client lookup and idle ownership

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/redirects.rs crates/ritsu-http/proofs/client.rs scripts/http-client-proof.py`
checks first-field lookup through redirect histories, target handoff and
preservation of the supplied owner at idle admission. Controls skip a match,
change a target and lend without a permit. `cargo +stable test --locked -p ritsu-http --test client -- redirects_are bytes_sent_between`
tests delivery and budget exhaustion. Rust keeps the exclusive borrow inside
checkout. [Open attempts](http-client-proof.md#open-composition-obligations) concern Host
formatting and pinning: how can the actual writes and the poll of `fill`
be linked to these steps without assuming their results?

## 2026-12-30 — Paired pool reservations

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/open_bound.rs crates/ritsu/proofs/semaphore_history.rs scripts/http-client-proof.py`
verified 22 and 53 obligations and rejected ten capacity mutations among the client controls.
The [paired decision](http-client-proof.md#open-capacity) preserves both bounds given serialized counters and owned releases. The semaphore history stops at the wake request.
`cargo +stable test --locked -p ritsu-http --lib pool::tests` checked a provisional refund and cancellation with both queues occupied. The client and Loom pool capacity tests passed. How can generated cancellation and guard destruction be connected to these steps without assuming the releases?

## 2026-12-30 — In-flight steals and retirement

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/queue.rs`
verified 28 obligations (29 with `--cfg 'feature="wake-slot"'` passed to
Verus). `python3 scripts/queue-proof.py` rejected 12 changes, including
rotation without loss. `cargo +stable test --locked -p ritsu-core-proto --test runtime --test shutdown`
passed 32 tests with and without `--features wake-slot`. The induction
covers separate collection and delivery and the locked retirement choice,
not the destructor. No new trusted declarations. Can a receipt link an
opaque wake to the same live allocation through cancellation? The
[reduced failures](core-park-proof.md#from-a-queue-value-to-a-task-allocation)
also separate queue identity from stock accounting.

## 2026-12-30 — Ready HTTP/2 upload bursts

`cargo +stable test --locked -p ritsu-http --lib upload_counts -- --nocapture`
counts [two ready pages](http2-native-turns.md#ready-upload-bursts): 64 delivery
wakes still require 64 distinct input turns with DATA. Splitting the second
page at one byte saves 32 receives versus the same split before read-ahead,
not a wake or update. `python3 scripts/run-proofs.py crates/ritsu-http/proofs/{h2_output,h2_refunds}.rs`
checks the suffix split and existing page and charge rules, not socket
readiness or notification. How often is another header already available
when a real peer spends its last window bytes?

## 2026-12-30 — HTTP/1.1 request bytes

`python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/{redirects,upload_cursor}.rs crates/ritsu-http-proto/proofs/framing.rs scripts/http-client-proof.py scripts/http1-control.sh`
verified 90, 8 and 289 obligations respectively and both control suites.
The [production steps](http-client-proof.md#request-bytes) cover the permit's
Host string, packed append, writing the request from byte slices and every
prefix of accepted writes through the first queued piece. `cargo +stable test --locked -p ritsu-http --test client -- short_writes_preserve` compares a complete
request and coalesced body at every write limit. This is a test of the
[adapters](tcb.md#http-request-bytes), not an end-to-end proof. How can the
`AsRef` conversion and dropped pending writes be linked without assuming
their results?

## 2026-12-30 — Blocking worker service

`python3 scripts/run-proofs.py crates/ritsu/proofs/pool.rs` checks
[worker or pending notice](blocking-proof.md#between-unlock-and-notification)
and distinct reply positions across claim, settlement and worker return.
The `unlock_gap` and `elastic_gap` controls fail when the submitter's notice
is excluded: one job can wait behind one sleeping worker before notification.
`cargo +stable test --locked -p ritsu --lib blocking::` and `cargo +stable test
--locked -p ritsu --test blocking` exercise retirement, failed starts, panic
and shutdown. Can a temporal proof connect eventual notification and returning
callbacks to the FIFO rank without assuming repeated dequeue?

## 2026-12-30 — Timer registration decision

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/timers.rs`
verified 50 obligations. `bash scripts/timer-control.sh` rejected 26 changes,
including skipping a tie in the [registration decision](core-timers-proof.md).
The existing clock and publication boundaries still apply. The local contract
does not establish concurrent coverage. What connects the decision to a
particular wait across changes to other stores? Driver service stays assumed.

## 2026-12-30 — Cover new timer minima during a scan

Each new store minimum now checks the queue holder. `registration_during_scan`
failed before and passed after on Loom and the native fixed-wait path. See
[coverage and operation counts](core-timers-proof.md#coverage-through-a-wait),
not timings. `python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/{timers,watch}.rs`
checks 54 and 198 obligations. `bash scripts/timer-control.sh` rejects 28
changes; `python3 scripts/duty-proof.py` rejects 45. The unbounded SC window
proof needs the native observation and retry adapters. Can the same tracked
invariant span the actual scan loads, role borrow and wake or rearm?

## 2026-12-30 — Who wakes a worker left at shutdown?

Stopping the lookout at the shutdown limit stranded a worker waiting inside
its poll. The prototype now closes the driver too. A socket reports closure;
a sleep or scope alarm that sees closure after registration uses the process
queue. The first scope alarm can no longer overwrite its successor. See the
[skipped-wake audit and commands](core-skipped-wakes.md#defects-found)
(decisions 0338–0340).

- **Tests and models.** `lookout` and `shutdown` exercise real threads. The
  scope test replays the overwrite on one thread. `timers_loom` races the
  production store against a model of the close mark, not `Driver::close`.
  Shuttle's `an_offer_during_a_search_is_not_forgotten` passes with the
  watcher; the audit reports a stuck first seed without it.
- **Proof boundary.** The [checked role read and SC wait invariant](core-timers-proof.md#coverage-through-a-wait)
  do not prove native delivery or the handoff at close. Timely service still
  needs [scheduling and returning callbacks](tcb.md). The earlier lookout
  repeats ([x64](https://github.com/mkusaka/ritsu/actions/runs/52702993808),
  [ARM](https://github.com/mkusaka/ritsu/actions/runs/52702998205)) measured
  [lookout cost](task-core-blocked.md#small-form-screen-2026-12-30-before-measurement), not these fixes.
- **Mutation follow-up.** `22bb0ded`, `463d682f` and `25c2c7e9` add tests for
  reader overflow, packed headers, trailers, frame growth, HTTP/3 fields and
  QPACK limits. [Six equivalent changes](mutation-gaps.txt) are accounted for
  separately. `bash scripts/http1-control.sh` adds a negative control for the
  executable `head_size` proof. `44621124` adds workflow linting and a
  seven-day minimum age for action updates.

When a searcher finds work, is it worth waking another for a second offer
rather than waiting for the watcher? [Neither policy was timed](core-skipped-wakes.md#open-the-muted-call-for-spare-work).

## 2026-12-30 — Public capacity wakes are retries

The ten [admission ports](../crates/ritsu-core-proto/src/runtime/retry_tests.rs)
failed against the prototype grant wait and passed with `retry_seat`. Run
`cargo +stable test --locked -p ritsu-core-proto --lib retry_tests` for those,
refusal before cancellation and coexistence with FIFO grants. `--test room_loom
retry_ -- --nocapture` covered 73 executions in five bounded races, including
panic versus cancellation and two returns settling together. These are not
proofs of the stock atomics or callback progress.

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/room.rs scripts/room-proof.py`
verified 22 obligations and rejected six FIFO and ten retry controls. See
[locked history claims, assumptions and operation counts](core-park-proof.md#retry-admission).
The public runtime is unchanged. Will all ten original cases pass through
the adapter at the next rehearsal, including result and cleanup ordering?

## Mixed capacity waits

2026-12-30 — Decision 0341 rejects strict grant priority. By inspection of
`Room::serve` in `517a45fd`, hold the only seat, park a retry, then queue a
scope grant. Release the seat and consume the grant. The FIFO step debits
the seat before retry selection, so the original state recurs with a new
holder. Repeat with another grant: the retry never gets a wake, even if all
holders finish promptly. The mixed test instead drops the grant with no
successor queued. Counting debits and bounding callback chains do not prove
progress. How can both lines get turns without reserving a seat for a retry?

2026-12-30 — The grant-first rule above failed the review schedule: queue a
fresh grant before each return and an older retry never wakes. The opposite
priority starves grants. With one and three seats, `cargo +stable test --locked
-p ritsu-core-proto --lib flood_` failed both grant floods under the first
rule and both retry floods under the second. Alternating contested seats
passed all four. `--lib retry_tests` passed 18 cases including the ten ports,
a stolen offer and an idle receiver. `--test scopes --test scope_time --test
limit` passed 28. `--test room_loom retry_ -- --nocapture --test-threads 1`
explored 228 executions across eight races, including expiry versus poll,
stale expiry and failure versus cancellation. The model supplies the timer
callback; the idle regression uses the real process timer.

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/room.rs scripts/room-proof.py`
verified 28 obligations and rejected 18 controls including both fixed
priorities. The [selection bound](core-park-proof.md#retry-admission) assumes
valid locked inputs and counts older rearmed retries, not successful
admissions or elapsed time. The stock scan formerly in `try_take` remains
unverified under `attempt`; the handoff bit set by `compete` when another
caller spends an offer is also outside Verus. Is the cost of expiring mixed
offers acceptable at the adapter rehearsal? No performance result yet.

## 2026-12-30 — Recovery moves a registration, not an input

- **Proof.** [Future loans](record/primitives.md#future-loans-at-the-lock-boundary)
  follow the production FIFO recovery step, grant and cancellation cuts.
  Run `python3 scripts/run-proofs.py crates/ritsu/proofs/{fifo_requests,acquire_call,lock_handles,rwlock}.rs`
  and `bash scripts/history-control.sh`. Returning a share twice fails on a moved right.
- **Tests.** `cargo +stable test -p ritsu --test native_sync -- poll_cut exclusive_orphan`
  checks drop points and terminal repolls. The Loom `retry` replacement race
  now calls the same recovery step. Neither test proves all interleavings.
- **Boundary.** Can the [poll and scope-exit contracts](tcb.md#channel-and-lock-adapters)
  transfer each permission through the real wrapper? That association remains
  assumed, including cleanup on unwind. No runtime fields or allocations added.

## 2026-12-30 — HTTP/2 request pages and cancellation

`h2_streams` checks the cancelled row's entire held balance and the surviving
rows. `h2_output` checks the [DATA adapter and page induction](http2-proof.md#request-body-cuts)
through partial reads, owned chunks and discard. The linked page gives the
commands and negative controls. Driver tests cover cancellation after a wake;
a table test fills the shared connection window with 17 unread streams.
Neither is a liveness proof. Can the [mailbox boundary](tcb.md#http2-request-pages)
carry a notification obligation through relock or endpoint destruction?

## Five first programs

2026-12-30 — Five external path consumers exercised loopback chat with
SIGINT, JSON with two connection slots and a timed blocking job, 50 HTTPS
paths with eight active requests, a bidirectional split WebSocket relay and
a cancelled file copy. The first HTTPS client implemented `Connect` by hand:
default rustdoc hid the `ritsu-tls` feature. The same fixture passed with
`HttpsConnector` and `future::buffered`. These are smoke tests, not proofs
or throughput measurements. The TLS fixture trusted a local test root.

Recheck the [examples](coming-from-tokio.md#first-programs) with
`cargo +stable test --locked --doc -p ritsu -p ritsu-http -p ritsu-tls -p ritsu-ws --features ritsu/signal,ritsu-tls/http`
(93 passed on macOS). Should the owned write keep the short name? See the
[ranked proposals](api-review.md#five-first-programs-ranked-proposals).

## TLS split wake and resumed output

2026-12-30 — [Reproduction and limits](tls-proof.md#reproduce). Verus checks
registration, detachment and dispatch on the production pair, send error
installation through both reports, and the collected prefix across a later
record drain. All four roots passed fresh. The two control scripts rejected
missing wakes, a lost failure, a premature drain and the earlier controls.
The targeted TLS tests passed (67), as did six bounded Loom cases. These
are not proofs of callback service, pinned I/O effects or the rustls alert
queue. How can the close request and the ciphertext FIFO share a history
when rustls may already have queued a fatal alert?

## Repeated retry losses

2026-12-30 — Decision 0347 rejects `df213da7` by inspection. Hold one seat,
park retries A then B, and keep a grant queued. Return the seat to a grant,
queue the next grant and return the seat again. Before A polls, an immediate
submission takes the offer (`State::compete`). Poll A: `Ticket::poll` rebinds
its original number before B. The immediate holder returns the seat to a grant
and the cycle repeats. All holders return and every notified task polls, but B
never wakes. The selection bound `2(a + r) + 1` grows with every rearm `r`.
One shared order retaining lost tickets has the same problem for a later grant.
The 10 ms timer can rescue a grant if an offer goes unused and no more seats
return. It does not run without mixed offers; even a stale alarm may retain its
allocation until expiry. It cannot rescue B after a take. Can a lost retry
keep its place without indefinitely delaying another ticket?

## HTTP/2 receive credit trial

2026-12-30 — The [stream fixture](http2-window-sharing.md) reproduced a
reader stalled at zero bytes beside 17 unread bodies. With 6,553,500 bytes
of connection credit the reader consumed 65,536 bytes even beside 99.
Run `cargo +stable test --locked -p ritsu-http-proto --features unstable-h2 --lib h2::streams::tests -- --nocapture`.
These tests assume storage and peer service, not wire delivery. Is the extra
memory worth the progress under a measured upload workload?

## FIFO capacity handoff

2026-12-31 — `cargo +stable test --locked -p ritsu-core-proto --lib retry_tests::rejected_`
failed twice on `df213da7`: a younger grant got the first wake, and an
immediate take spent A's offer before poll. Now all 21 admission tests pass
(`--lib retry_tests`), including the ten rehearsal ports. In the ports an
immediate refill of the last assigned seat must fail; the selected waiter
can refill inside the callback. The original ten still pass on the unchanged
public core, not through a replacement adapter. `--test room_loom --
--nocapture --test-threads 1` passed 13 cases, including 813 executions of
return versus cancellation and immediate submission. This is bounded testing.

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/room.rs scripts/room-proof.py`
verified 20 obligations and rejected 12 controls. With `a` older runtime
tickets at most `a` returned seats pass, regardless of immediate traffic.
[Proof premises and static counts](core-park-proof.md#retry-admission):
stock hits still take 33 instructions to acquire and 25 to return on arm64
macOS. No timing claim or proof of the stock atomics or wake delivery.
At this point the public `Full` rule was open; it was later [settled for
replacement](task-core-stage2.md#owner-decision-capacity-handoff).

## Capacity handoff during waker replacement

2026-12-31 — Reject `564ff55e`: A's displaced waker owns the only seat.
Dropping it releases the seat to A, whose replacement waker panics before
scheduling. Delivery refunds A; the running poll saw neither service nor
closure and returned `Pending` with a dead number. The new regression was
red on that revision. The revised poll decides from the locked state after
foreign code: keep a waiting binding, claim, report closure, or enroll once
from scratch. No retry loop, priority change, expiry, or change to `Full`.

### Foreign code at the line boundary

| Call outside the room lock | What it can change before control returns |
| --- | --- |
| Cooperative `wake_by_ref` before an unregistered take (also in the retry adapter's checkpoint) | Can take or release capacity, enroll or cancel other waits, or close; this operation has no ticket yet, and the budget path supplies its own notification rather than parking a ticket. |
| `Context` waker clone before locking, including preparation after a refund | A raw clone can run arbitrary code or unwind; it can release, claim or withdraw other tickets, trigger delivery and refund of the saved ticket, or close; the next decision reads the current state under the lock. |
| Drop of the displaced binding | Can synchronously return a seat, select or refund this ticket, or close; the poll rechecks all of those outcomes after disposal. |
| Drop of an unused binding after claim, direct take, closure or ticket exhaustion | Can do the same, but the result is already decided and no binding is about to be parked. |
| `Later::run`, including from a return, rejection, close or cancellation | Wakes can poll or drop other futures, claim or return a selection, enroll new tickets, or close. A successful claim or withdrawal wins over a subsequent failed wake for the same number. A panic hook and the discarded payload's destructor can also reenter before the refund; refund consults the locked state and forwards only live reservations. |
| Retirement of a withdrawn waker (or a discarded deferred wake) | Its destructor can reenter or panic; removal and forwarding are already decided, and `Take::drop` and `Place::drop` deliver forwarded notices before retiring their own binding. |
| Destruction of a captured future or of a scope/runtime permit | `Take` contains no user future; the enclosing adapter's destructor can take, release, close, or cancel before or after `Take::drop`. Task and scope cleanup can defer delivery until after internal cleanup. No room lock is held across user destruction. |
| Scope close/deadline observers polled alongside admission | Separate from the FIFO: their clone, retirement and notification can also reenter. The proof boundary is the room's locked decision, not the whole surrounding future. The admission looks at its ticket again after them. |

All 22 tests in `cargo +stable test --locked -p ritsu-core-proto --lib retry_tests`
pass with the repair. `cargo +stable test --locked -p ritsu-core-proto --test
room_loom -- --show-output --test-threads=1` passed 16 tests. The two- and
three-waiter replacement matrices explore 64 and 384 callback/withdrawal
cases, respectively, with 1,272 and 13,938 complete executions. They include
a return from the displaced destructor (which can also panic), independent
wake behavior per waiter, and optional concurrent withdrawal of a successor.
Separate cases race refund against claim and close the room from a fresh
waker clone. These are bounded checks of the actual room, not arbitrary
callback execution or liveness.

The Verus [room proof](core-park-proof.md#retry-admission) verified 21
obligations (`verus --cfg verus_only crates/ritsu-core-proto/proofs/room.rs`).
It includes withdrawal and refund of the watched number and counts refunds
of other tickets toward the service bound. Public adapter wiring still needs
rehearsal. The [last assigned seat's `Full` behavior](task-core-stage2.md#owner-decision-capacity-handoff)
was later settled for the replacement.

The integration review found the same loss one level up. `Scope::reserve`
registers one waker with the line and then with the close observer. If the
last old clone sat in the observer, its drop returned the seat after the line
had decided to wait. The replacement panicked once, the refund removed the
ticket and the outer poll returned `Pending`. The admission now looks at its
seat again before it waits.
`a_scope_observer_cannot_strand_the_admission_during_waker_replacement` failed
without that look and passes with it, alone and with one or two successors.
This is one test schedule on one thread, not a proof of the composed future. A
caller that polls an admission beside registrations of its own needs the same
care, and a waker that fails after the poll has returned can still lose it.

## Proof assumption audit

2026-12-31 — [Inventory, counterexamples and limits](proof-assumptions.md).
Of 50 local declarations, ten were removed and one was narrowed to the
completed child wait. At `usize::MAX` and with a nonempty ghost queue the
old scheduler stubs each proved `false`; the vstd operations reject both.
Verus checked `watch` (204), `readiness` (131), `task_rights` (83) and
`children` (13). Reproduce with `python3 scripts/run-proofs.py --fresh`
followed by the four root paths. `cargo +stable test --locked -p verus-memory
--test checked_utf8 --test std_specs` passed eight tests. The new cases
include truncated UTF-8, zero-sized drains, poison, rotation and wrapping.
They do not prove std, native lock semantics or progress. Can the driver
supply each registration credit directly from its source and timer stores?

## HTTP/2 outcome, pool delivery and solver margin

2026-12-31 — The [driver history](http2-output-proof.md#one-logical-outcome)
keeps one logical result through cleanup and exit. The [pool history](http-client-proof.md#permit-delivery)
conserves grants across return and selected cancellation. Native wake service
and peer delivery remain outside both proofs. The pool passed eight bounded
Loom tests and 26 client tests. The two HTTP/2 crates passed 75 driver and
64 protocol tests with `cargo +stable test --locked -p ritsu-http -p
ritsu-http-proto --lib h2::`.

The combined stream proof first exhausted its solver limit in DATA handling.
Separate classification, receive accounting and reset composition at their
checked cuts; separate frame header and payload gathering in the proof
client. The three HTTP/2 roots verified with Verus `--output-json
--time-expanded`. Their highest use was `Streams::process` in `h2_output`,
20,388,292 of 30,000,000 units (67.96%) on macOS. No contract or limit was
weakened. Confidence on Linux still depends on its own verification.

## HTTP client completion after early input

2026-12-31 — On the old client, independent assertions saw a five-byte
`CONNE` prefix handed over as a tunnel, trailers from the preceding response
visible after a failed request, and `finish_request` succeed on that failed
request. The review also saw a full write with a still-pending flush reach
handoff after the five repairs. `accepted_tunnel_flushes_the_request_before_handoff`
uses a buffered transport that suspends its first flush. The client must finish
writing and flushing before returning the tunnel; a completed output queue is
not a flush receipt. The tests check the scripted I/O and client decisions,
not peer receipt. See decisions 0363 and 0364 for write-only upload completion
and keeping damaged responses failed.

## Idle connection allocation census

2026-12-31 — [Method and owner tables](connection-memory.md). Build the
isolated `perf/connmem` workspace on stable in release mode and run
`python3 perf/connmem/check.py`. On macOS arm64 the 17 KiB TLS prototype
saved 1024 requested bytes on both cores at 95 busy allocation calls in
either arm. The stream tests passed. These are allocator observations and
tests, not proofs or speed measurements. The default stays at 18 KiB. Does
fragmentation change p99 or CPU on Linux x64 and ARM?

## macOS counter test isolation

The macOS workspace test shared the prototype's process-global counters
between unit tests. `cargo +stable test --locked -p ritsu-core-proto
--all-features --lib` reproduced the CI failure: the observation test found
40,016 polls where it expected 40,000. The macOS readiness suite and the
optional whole-workspace demo repeat now run the prototype with nextest,
which starts a fresh process for each test. The rest of the workspace still
uses Cargo's test harness. This is test isolation, not a runtime change or a
proof. Recheck the macOS readiness and whole-workspace demo jobs on Actions.

## Private TLS input after setup

2026-12-31 — [Counts, scripts and limits](tls-idle.md). The `ritsu_tls_idle`
experiment cut the idle census from 36,401 / 34,929 to 11,954 / 10,514
requested bytes, not a cap after bulk traffic. Both arms took 90 allocation
calls over the final 15 pairs. Four TLS proof roots passed, including the
replacement decision and suffix under bounded read contracts. All 68 targeted
TLS tests passed in each arm, including cancellation with TLS 1.2 and 1.3.
This is not a proof of inner I/O or a timing result. Keep the default. Does
the paired Linux screen pass, and is the extra setup work worth the saving
for connections that have not promoted?

## Demo client held by a slow backlog

2026-12-31 — The mixed demo load missed its join limit first on main at
`ad72969f`, in the job with two workers and without client diagnostics. With
them, four `demo.yml` runs at `85a86c22` had eight jobs, of which four failed,
three with 2 workers and one with 4. The job with 4 workers in the full Checks
of `8d69b000` ([run](https://github.com/mkusaka/ritsu/actions/runs/52817112942))
failed with the same report. All five reports with diagnostics show a client
that had received a text 57 to 195 ms earlier, 120 s after the stop. It was
busy, not asleep.

The client reads slowly through a small receive buffer. Each text renewed the
1 s limit of a receive, and the loop looked at the stop only between
connections. The kernel of the server can hold about 1 MB for such a peer and
still delivers it after the server has closed. In one run the server process
had already exited. A local kernel probe with a blocking client showed the
same slow mode at smaller buffers, so it does not need Ritsu. Why the window is
not announced again is not established.

The client now looks at the stop before each receive.
`a_slow_backlog_does_not_hold_the_sleepy_client` failed before that change and
passes with it. The old client also failed the job with 4 workers in the
[Checks](https://github.com/mkusaka/ritsu/actions/runs/52824057537) of
`e20b0e64`. The repaired load ran four times at `d257384e` on the machine
type of the failures (runs
[1](https://github.com/mkusaka/ritsu/actions/runs/52824274308),
[2](https://github.com/mkusaka/ritsu/actions/runs/52824286166),
[3](https://github.com/mkusaka/ritsu/actions/runs/52824298501),
[4](https://github.com/mkusaka/ritsu/actions/runs/52824309928)). All eight jobs
passed. In four of them the client logged the slow mode with its 4096 byte
buffer, 500 texts in 57 to 64 s. This confirms the mode there. The first
incident itself has no client record, so its cause is inferred from the later
ones. No defect of the library was found, but the composed wake path has no
model or proof.

## Interrupted HTTP/1 idle probes

2026-12-31 — An interrupted read ends its poll and wakes the task. A probe
that polls once took that for an empty socket: the server dropped a request
that had arrived at the idle limit, and the client wrote to a connection that
the server had closed. `Transport::probe` now polls with a waker of its own.
Pending without a wake means that the read waits, so there is no input. After a
wake it polls once more, and if that ends the same way the probe fails with
`Interrupted`. The client then refuses the connection and the server closes it.
`unconstrained_reads_wake_in_their_poll_only_if_interrupted` holds the reads of
real sockets to this rule.
So no number of interruptions counts as no input, also below TLS, where the
session passes the wake on.

A stream that wakes its own task for another reason is treated the same: at
worst a usable connection is replaced. Each check allocates one waker. The cost
was not measured. A first repair kept an allowance for one retry in the
cooperative budget instead. It avoids the allocation but needs a third budget
state and a public function.

Run `cargo +stable test --locked -p ritsu-http --test server --test client`
and `cargo +stable test --locked -p ritsu-tls --features http --test https`.
A single poll fails four tests, one of them with interruptions below a real TLS
session. Two polls without the wake fail three of them, at two interruptions.
The tests go up to 1,000 interruptions in a row. All of them are scripted.
Input can still arrive just after the probe. Then a client learns of the end of
the connection from its write, as before.

Idle connections of the client fuzz model now wait for a timer instead of
waking themselves, since silence must not look like an interruption. The model
still fails when the client reuses a silent connection with unread input: with
that check removed on purpose, the stored inputs found a stray answer.

## 2026-12-31 — Busy-worker replay

`python3 -B perf/busy_tail.py` reproduces the archived shortest-queue p99
within 0.6% / 3.1% at 8 / 12 workers in a calibrated model. Charging the
fetch winner for other batches is sufficient to recreate the spread, not
proof of where a real request waited. Resetting after delivery still gave
597 / 430 µs against 531 / 358 allowed. A 32-event cap missed at eight
and ran dry at twelve. No runtime change or new timing. [Evidence and
refutation tests](busy-tail.md): does other-batch time dominate same-depth
waits on a request-linked trace?

## Extra checks before replacing the task core

The [replacement checks](task-core-swap-checks.md) set limits, distinguish
open coverage from evidence and order free runs before paid whole-core runs.
The original six conditions are unchanged. Build `probe` and `server` with
`cargo +stable build --locked --manifest-path perf/baseline/Cargo.toml
--features proto --bin probe --bin server`, then run `python3 perf/baseline.py
swap --smoke perf/baseline/target/debug`. At two and eight workers each
of the three arms held 64 quiet sockets and far timers, returned 16 burst
replies and retired the in-flight task in each of two successive runtimes.
This verifies the fixtures, not timing or shutdown proofs. The Linux quota
path needs a server-only cgroup with the CPU controller enabled. `quota --smoke`
with the same binary directory passed for all three arms: the launched server
joined the fixture's process list, the statistics parsed and the echo burst
returned 16 replies. Fixture files do not validate kernel throttling. The next questions
were whether the [capacity handoff](#capacity-handoff-during-waker-replacement)
closed the public retry gap and whether the replacement passes the matched
protocol/CPU rows. The third rehearsal answers only part of the first question.

## Portable admission checks before the core switch

2026-12-31 — Four new public tests passed on the present and moving cores
on arm64 macOS, using stable Rust 1.101.0. Run
`cargo +stable nextest run --locked --all-features -p ritsu --test contracts
--test runtime --test spawn -E 'test(=default_capacity_bounds_ordinary_submissions)
| test(=a_full_runtime_services_a_remote_wake_and_readmits_work)
| test(=a_release_during_waker_replacement_reaches_both_submitters)
| test(=dropping_selected_group_admission_releases_the_body_and_services_the_next_waiter)'`
in each checkout. The moving core ran in the public rehearsal, which is not on
main, so on main this command checks the present core only.

The tests check the aggregate default limit, a foreign wake at capacity,
registration that releases a seat while replacing an observer, and cleanup
of a selected but unclaimed group submission. They do not require a worker
to own a seat or a release to leave an unreserved seat for immediate callers.
The pre-existing admission tests remain unchanged. Two HTTP resource checks
now open a lazily created queue and event batch before their first count;
their equality assertions are the same. These tests rely on the selected
thread schedules and standard waker delivery; they are not liveness proofs.
Can the Linux and Windows rehearsals preserve these outcomes as well as
native ring, readiness and shutdown behavior?

## Three-core protocol workload

`python3 perf/protocells.py --smoke --candidate rehearsal/new-core-2`
replays 80 protocol, payload and load combinations in debug builds, with
four checked exchanges per arm in each combination. The two Ritsu arms
compile the same protocol and adapter source with different runtime trees;
the independent Tokio client checks status, identity, length and every
byte, and the controller reconciles accepted and completed connections.
The smoke is a loopback test, not a performance observation or proof.

The [replacement recipe](task-core-swap-checks.md#protocol-cells) specifies
both Linux dispatches and the comparison rules before measurement. Native
HTTP/2 is report-only. The slow-reader overload and large idle/warmed RSS
slope remain separate open cases. Next: rerun the selected candidate's
correctness checks and get valid paired samples on both architectures.

## Connection census and matched overload

Rows 5 and 7 now have [paired Linux jobs](task-core-swap-checks.md#connection-census-and-overload)
for the present core, a rebuilt candidate and Tokio. The connection census
holds HTTP/1.1, HTTPS, WebSocket and compat HTTP/2 before and after a checked
exchange, then samples each complete drain. Requested heap and RSS have
separate columns and slopes. The overload check combines two stalled 8 MiB
responses with eight healthy peers and explicit connection refusals, checks
both deadline closes, and requires two healthy recovery windows. It uses one
Hyper HTTP/1 fixture across the three runtimes, not the native HTTP admission
or deadline implementation. Counts trust the runtime's task metrics, the
fixture's timer/body ownership, the Rust allocator instrument and Linux `/proc`.

The [handoff test](task-core-swap-checks.md#websocket-handoff-limit) observed
five live WebSockets at a configured limit of two after all HTTP handlers
returned. The proposed limit is an application-owned permit, moved with the
socket; no production contract changed. This and the debug smoke are tests,
not proofs or timing observations. Next: collect paired 1,000/5,000-connection
and overload samples on both free Linux runner architectures, with the
exact reviewed replacement, and review the native overload policy separately.

## Adaptive lookout trial

2026-12-31 — [Screen fixed before timing](adaptive-lookout.md). The opt-in
lookout replaces sleeping workers' default patrols, not busy-worker
patrols. `python3 perf/lookout_replay.py` chooses eight empty looks at
1 ms before returning to 10 ms in the recorded series shape. The
[gate proof](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue)
checks the production cadence and persistent observations through the
switch, with native socket/timer checks and separate Loom and Shuttle
schedules. To recheck the tests, run `cargo +stable test --locked
-p ritsu-core-proto --features lazy-role,adaptive-lookout,counters
--test lookout --test lookout_park --test counters`. The proof does not
guarantee visibility, scheduling or the return of callbacks. No host
performance result is available. Do the isolated and series probes pass
their two help limits without losing ordinary p99 or light-load CPU?

## Lookout hold trial

2026-12-31 — [Criteria, replay and free-runner commands](lookout-hold.md).
The trial arms use fixed holds of 8, 16 and 100. Only a confirmed find
refreshes the hold. A short rest can carry an unexpired remainder, aged on
wake without an idle timer. The gate proof checks the executable transitions
with arbitrary hold and elapsed values; the Loom/Shuttle schedules race
departures at demotion for each arm. Native service and idle tests are
separate from those models. Run `python3 perf/lookout_replay.py` for virtual
sample counts, not CPU or service times. A short Mac smoke exercised the
active-gap and rest-separated probes; it is not a performance result.
Does hold 100 meet the 3 ms p99 and the 5% rare-find CPU budget on both
Linux architectures?

## Adaptive lookout budget and progress

2026-12-31 — The [production-clock proof](lookout-budget.md) bounds looks
by `11L ≤ 2T + 9HF + 9` for any hold. It exposed a second way to spend
unfunded fast ticks: retry at demotion or rearm cold after a short rest.
The opt-in clock now requires a slow sample or sufficient rest time, respectively.
The fixed clock of the default build keeps its 1 ms baseline after every rest.
Run `bash scripts/check.sh affected` for the budget and verus-tla roots;
`scripts/lookout-control.sh` changes the production bodies, not the model.
The virtual replay still puts hold 100 at about 2 ms for 9–30 ms gaps;
this is not a host result. Does the corrected clock pass the unchanged
native acceptance gates on both Linux architectures?

## Fair cycles and production replays

2026-12-31 — [System models](system-models.md). `python3 scripts/models/check.py`
checked safety and conditional progress with TLC: 900 core, 32 handoff,
738 HTTP/2, 16 pool and 13 upgrade states. Each historical variant violated
both an invariant and progress. Apalache checked safety through five steps
and rejected the same controls. These are finite models, not Rust proofs.
The `system_model` tests replay 23 TLC paths (125 post-states) at selected
production boundaries, not arbitrary interleavings. P sampled 20 schedules
(two timelines) and rejected the missing scope recheck. Stateright explored
48 stream states and detected an omitted release. The remaining question is
whether splitting enqueue from the sleeper claim exposes a new fair cycle
when several publishers and user callbacks can overlap.

## Shared poll and work rules

2026-12-31 — [Proof kit](proof-kit.md). Four clients share two proof-only
modules: a TLS read and a permit acquire say what one poll establishes, and
HTTP/2 control replies and task wakes bound their work for every prefix. The
production change is limited to ghost code in the TLS steps. Run
`bash scripts/proof-kit-control.sh`: each deliberate fault fails its intended
obligation, and a source limited to one interruption accepts a loop that the
real contract rejects. Lock adapters, complete inventories and wake delivery
remain premises. Can the HTTP idle probe use the poll rule once its contract
separates a wait from an interruption?

## Verus features on production decisions

2026-12-31 — [Four trials](verus-features.md#four-production-trials) on the
pinned release. `python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/{room,scope_places}.rs crates/ritsu-tls/proofs/split_wake.rs`
checks 27, 6 and 7 items respectively. Direct coverage gaps fell from 106
to 103: the locked TLS turn, scope alarm exchange and stock refill debit
now run checked steps. This does not prove the outer lock or callback,
actual RMW or absence of a carry under concurrent returns. A tokenized
receipt checks one claim, not the production history of issuance. Can a
single instance follow a reservation through cancellation and spawn without
assuming the right is delivered?

## Locked TLS transfers, scheduler marks and stock limits

2026-12-31 — Closed 25 direct rows: five locked unsplit TLS transitions,
19 marks operations and the foreign-thread unpark token. The other 120
rows have [individual dispositions in risk order](proof-gap-review.md).
For the exact claims see [unsplit TLS](tls-proof.md#unsplit-turn) and
[scheduler marks](core-park-proof.md#scheduler-mark-transitions). Run
`python3 scripts/gapclose-control.py` with `VERUS` set to check the
production-body controls and the wrapper cuts. Native atomics, locking,
implicit destruction and delivery remain trust boundaries, not lemmas.

Two [stock regression cuts](core-park-proof.md#stock-and-line-obligations-before-the-weak-memory-check)
failed before the fix: `cargo +stable test --locked -p ritsu-core-proto --lib low_field_limit`
reported 2^31 excess used units in both cases. The guarded credit refuses a
stale or unrepresentable update without moving units. The room unit tests
and `room_check` pass with it. The stock proof checks a single CAS with an
arbitrary intervening word; Meter checks the loop projections, not external
fairness. Next: measure hot returns after replacing fetch-add with a load and
conditional CAS, and connect stop/refill/restart to a native visibility history.

## Cost map for one operation

2026-12-31 — [Cost map](cost-map.md). `python3 perf/cost-map.py` on Linux
lists executed instructions, atomic operations, allocations and system calls
per function for eight operations on the present core, the prototype and
Tokio. One arm64 host gives counts, not a speed ranking. The dedicated
lookout returns three times per rest, which explains about 30 of the 34 to 37
extra activations per second. A worker patrol of 4 ms did not lower that count
and was dropped. Can the quiet confirmation share a park transition that is
already proved, without a lost wake?

## Default readiness future sizes

2026-12-31 — The [last green counts](https://github.com/mkusaka/ritsu/actions/runs/52815705707)
at `239cda64` and the [failure](https://github.com/mkusaka/ritsu/actions/runs/52835035808)
at `952b045c` differ by 16 bytes in each of five rows. This starts at
`b8f36b97`, not at the later fixes for interrupted I/O or exhausted poll
budgets. `Attempt::run` carried an `Option<usize>` report sample even with
`retained-readiness` off, when a miss could never be reused. The sample
increased each of three echo/read futures by 16 bytes, and the boxed HTTP
handler by the same amount per request through its socket write future.
The default now omits the sample and always performs the subscribed
recheck. The opt-in generation checks and interrupt handling still run as
before. The two projected subscription traces are unchanged.

Build `counts` with `cargo +1.101.0 build --locked --release --manifest-path
perf/baseline/Cargo.toml --bin counts`, then run `counts size` and
`counts http` against that binary. On Linux x86_64 in a container, the
five values in CSV order (1-field and 10-field HTTP bytes, echo,
echo with timeout, and read with timeout and cancellation) were
1,387 / 1,841 / 576 / 592 / 432 at `90291259` and
1,403 / 1,857 / 592 / 608 / 448 at `b8f36b97`. Round 27 (`cc8e1b98`)
matched `952b045c` in all five; the idle probe can still allocate its waker
when it runs, which these warm requests do not exercise. These are counts,
not timing observations. The last counts log also permits tightening
outsider wake calls from 2.7 to 2.6 and the wake turn from 654.6 to 634.3
instructions per operation. The next check is the complete counts job on
the short x64 runner, including the kernel-dependent syscall counts.

## Hosted macOS readiness failures

2026-12-31 — [Run 52835035750](https://github.com/mkusaka/ritsu/actions/runs/52835035750)
failed the eight-worker lookout test's 20 ms bound, not its lost-wake
watchdog: each of its five attempts received the wake and completed. The
old measurement includes scheduling of the receiving thread, so it cannot
say when the lookout actually delivered the wake. The timer and socket
tests now require a wake from the lookout while all runtime workers are
still inside their polls. The timeout is a watchdog for a missing event,
not a latency limit. `cargo +stable test --locked -p ritsu-core-proto --test
lookout` exercises this on the local OS.

[Run 52815705822](https://github.com/mkusaka/ritsu/actions/runs/52815705822)
stopped earlier, in the compatibility TLS setup test: macOS returned a TCP
reset while the client was still sending a partial hello. Closing with
unread input can reset the peer instead of sending EOF. The test accepts
that transport outcome only for the partial hello and still requires the
setup deadline event, release of the only slot and a successful replacement
connection. Neither test repair changes the runtime.

## 2026-12-31 — Per-worker queues with one adaptive lookout

`python3 -B perf/busy_tail.py --shards` reproduces the shared control. The
qualified two-worker ARM64 shard residual puts the 8/12-worker
1,000-connection projection at 546.5/368.4 µs against 530/357; balanced queues
without that residual give 492.3/331.9. The transfer uses one qualified
5,000-connection host, not an 8/12-worker measurement. The owner kept the
[join trial](shard-lookout.md) open for a feature-gated prototype and a free
166/250-connection screen. No new timing or joined proof claim. Does a
qualified same-depth calibration clear both paid-run ceilings?

## One-CPU tail diagnosis

2026-12-31 — [One-CPU workload, trace joins and trial limits](one-cpu-tail.md).
The archived ARM64 quota screen measured 862 µs versus 193 µs p99 with two
workers on one CPU, but its aggregate activation counts cannot locate the
wait. `python3 -B perf/test_quota_trace.py` checks the additive trace split
on a synthetic history, not a live kernel. `python3 -B perf/onecpu_replay.py`
checks 3,600 counterfactual schedules under an explicit peer-runs-on-yield
assumption. The optional OS-yield trial does not change event rights or the
patrol. In the matched ARM64 follow-up, yield reduced p99 to 288 µs but
raised p99.9 to 2,236 µs on the qualified host, failing both limits. The
recovered raw Linux trace puts 777 of 862 µs in the lazy arm's p99 band
into runnable time before the event wake. The failed workflow did not
preserve its same-host calibration; the revised reducer handles the trace
framing and saves both timings before joining. Can the active worker serve
shared or sharded event queues without consuming a parked worker's bell?

## 2026-12-31 — Server-only echo costs

[Counts and dispatch](echo-cost.md). Linux ARM64 stable 1.101.0 counts on
all five arms at 256, 512 and 1,024 exchanges included only the server. The
parked echo slopes differed by at most 3.0%; short trains without a verified
park were less stable. Three cuts remove the shared watcher-leave check,
the empty Linux alarm mutex and the one-waker drain. Joined went from 3,265
to 3,050 user instructions per forced reply in the first count series; those
counts do not measure CPU or latency. The affected check passed 34/34, with
204 watch, 131 readiness and 54 timer Verus checks verified. The runtime and
kernel scheduling assumptions remain, as do the joined proof gaps. Do the
paired free x64 and ARM64 screens pass both ordinary CPU and p99 and the
blocked-worker help limits?

## 2026-12-31 — Active event collection above CPU count

[Design, replay, counts and screen](few-cpus.md). `few-cpus` is a Linux
trial, not a replacement. With one CPU, `active_reader` exercised the real
kernel for both layouts with the peer blocked. `split_wait` checks Loom
schedules and six wrong variants. Its separate Verus model verifies two
lemmas assuming kernel isolation and the token protocol; it does not verify
Linux. At two CPUs both layouts kept 1,000 polls and locks per 1,000 ready
turns and zero sweeps. Server-only counts also retained the same descriptor
and registration costs. Whole-server instructions varied; shared parked
slopes were unstable. `python3 -B perf/few_cpus.py` on the host 2 traces
still gives 326 / 1,198 µs p99 for shared / owned with fixed residuals.
Can the actual trial also reduce those residuals without regressing help,
light CPU or the two-CPU tail?
## Packed fields and the next native proof cuts

2026-12-31 — [First-class handoffs](proof-gap-review.md#running-checks-for-the-first-class)
name the production checkpoints, bounded cases and controls that already run in
Checks. The formal ledger retains the outstanding obligations; in particular a
Loom execution is not a guarantee about a native lock, unbounded interleavings,
weak-memory publication, clock delivery or compiler-generated cleanup.

The [packed-word inventory](packed-words.md) records the runtime and wire
layouts with proof links. The new executable checks cover a stock debit and
clear, the stock restart mask, the timing sample round trip, and the arithmetic
projection of task and readiness states. No whole-registry snapshot is claimed.
Reproduce new field controls with `python3 scripts/gapclose-control.py` and the
positive checks with `python3 scripts/run-proofs.py` on the linked roots.

Outside distribution now reduces the cursor before visiting two disjoint
ranges. The old three-worker scan at `usize::MAX` visited `[0, 0, 1]`;
a ready worker 2 could go untried. The regression spans every supported
worker count at the wrap. This needs about 4.29 billion cursor increments
on a 32-bit target (about 72 minutes at one million per second), and the
skipped worker has to be available while all visited workers refuse. It is
not a practical 64-bit load case. This is an arithmetic bound, not a time
measurement. Next: check the native stop/refill/restart history and the
retirement/callback composition without weakening their contracts.

## 2026-12-31 — Two-CPU busy-worker attribution screen

[Archived comparison and dispatch](busy-worker-arm.md). Across three ARM64
hosts the lazy prototype's burst p99 was 117–162 µs higher than Tokio's;
across three x64 hosts it was within 7 µs. The existing client generated
different arrival patterns and the two server CPUs were SMT siblings only
on x64. The new diagnostic retains the old workload and adds an evenly
paced comparison, with request-level kernel and poll traces on two CPU
lanes. Synthetic reducer checks verify accounting and reject broken joins;
they do not verify kernel timestamps or establish a timing result. No
production scheduler code changed. Which request stage accounts for the
ARM64 excess when the client, compute polls and CPU placement qualify?

## 2026-12-31 — Opt-in replacement candidate

One [candidate arm](task-core-swap-checks.md#opt-in-candidate) combines the
repaired adaptive lookout with worker-owned queues, the echo path cuts and
Linux active event collection when workers outnumber CPUs. The stock credit
and wrapped placement fixes carry over. The public runtime is unchanged.

On stable 1.101.0, the targeted candidate nextest selection (`--lib`, the
lookout/park/split-wait tests, socket/shutdown and scheduler-model tests)
passed 223 cases on macOS. The native Linux ARM64 run exercised the private
bell and reader with one CPU and checked ordinary turns with two CPUs;
1,000 ready turns still record 1,000 polls and queue locks on two CPUs, with
no sweep. These are tests and operation counts, not latency observations.
Fresh Verus checks passed for the adaptive budget, park, split wait, packed
words, stock, the temporal lookout and watch. The duty source control
rejected 44 wrong rules. Kernel isolation, clock and delivery assumptions
remain; neither those checks nor the old comparison artifacts pass a
replacement condition. The next question is whether the exact combined arm
meets the hosted tail, CPU and help screens before spending on whole cores.

## 2026-12-31 — One-CPU wake versus dispatch

[Handoff traces and bound](one-cpu-handoff.md). In recovered ARM64 host 3
traces the shared waiter and Tokio's waiter both slept about 10 µs at
median. Their subsequent waits to run were 678 and 87 µs; present Ritsu's
was 63 µs. The old captures have no paired calibration. Run
`python3 -B perf/onecpu_handoff.py` with the raw trace directories;
`python3 -B perf/test_onecpu_handoff.py` checks synthetic schedules, not
Linux preemption. On all three captures even zero runnable wait with
other costs fixed missed both limits in both layouts. No runtime change.
Can a different schedule reduce the queue and service residuals themselves
while keeping movable work available for rescue?

## 2026-12-31 — Fixed-criteria measurement readout

[One table for joined queues, echo cuts, the connection census and TLS idle](screen-reading.md).
The joined depth artifacts fail qualification, and series help misses on
both architectures. The ARM64 echo rest burst passes after two late rounds
are dropped, but light CPU and series help miss. The four ARM64 memory jobs
return connection objects, not all RSS; the ARM64 TLS warm ratios meet the
numeric limit in logs, with no CSV artifact or x64 comparison. These are
Actions observations, not proofs or a replacement decision. Trust the named
runner/harness revisions and the client's workload checks only within their
measured cells. Next: can the series miss be reproduced independently, and
can an unsaturated two-client setup qualify without changing the depths?

## 2026-12-31 — Compare both layouts on the replacement revision

The [fixed-criteria readout](screen-reading.md) rejects the old joined screen
on x64 busy p99 and series help. The replacement feature now exposes a shared
and an owned arm with the same repaired 100-look policy and Linux CPU-shortage
path. `python3 -B -m unittest discover -s perf -p test_replacement.py` checks
that each layout keeps its own verdict and that a late client or invalid host
cannot produce a pass. These fixtures say nothing about the new layouts'
timing. Keep the public default and retain both arms for the next exact-ref
screen; the separate owned-queue repair is still open.

## 2026-12-31 — Limit of a queue-only fix

[Three misses, controls and commands](own-busy.md). `python3 -B perf/own_busy.py x64 arm64`
replays 52845460970 and 52845447895. The busy, series and mixed ratio
predictions pass the 10% architecture and 20% host error checks. Both
counts jobs were x64; the ARM64 CPU estimate transfers a look rate. With
unchanged child service, even an ideal parent waiter misses series. This is
an aggregate model and an order-statistic bound, not new timing, an SMT
experiment or a proof of joined service. Neither depth qualifies. Can an
earlier singleton offer avoid two ticks without paying for false wakes?

The [next depth dispatch](task-core-swap-checks.md#opt-in-candidate) screens
both layouts independently. Keep shared as the main candidate, and treat
owned as an 8+ worker alternative. On x64 use one server worker and 83/125
connections to preserve depth per worker and give the separate client room.
That dispatch kept two ARM64 server workers at 166/250; the later
[ARM64 recalibration](#2027-01-02--arm64-depth-client-headroom) supersedes it.
The same duplicate, client, progress and drift checks decide whether there
is a calibration; the one-worker cell cannot establish the larger scheduling behavior.

## Funded confirmation in the adaptive lookout

2026-12-31 — [Earlier confirmation](lookout-confirmation.md) predicts
1.05–1.34 ms series p99 across six host medians by advancing two existing
held looks. No new timing. The 10 ms no-find clock, idle disarm, offer and
all-awake rescue rules stay unchanged. `bash scripts/check.sh affected
fcaaafa0` passed 31 checks including Verus budget, gate and temporal clients
(27, 28 and 29 verified); `bash scripts/lookout-control.sh` rejected 18
wrong rules. `cargo +stable test --locked -p ritsu-core-proto --features
lazy-role,adaptive-lookout,counters --test lookout --test counters --test
lookout_park` passed 31 tests including Loom and Shuttle. Settled idle saw
zero looks or wakes. Visible hints, clock progress, wake delivery, CPU and
a spare remain assumptions. Next: on each architecture check actual child
starts, light CPU and counts, and false offers near the shorter interval.

## Overload allocator retention

[Three ARM64 reference arms](https://github.com/mkusaka/ritsu/actions/runs/52845601863)
returned to 27,496 live Rust-requested bytes at both complete drains, but
RSS rose by about 16 MiB on the second drain. In an ARM64 Linux container,
two threads each allocating and freeing 8 MiB with glibc 2.41 moved from
`mmap` in cycle one to allocator arenas in cycle two; free arena space
increased by 16,515,072 bytes with no live response buffers. Fixing the
`mmap` threshold at 128 KiB for that diagnostic kept both chunks mmapped
on every cycle. This is an allocator observation, not a runtime proof or
a reason to change allocator settings in the measured job. The matching
present/H1 release fixture also held 27,496 live server bytes and 38,063
live client bytes at all six full drains. On defaults the server gained
16,756,736 anonymous resident bytes on the second drain and only another
8,192 bytes through drain six. With the fixed threshold applied to just the
server, the step disappeared without changing either live-byte count.

The overload gate now retains six full-cycle snapshots, including the client
heap and RSS. It keeps the 1 MiB RSS budget over multiple fully warmed drains
and separately rejects more than 8 KiB of new live heap. Run
`python3 perf/test_gatecensus.py -v` for the rule tests; the overload job also
requires rejection of an actual 16 KiB retained allocation in a separate
control process. Next: check the paired Linux artifacts, including the control
and all six drains, before drawing a replacement conclusion.

## Held HTTPS memory by allocation site

2026-12-31 — The [loopback allocation census](https-memory.md) separates the
HTTPS connection task, rustls state and deframer, adapter record buffers and
HTTP buffers on both cores and Tokio. Current Ritsu parked at 36,209 requested
bytes before HTTP and 65,249 after alternating small and 16 KiB uploads; Proto
at 34,865 and 63,905. The short private window trial still takes 345 calls
(90 reallocations) on the last 15 request pairs on both cores; after promotion
only about 6 KiB of its initial 24 KiB saving remains. Keep it opt-in and keep
the current bounds. These are heap observations and source attribution, not
CPU or p99 results or new proofs. Next: the paired Linux screen and a separate
check of the first-use and real socket costs before any default change.

## 2026-12-31 — Third public core rehearsal

Keep the present core. On macOS, the all-feature public rehearsal with the
repaired FIFO passed 1,565 tests, failed 44, timed out in two and skipped
three. The 46 non-passes were classified as 24 fixed-core internals, 17
contract differences, one adapter defect, two resource-fixture baselines and
two harness cutoffs. TLS, WebSocket and demo suites passed, as did the public
failed-waker progress regression. The assigned-seat behavior remains a
[public decision](task-core-stage2.md#owner-decision-capacity-handoff).

At `5fc67d48` the waiting adapter stores the submitted future once. The
original wrapper needed 2,168 bytes against the unchanged 1,184-byte limit for
a 1,024-byte future; `wrappers_store_their_futures_once` passes with the repair.
Warm the lazy event queue and rescue batch before comparing exact resource
counts (`cf9661bf`); the HTTP heap and descriptor equalities pass unchanged.
The two scripted peers passed unchanged in isolation after the concurrent
run hit the harness deadline. This is not a liveness or performance bound.

Reproduce on the rehearsal with `cargo +1.101.0 nextest run --locked
--all-features --no-fail-fast -p ritsu -p ritsu-http -p ritsu-tls -p ritsu-ws
-p ritsu-compat -p ritsu-demo`, keeping per-test results. Run the two scripted
peer instances separately on Linux. Cross-Clippy is compile evidence only;
native Linux x64 and ARM64, strict io_uring, Windows, and proof links from
worker exit through final wake and source reuse remain open. None of these
observations is a verdict on the [replacement checks](task-core-swap-checks.md).

## Independent checks at proof boundaries

2026-12-31 — [Five checks, controls and ten fixes](checkers.md). Kani checked
native cell replacement for two slots and rejected a shifted pointer. iRC11
verified 26 obligations including the production token decisions; a relaxed
take lost the required view. The history and the actual ring remain assumed.
Shuttle exposed the one-poll idle read, which the probe above replaced. Loom
reproduced fast retries on the adaptive experiment's parent, and proptest
shrank a reversed WebSocket block order to 32 bytes. These tests do not establish service or kernel behavior.
Repeat the cell experiment with `bash scripts/check.sh kani --harness
replace_one_waker_slot` and the other commands on the linked page. Kani now
runs in normal Checks; hosted cold and warm setup are reported separately.

## Compiled weak-memory cuts

2026-12-31 — [Atomic sites](atomic-accesses.md) and [reproduction](checkers.md#compiled-memory-checks).
`python3 scripts/checkers/herd.py` with herd7 7.58 and stable 1.101.0:
28 two-thread cuts, forbidden outcome absent on ARM64 LSE and x86-64.
Recompiling without the ordering edges admitted it in all 28 ARM cuts
and four x86 cuts. These are bounded checks of extracted operations;
caller ordering, the handoff for relaxed hints and OS delivery remain
premises. The one-shot Loom test rejected a lost callback. Native Miri
samples are a separate manual job, not a proof. Can a compiled whole caller
remove the handoff premise for the scheduler slot?

## Stable Rust IR under GenMC

2026-12-31 — [Reproduction and bounds](checkers.md#genmc-on-stable-rust-ir).
`python3 scripts/checkers/genmc.py park` and the `seat` and `oneshot` variants
checked 3, 2 and 4 complete executions respectively under each of RC11 and IMM.
Relaxed take and return exposed stale bytes; relaxed mutex release exposed a
race. These are two-thread cuts, not proofs of service, std or Rust aliasing.
The external LLVM 23 port passed 77 unit tests. Can the upstream maintainers
supply the missing parallel driver so both LLVM versions can run all of CTest?

`python3 scripts/checkers/genmc.py sites` added 13 more two-thread cuts,
each with two complete executions and a rejected control under each model.
Eight assume a separate handoff. The [inventory](atomic-accesses.md) maps
206 runtime operations and 154 test sites to checkers. The same `sites`
command groups test operations into 17 additional typed visibility checks;
each had two complete executions and a rejected handoff control under both
models. This does not verify the surrounding test or every caller. In particular, the registered `spin-fmutex` counts change
with newer Clang IR; use GenMC alongside independent checks, not alone.

## Independent production contracts

2026-12-31 — [Reproduction and trust boundaries](checkers.md#independent-rust-contracts).
Flux checked 21 production functions and Prusti eight. Creusot and Why3
checked the final HTTP/2 credit fields and preface scan bounds. Charon and
Aeneas translated HTTP/2 `finish`; Rocq proved the two half-close equations
without axioms. All 32 controls failed verification. The Verus stream root verified
143 items. These proofs rely on the selected Rust bodies, compiler and library
models, not an execution history. Do setup and controls fit the ten-minute
budget on the full Checks runners?

## Wider independent contracts

2026-12-31 — The [inventory](checker-modules.md) lists 372 production source
paths across the protocol and runtime crates. `python3 scripts/checkers/contracts.py flux`
selects 58 production functions (37 new), and `python3 scripts/checkers/contracts.py prusti`
selects 15 (seven new). `bash scripts/checkers/aeneas.sh` proves three
transitions (two new) with no axioms reported. Each new function has its own
rejected control. The [caller list](checkers.md#caller-bounds-and-trust)
separates local arithmetic proofs from production invariants, delivery and
allocation.

The unpacked Linux Coq verifier now uses a private findlib config; the old
script failed before translation on Ubuntu 24.04, and the repaired script
proved the half-close and rejected its control there. Creusot's hosted
cold setup and proofs took 4:27 total, so all four jobs now run in full
Checks. Measure setup and control steps for the widened jobs there and
compare Creusot's cold and cache-hit runs. Next proof question: extend
WebSocket scalar admission through the incremental header and its caller.

## Pending-stream rules on the replacement branch

2026-12-31 — Merged main at `43553ee2` without changing the candidate core.
The [HTTP idle probe](tcb.md#http-idle-probe) now reuses only a connection whose
read actually looked and found no input. The read contract requires an in-poll
wake when giving way, including at the Tokio adapter; HTTP and WebSocket bound
retries after an expired limit. These rules still rely on the stream keeping
its poll contract, not on a wake proving that bytes are ready. The replacement
screens remain open; neither the merge nor a local proof run establishes p99.

## Wider system models

2026-12-31 — [System models](system-models.md) now split insertion, claim, token and
each step of a worker's sleep. With three publishers and three workers TLC explored
all 168,780 states with a shared event queue and 165,036 with own queues. No fair
cycle strands work while some worker can run, and no wake is lost. HTTP/2 grew to
19,283 states with every flood, too many streams and a peer that never reads.
Apalache proved inductive invariants for Pool and Upgrade, so their safety has no
bound on steps. Every action must fire; all but two are replayed on production code
(46 paths, 302 post-states). TLC rejected one-line wrong variants of each model.
These are model checks and tests, not proofs of Rust. The models assume fair patrol,
stealing and turns, and Core, Handoff and HTTP/2 have finite bounds. Can their
invariants be made inductive as well?

## Post-bulk HTTPS idle reclamation

2026-12-31 — Keep the existing opt-in unchanged. The [post-bulk
screen](https-memory.md#post-bulk-idle-reclamation) bounds the two adapter
buffers at 18,529 reclaimable bytes in the promoted upload census, short of
20 KiB. Rustls 0.23.49 can return another 28,672 bytes when its deframer is
empty, but only as a side effect of preparing a read. Pending is not an idle
notification, a small-record counter cannot run in silence, and adding a
quiet timer costs work on busy waits. A direct TLS 1.2/1.3 probe moved the
shrink without adding allocations through a second bulk record, but grew
4,096 → 8,192 bytes when called after one byte of that record. This checks
the pinned dependency, not a new end-to-end trim or its timing. Stream
contracts and proofs are unchanged. Reopen if a non-reading, non-growing
upstream trim can be paired with a pre-close idle notification without
adding work to active waits.

## WebSocket echo cost

2026-12-31 — Server-only Linux arm64 counts put a 4-byte binary echo at
3,356 instructions/message versus 1,775 for Tokio/Tungstenite. The verified
short mask append skips its empty block iterator; system absolute timeouts
build the same timer only after Pending. The staged late slopes are
3,356 → 3,270 → 3,034 Ir/message. Text, four fragments and payloads up to 64 KiB
were also counted. The [function ranks and HTTP/1.1 follow-ups](websocket-cost.md)
separate codec, I/O, allocation and timer state; some large-message samples
are sensitive to the read boundary. The WebSocket codec specification and
trusted whole-block iterator contract are unchanged; timeout selection still
trusts the transport's pending/cancellation rules and the underlying clock.

No throughput, CPU or p99 gain has been established. Next run the paired
[free-runner screen](websocket-cost.md#deciding-screen-on-free-linux-runners)
with a matched control on x64 and ARM64, keeping the interrupted-close repair
on both arms if it is included.

### Short-header and ready-send candidates

2026-12-31 — `9e300aaa` batches only already-buffered valid short masked data
headers; a Verus lemma establishes the same first decision and length charge
as the bytewise scanner. `ed158ecb` reuses the acceptance check on a ready
undivided send; the slow-path regression forces close during a flush for room
and verifies that only previously accepted bytes and the close reply drain.
No change to generic flush, input/output deadlines, buffer limits or the
transport's cancellation premises.

`python3 scripts/run-proofs.py --changed cc8e1b98` passed the 30 selected checks
with the header cut. Stable 1.101.0 passed its frame, connection, liveness,
property, stored-corpus, fuzz-session and size tests. The follow-up ready-send
regression and WebSocket Clippy passed separately. The proof covers checked
header decisions and existing cursor/queue transitions, not generated async
polls. The stored corpus and proof contracts were not relaxed.

The [dispatch](websocket-cost.md#deciding-screen-on-free-linux-runners) adds
staged server-only late slopes for 4-byte single and train traffic, 1 KiB
and 64 KiB. The local smoke checked replies, not speed. Next: quantify how
much charge and flush overhead remains with these cuts, and confirm the
2,509-byte idle limit and CPU/p99 screen on Linux before adopting them.

### Direct data delivery

2026-12-31 — `aa6c4f99` uses the verified decoder boundary to return a data
message without dispatching it through output state. The regression leaves
an incomplete UTF-8 scalar live while handling a ping, then completes it and
delivers the next buffered message. The old message's wait charge does not
reset on the ping. The codec, session, port and mask checks passed; Stable
1.101.0 passed 73 targeted WebSocket tests, native Clippy and cross-Clippy
for `x86_64-unknown-linux-gnu`. These are correctness checks, not performance
results. `a7b3fcce` adds a count verdict for stable four-byte trains that
actually amortize reads. The 1.20× instruction target and paired CPU/p99
screen remain open.

The isolated `counts websocket` allocation probe on macOS, comparing
`27336747` and `aa6c4f99` on the same stable compiler and lockfile, found one
payload allocation per echo and overlapping process-wide idle ranges
(2,946.560–2,952.640 versus 2,948.160–2,954.560 bytes/connection). This is not a
timing result or a pass of the Linux idle gate.

### Wide fused mask copy

2026-12-31 — `53abc069` uses four proved 16-byte XOR lanes per 64-byte
iterator step, keeping the original narrow blocks and partial tail. The
caller proves that both iterator widths append the same ordered bytes at
the same phase under the existing iterator and allocation assumptions.
A single indexed 64-byte XOR scalarized; the explicit lanes emitted
vector XOR for both Linux targets. In an isolated stable release assembly
probe the back-edge loop changed from 24 to 12 instructions per 64 bytes
on arm64 and 22 to 16 on x86_64. This is static code shape, not measured
instructions or CPU time for a server exchange.

The affected checks passed 6/6 proofs; Stable 1.101.0 passed 74 targeted
WebSocket tests and the six TLS WebSocket tests, plus native and x86_64
Linux-target Clippy. The count workflow can isolate this cut after the
previous stages. Next: measure the large binary gain and the 4-byte train
separately. The latter does not enter the wide loop, and no evidence yet
establishes the 1.20× target or the paired Linux adoption gates. A train
that already fits in a fixed number of reads has a zero receive slope. The
judge now accepts that case only with positive raw receives and the same
0.25-per-message cap applied to both the raw largest sample and its slope.

### Complete short binary frames

2026-12-31 — `f905eebe` delivers an already-buffered short masked binary frame
without installing resumable state. The codec checks the same admission,
charge, first delivery and unread suffix against the byte fold. The streaming
route still handles invalid and incomplete offers and latches both kinds of
failure. The original corpus and streaming contracts stay in place.

The stable arm64 Linux-target assembly path for an eligible frame visits
198 → 72 static decoder instructions, excluding the common mask/append call.
The stack adjustment is 304 → 112 bytes on that route. The streaming route
keeps its own stack frame and still has a dispatch cost. This is not a server
count or a speed measurement. The codec and session proofs passed, as did
6/6 affected roots, 75 targeted WebSocket tests, six TLS WebSocket tests,
and native and x86_64 Linux-target Clippy. The fixed macOS type probe gave
identical sizes before and after: the echo future is 2,016 bytes, the
connection 880, the receive future 944, and the send future 848. Next:
check the actual reduction and whether the fallback regresses text or
large-frame traffic on the matched Actions screen before using this path
to judge the 1.20× target.

### Ready native-socket flush

2026-12-31 — Undivided sends can commit a completed chunk without polling a
flush explicitly declared to be a no-op. The synchronous transition proves
identical delivery, close accounting and stall-wait retirement. The old
polling path remains for close, interrupted or partial writes, buffered
flushes and unfinished input. A cancellation test spends the last budget
unit on the write and resumes at the same flush checkpoint without replay.

On Stable 1.101.0, 7/7 affected proof roots passed; the session root verified
187 items and the port root 19, with zero errors. Native and x86_64
Linux-target Clippy, 80 targeted WebSocket tests, six TLS WebSocket tests,
and all 14 release wire-smoke combinations passed. The isolated arm64
Linux-target probe emits a ready branch without the nested timer polls.
In the matching macOS probe, echo, connection, receive and send layouts
were unchanged (1,952, 880, 944 and 848 bytes). This probe has a different
echo task shape from the earlier one. Neither is Linux idle-memory evidence.
Next: measure the cut against the direct-binary stage, including paced
echoes, and review whether the public capability earns its keep.

### Wide in-place text mask

2026-12-31 — In-place masking now uses the existing proved four-lane XOR
when 64 bytes remain and retains the narrow and scalar tails. The checked
loop invariant preserves phase and the exact untouched suffix. The phase
oracle spans two wide blocks at every alignment and all four phases.
An isolated Stable 1.101.0 Linux-target probe changes the wide loop from
24 to 17 static instructions per 64 bytes on arm64 and 24 to 21 on x86_64.
A remaining-length condition emitted extra slice checks; expressing the
last valid start removed them in the bulk loop. This is code shape, not a
server count or timing. The affected checks passed 7/7 roots; WebSocket 64,
codec 144 and session 187 verified with zero errors. Native and x86_64
Linux-target Clippy, 80 targeted WebSocket tests, six TLS tests, and 14 release
wire-smoke combinations passed. The existing proof contracts and fuzz
corpus are unchanged. Next: check large-text gains and short-text p99 on
the matched Linux screen; the four-byte binary target is still unmeasured.

### Receive buffered frames before constructing the wait

2026-12-31 — The session now calls the existing synchronous decoder before
creating the input wait future. It still checks the inbox and shutdown
under the original checkpoint and uses the original split lock scopes.
A regression takes a buffered text frame, drops the next receive at the
checkpoint, and takes the intact binary suffix. The arm64 Linux-target
probe visits 53 → 29 instructions for dispatch and packaging in the ready
buffered branch (excluding its callees), with unchanged macOS fixed layout.
This is static evidence; verify the train and one-outstanding counts.

### Keep the write commit inside the receive pump

2026-12-31 — The receive pump now polls `Chunk::send` and commits its
result without the intermediate `Whole::step` future. It still commits
before its checkpoint and before retiring the outer timer. A regression
cancels a receive with a pending flush, observes one write and two flush
attempts, and gets the original I/O error. The macOS echo layout drops
from 2,016 to 1,984 B and receive from 944 to 912 B, with connection and
send unchanged. This is not a Linux idle-memory or server count.

A wider trial moved the `flush` commit outside its write wait. A virtual
clock and a timer waker whose destructor panics showed that resumed
flushing then replayed a completed frame. The control and pump-only cut
both wrote once. Keep the original commit under the `flush` wait.

For both coroutine cuts on Stable 1.101.0, the affected check passed 7/7
roots and the source and consumer checks. Native and x86_64 Linux-target
Clippy, 82 targeted WebSocket tests, six TLS tests, and 14 release wire-smoke
cases passed. Next: use the staged counts to identify the remaining write
and receive dispatch cost, and check Linux idle memory and paired p99.

The counterexample probe also exposed a harness issue: sharing a Cargo
target directory across source archives reused the earlier build. The two
Linux measurement jobs now isolate build outputs by revision, retain each
binary hash with its source ID, and discard intermediate instruction-arm
outputs. `actionlint` and a three-arm shell self-check verified copy,
checksums and cleanup; the hosted workflow still needs a run.

### Short echo dispatch and key admission

2026-12-31 — `6ef55abb` removes the outgoing masking-key count and
reservation wrapper on the server. The measured path shape in stable
Linux-target assembly visits 34 → 13 arm64 and 48 → 13 x86_64 instructions
before queue append with default fragmentation. Clients still reserve the
same keys before encoding, and the fragment encoder is unchanged.

The short binary dispatch now inlines through the buffered session step.
The eligible branch visits 112 → 94 arm64 and 130 → 103 x86_64 instructions,
excluding the shared mask callee. Arm64's split or non-binary fallback
keeps the same decoder but has 64 B more caller stack. No parser rule or
specification changed. These are static counts, not server measurements.

With Stable 1.101.0, the affected check passed 7/7 roots; fresh codec 144
and session 187 verified with zero errors. Native and x86_64 Linux-target
Clippy, 82 targeted WebSocket tests, six TLS tests and 14 release wire-smoke
combinations passed. Both Python harness suites and workflow lint passed.
Next: measure these stages and check the streaming fallback before adopting
any inlining based on the ready branch.

### Commit within the undivided write future

2026-12-31 — The chunk future commits a ready write before returning to
its enclosing timeout. This removes one coroutine without moving the
commit past timer observer retirement. Separate deadlines, retry and
interrupted-write handling stay unchanged. The virtual-clock regression
is now a `ritsu-ws --features test-clock --test write_order` test and
passes: a panic while retiring the previous observer cannot replay the
ready frame. The existing kernels did not change; 7/7 affected proof
roots, 82 targeted WebSocket tests, six TLS tests, 14 wire-smoke cases
and Clippy passed on Stable 1.101.0.

The isolated Linux arm64 ready-write assembly route visits 238 → 221
instructions in the waits, chunk completion and cleanup, excluding the
common clock, transport poll and accounting calls. Mac fixed layouts
remain 1,984 B echo, 880 B connection, 912 B receive, 848 B send. Reusing
the committing future in the receive pump added 16 B to the echo and
receive layouts; that trial was dropped. Next: measure the host slopes,
Linux idle allocation and p99 before attributing a server gain.

### Packed word XOR for the short append tail

2026-12-31 — Each complete four-byte key period in the short tail now
uses a word XOR, followed by at most three byte XORs. The executable
bit-vector lemma and loop invariants prove the same ordered bytes and
phase; the existing wide/narrow append and allocation rules stay in
place. The original differential mask test and stored fuzz inputs are
unchanged. New negative-control anchors cover the word and scalar tail.

The Stable 1.101.0 Linux-target probe visits 41 → 12 arm64 and 39 → 15
x86_64 instructions for four-byte tail preparation before the common
append. For one byte it visits 14 → 16 and 14 → 18, respectively. An
explicit byte loop unrolled into quartets still emitted byte XORs. This
is static code shape, not a measured improvement. The affected checks
passed 7/7 proof roots; WebSocket 68, codec 148 and session 191 verified
with zero errors. Native and x86_64 Linux-target Clippy, 82 targeted
WebSocket tests, the virtual-clock write-order test, six TLS tests and
14 release wire-smoke cases passed. Next: measure the four-byte train and
check small offers in the paired p99 screen.

### Review and merge of the cuts

2026-12-31 — The merge with main keeps the repeated look after a limit inside
the write wait that commits its own result. Breaking one guarantee at a time
in the merged tree fails a test or a proof for the write order, admission after a
flush, key reservation, wait charge, header limits, role and mask bit,
unfinished messages and every mask loop. Three gaps are closed: the start of a
relative limit was only tested with the virtual clock, which always starts first;
a short binary frame after a close was only covered by the proof; and Kani did not
reach the 64-byte blocks of the trusted append. One new test counted flush
attempts exactly and failed under load when the 1 ms retry came due early.

Of the conditions of the early flush only "the whole chunk is written" protects
data. An open read-ahead turn, a close and unfinished input only select the old
path, and no test fails without them. The screen uses a plain `TcpStream` and says
nothing about a WebSocket accepted through ritsu-http.

The affected checks passed 13/13, including Kani with its planted defects. Stable
1.101.0 compiles the echo task of `counts websocket` for x86_64 Linux to 1,984 bytes
on main and 1,968 here; the connection stays at 864. That is a layout, not the
allocator total that the 2,509-byte limit applies to; the `counts` suite passed
on Linux. No speed was measured.

The first full run on Linux found three faults in the checks, none in the code.
The proof of the masked append used up the solver limit there, while on macOS it
took 5 to 22 of 30 million units over four seeds. The four-lane XOR took up to
27 million over eight. A lemma that cuts a payload at a whole word brings them to at most
6.9 million and 61 thousand over eight seeds. One planted mask fault failed with
a message that its control does not accept, and one planted fault in the write
chunk did not compile. Both are planted differently, and both control scripts now
run to the end.

The first paired screen gave messages of 4 and 64 bytes 0.89 to 0.96 times the CPU and 0.92
to 0.96 times the p99 of the control on the four valid hosts, and the four-byte train 1.08
times the instructions of Tungstenite. Binary messages of 64 KiB got worse. The cause is the
[64-byte append](websocket-cost.md#cut-6-group-the-fused-mask-copy-in-four-lanes), which
is taken out together with its Kani harness. That the large case is now level with the
control is inferred from the counts, not measured. Of the two other hosts, an Intel 6975P-C
exceeded the client limit in the cases with 4 and 64 bytes, and the run was cancelled on an ARM host.
Later screens give the server one CPU, so that the client has more than the server can use.

The [constant that declared a flush a no-op](websocket-cost.md#cut-8-poll-the-flush-once-before-building-the-timed-wait)
is gone. An undivided send now polls the ordinary flush once before it builds the timed
wait. Local arm64 counts keep the four-byte train at 1.14 times the instructions of
Tungstenite. The hosted count gave the same ratio but no verdict, since Tokio's slope drifted by 5.5%. The proof covers the commit and the unchanged state of a pending flush, not
the poll.

The next screen failed in the 64 KiB case on one x64 host of three, by a rule that used one build of
each commit. The [new rules](websocket-cost.md#deciding-screen-on-free-linux-runners) use two builds
and the median over 25 or 10 hosts, as the HTTP screens do. No run has used them. Next: does a screen
of the control against itself pass, and then the candidate?

## Moving-core wake and shutdown

2026-12-31 — [Delivery and drainage](core-delivery.md) links the last locked
look to production queue, seat and token decisions. Verus also checks the
real slab, cancellation cursor, pinned count, final closer transfer and
ordinary external shutdown result. A temporal proof derives zero occupied
slots and no pending closer from fair retirement, pinned reporting and
ring service. It does not promise that user code returns or that an expired
shutdown succeeds. No scheduler rule changed.

Reproduce with `bash scripts/check.sh affected`. The production controls
reject parking over a notification and skipping a live slot, among other
faults. The targeted `call_loom`, `offer_shuttle`, `closing_links`,
`closing_check`, `shutdown`, `shutdown_compat` and library `retirement`
checks are tests, not proofs. Next: connect the native header and callback
histories to the checked cuts rather than assuming that mapping.

## Overload verdict despite allocator steps

2026-12-31 — The x64 overload run stopped on Tokio as well, because freed 8 MiB
bodies stay in glibc's arenas and a new step can come at any drain. The gate now
subtracts the free pages that `mallinfo2` reports and keeps its 1 MiB budget for
the rest, from the first drain on. In 18 samples of the release fixture in an ARM64
container the rest rose by at most 153 KiB, the old rule would have stopped 7, and
planted leaks of 16 KiB and of 8 MiB outside the Rust allocator were rejected. The
free pages peaked at 32.4 MiB on Tokio, 24.7 on the candidate and 16.5 on the present
core. [Cause, limits and reasons](task-core-swap-checks.md#allocator-pages-in-the-overload-check).
These are tests and observations on one machine. Next: the paired run on x64 and
ARM64 with allocator readings.

## 2026-12-31 — Rounds 28 and 29 on main, and a candidate for the core

Both rounds landed with `4056221c`. In [its full Checks](https://github.com/mkusaka/ritsu/actions/runs/52930703159)
all 25 jobs that got a runner passed. The Windows job got none before the run was
cancelled, and the macOS run of that commit was cancelled as well.

Merged, each with its own section or page:

- Checks of the production code by tools that do not share Verus's assumptions:
  [Kani, GenMC, herd7, Flux, Prusti, Creusot and Aeneas](checkers.md), five
  [system models](system-models.md) and an [inventory of atomic accesses](atomic-accesses.md).
- Repairs: a [guarded stock credit](core-park-proof.md#stock-and-line-obligations-before-the-weak-memory-check),
  [idle HTTP/1 probes](#interrupted-http1-idle-probes) that take neither an interruption nor
  a poll without an answer for silence, and HTTP/2 handlers that
  [see their flushed reply](http2-output-proof.md#shutdown-and-control-selection) after a clean disconnect.
- Measurements and jobs: [memory of held HTTPS connections](https-memory.md),
  the [cost map](cost-map.md) and the [protocol, memory and overload checks](task-core-swap-checks.md)
  for the replacement.

The present core stays the default. A candidate for the replacement is frozen at
[`48a3162f`](https://github.com/mkusaka/ritsu/tree/exp/replacement-candidate), with shared
queues first and owned queues for eight and more workers. Its smoke jobs, the long soak and the paired
[HTTP/1.1 screen](../.github/workflows/http1-cost.yml) of a separate branch are started and
have no result yet. Proofs, bounded models, tests and timings are kept apart on the linked pages.

Next: do the smoke jobs and then the screens of exactly this candidate meet the
[replacement conditions](task-core.md#conditions-for-replacing-the-present-core)?

## WebSocket echo cost

2026-12-31 — Server-only Linux arm64 counts put a 4-byte binary echo at
3,356 instructions/message versus 1,775 for Tokio/Tungstenite. The verified
short mask append skips its empty block iterator; system absolute timeouts
build the same timer only after Pending. The staged late slopes are
3,356 → 3,270 → 3,034 Ir/message. Text, four fragments and payloads up to 64 KiB
were also counted. The [function ranks and HTTP/1.1 follow-ups](websocket-cost.md)
separate codec, I/O, allocation and timer state; some large-message samples
are sensitive to the read boundary. The WebSocket codec specification and
trusted whole-block iterator contract are unchanged; timeout selection still
trusts the transport's pending/cancellation rules and the underlying clock.

No throughput, CPU or p99 gain has been established. Next run the paired
[free-runner screen](websocket-cost.md#deciding-screen-on-free-linux-runners)
with a matched control on x64 and ARM64, keeping the interrupted-close repair
on both arms if it is included.

## HTTP/1.1 request cost

2026-12-31 — The [server-only instruction ranks](http1-request-cost.md) put
one serial GET/empty reply at 9,779 versus 7,625 for Hyper/Tokio on Linux
ARM64; the 32-request train gives 8,008 versus 4,169. At 30 ordinary fields
Hyper performs more name conversion and allocation, and that instruction
comparison reverses. Three cuts leave complete heads and exhausted fixed
bodies out of waits, avoid redundant packed-field passes, and prepare the
common status and zero body length. The combined late slope is 8,545 for the
one-field GET and 34,084 versus 35,951 at 30 fields. Some intermediate slopes
are unstable; these are work counts, not CPU or latency results.

`python3 -B scripts/run-proofs.py crates/ritsu-http-proto/proofs/framing.rs
crates/ritsu-http/proofs/http_server.rs` checks the fixed end, packed-list
suffix, and length emission in context. The dated status adapter and peer
waits have wire/corpus and scripted peer tests; proofs still assume the
allocator, the transport poll contracts and the wall clock. Next use the
[paired free screen](http1-request-cost.md#what-stays-and-what-decides) to
choose whether to land the cuts; keep all slow-peer deadlines and stop if the
duplicate drifts.

## HTTP/1.1 serial and train shape

2026-12-31 — [The follow-up](http1-request-cost.md#shape-follow-up-flush-before-the-next-handler)
separates the one-request and 32-request shapes. The measured Hyper builder
has pipeline flush deferral off. Do not adopt that option: a completed reply
must be flushed before a later handler or input wait. The candidate instead
uses a scalar socket write for one slice, clocks the write/flush deadlines
from their existing pacing samples, and only signals exchange return after
collection has armed the wait. The number of ready writes and flushes is not
cut. No parser, corpus, reuse gate or output-retention policy changed. The
boxed-handler trial was reverted: `cargo +stable test --locked -p ritsu-http
--test idle_memory -- --nocapture` reported 15,728 live idle bytes per HTTP/1.1
connection with the trial, 15,209 without it, and 15,224 at the matched control.
This is an allocation count, not timing.

`python3 -B scripts/run-proofs.py crates/ritsu-http/proofs/http_server.rs
crates/ritsu-http-proto/proofs/framing.rs` passes (57 and 291 verified,
respectively). The shared handoff steps cover both settlement orders; the
proof trusts the mutex and sticky notification contract. Existing output
cursor and framing checks still trust the I/O and clock boundaries. Stable
`ritsu-http` peer replay (`server_cuts`, `fuzz_server`), `ritsu-http-proto`
`corpus`, and the flush-before-handler and partial-write tests passed. These
are separate from the proof. The new paired screen retains the old control
cells, adds explicit serial and train cells, and records separate ARM64
Callgrind and syscall samples. No post-cut ratio, throughput or p99 has been
measured. Next: run the screen and test the per-function predictions against
a stable same-fixture control, not historical totals.

## 2026-12-31 — How long a hostile client can hold a connection

The time after an overload is no longer a list of cases: a [model](system-models.md) picks
every event, order and time, and requires each of 266 combinations to occur. The
[bound B](overload.md#how-long-a-connection-keeps-its-seat) is exact there (160,051 states),
[proved](http-server-proof.md#longest-hold) for all limits on the production decisions
and met to the tick by 12 replayed paths on the server in virtual time. The proof
trusts the clock, the scheduler, the operating system, the adapter and that handlers end.

Next at the time: choose an age for public HTTP/2. The [one-hour drain
policy](http2-api.md#limits-that-applications-meet) is now settled; implementation
and acceptance tests remain.

## Native HTTP/2 request cost

The [server-only count](http2-request-cost.md#baseline-server-only-instruction-slopes)
compares the native driver and Hyper/h2 over the same Ritsu runtime. On
Linux ARM64 with Callgrind, the native control spent 103,298 instructions
per late serial 30-field GET vs 49,491 for Hyper/h2. In the native 100-stream
burst, the coalesced grant routine accounted for 11,547 late instructions per
request, including searches that did not select credit; the burst slope was
unstable. The candidate removes redundant assembly, serialization, field
validation and HPACK table probes without changing request bounds or reply
retirement. Stream refinement checks the same input bytes at the decoder
boundary; the HPACK proof checks codec semantics separately. The next
question is whether the matched [x64/ARM64 screen](http2-request-cost.md#reproduce-and-decide)
finds a CPU or throughput gain without a p99 regression. Instruction slopes
and checked wire replays are not timings.

## Native HTTP/2 packed fields and indexed output

The [shape replay](http2-shape.md#server-instruction-results) compares
`e888620e`, packed fields `1da34914` and indexed output `d7e00b69` with
Hyper/h2 on Ritsu. Median late ratios in three Linux ARM64 Callgrind runs
are 1.187, 1.156, 1.133, 1.152, 1.188 and 1.325. The 100-stream case
misses 1.2 on all three; one upload repeat misses and the early train also
exceeds the target. The [exclusive profile](http2-shape.md#where-the-gap-remains)
accounts for the remaining cost. These are not timings or adoption evidence.

`bash scripts/check.sh affected` passed. HPACK span and table refinement,
stream slot order and credit rules are proved; the ready cursor and HTTP
projection are tested. The unchanged h2spec expectations matched, including
seven known differences. Next measure allocation sites and full-turn row
visits and run the paired two-architecture screen before promotion.

## HTTP/2 integration and screen history

The [verification review](http2-shape.md#verification) restored a lookup
negative control and traced a fuzz timeout to the scripted peer. The first
[screen under the revised rule](http2-shape.md) passed 27 cells and left
all three burst100-paced metrics undecided. The repeat must be judged with
that run; neither times the merge with newer main.

## HTTP/1.1 integration and screen history

The [planted-fault review](http1-request-cost.md#review-with-planted-faults)
found tests for 29 of 30 faults on the candidate. This is test evidence, not
an extension of the proof. The surviving fault cannot be distinguished by
moving the test clock within one poll.

Two earlier request-cost screens had no verdict and a third failed under its
original rule. The [repeatable paired screen](http1-request-cost.md#what-stays-and-what-decides)
used a matched ancestral control for the candidate. The instruction
counts do not establish the 1.10× Hyper target for the train.

## 2026-12-31 — Peers that cost less than the server

The first HTTP/2 screen has no verdict, because its peers and not the servers were at their
limit on every host. Both HTTP screens now follow [one method](http2-measure.md#request-cost-screens-one-method-for-http11-and-http2):
one CPU for the server, a cheap HTTP/2 peer, and a judge that lists every invalid cell. Tests of
the judge, the wire format and the fixtures pass. On the runners the peers stayed under their limits in all but a few rounds.

Both runs failed, but so would a second build of the control's own commit have. The
[new rules](http2-measure.md#rules) use two builds of each commit and the median over 25 or 10 hosts. Redrawn from
the recorded rounds, a screen without a change passes in at least 95% of the cases and a CPU loss of 5% is found
in at least 95%. The [final verdicts](http2-measure.md#final-paired-screen-verdicts)
record the control calibrations and the candidate results separately.

## 2027-01-01 — Validate counts at stream boundaries

The [count review](record/io.md#checking-counts-from-stream-implementations)
checked where caller-provided stream counts become buffer positions. The scalar
fallback for a vectored write now checks against the single slice it actually
passed, and an interrupted append that changed the length is not retried.
Adapters check counts at the trait boundary, and HTTP/2 checks before advancing
its output cursor.

On stable Rust, 127 focused tests passed across `read_append`, `transfer`,
`buffered`, the HTTP client and server, the two HTTP/2 write-count tests and the
compatibility adapters. Removing each of eight count guards in turn made its
regression test fail. These are executable tests, not proofs of stream
implementations. Existing bytes in an append buffer remain the responsibility
of the source. No instruction counts were measured.

Next: run full Checks on the integrated revision.

## 2027-01-01 — HTTP deadlines under ready I/O

[HTTP deadlines](http-deadlines.md) records the call-site inventory, conditions
for a completion to win at expiry, the loopback observation and paired
instruction counts. Ready HTTP/1.1 head and trailer fragments and a ready
upload reproduced the bug in scripted tests. An HTTP/2 virtual clock exposed a
50 ms upload waiting for the one-second patrol. The unchanged shared timeout
checks on `Pending`, so the fix keeps it around the complete operation instead
of renewing a zero-duration race. HTTP/2 now arms the next deadline when it parks.

The tests and counts are not a real-time proof. The bounds assume cooperative
polls, eventual scheduler service and a progressing clock. Next: repeat the
socket observation on an independent Linux host if the size of the old overrun
matters for deployment.

## 2027-01-01 — Round 28 integration review

The HTTP/1.1 and HTTP/2 changes share the stream count checks. HTTP/1.1
bounds buffered appends and the write cursor; HTTP/2 checks each scalar or
vectored offer before updating its cursor, and checks the actual read slice
before publishing a page count or a lookahead header. The added wire test
exercises both the narrow header read and the DATA lookahead read.

The HTTP/1.1 handoff arms under the same lock as settlement and relies on
`Notify` retaining an early signal. A complete head or exhausted fixed body
can skip a watchdog without waiting; the drain still checks shutdown before
reuse, and a blocked write still has its own deadline and progress check.
HTTP/2 collects consumption and endpoint cancellation before selecting
output, rearms stream grants on receipt or consumption, and holds terminal
receipts through flush. Its cursor walks stable rows until receipts can
retire them. The stream, compressed/decoded field, control and reset-rate
limits still apply before admission or selection. These are source-review
observations, not proofs of wake delivery or transport behavior.

The HTTP/2 rearm can make at most one extra transport read before yielding.
Both reads go through the TLS poll adapter when TLS is selected; neither
feeds ciphertext around the record meter. A TLS `Pending` with no plaintext
leaves no new input to parse and retains the adapter's wake obligation.
These cuts do not implement [HTTP/2 age-based drain](http2-api.md#limits-that-applications-meet)
or settle independent progress beside unread bodies.

Next: full Checks on the integrated revision. The [paired screens](http2-measure.md#final-paired-screen-verdicts)
did not time this tree.

## 2027-01-01 — Deadline repair on round 28

Merged `b92c78ea` and audited [every ready-I/O loop and its deadline](http-deadlines.md#ready-io-loop-audit-after-round-28).
Incomplete heads and chunked drains still use whole-operation watchdogs;
HTTP/2's new rearm, selection and receipt paths return to the same bounded
turn. Search for an earlier H2 alarm only when actually parking and skip
rate division when grace is already beyond the alarm.

Nine guard-removal controls compiled and failed the intended tests on the
merged sources. The [paired ARM64 Linux instruction counts](http-deadlines.md#round-28-instruction-counts)
put the largest fixture median increase at 0.68% against `b92c78ea`. These are
request instruction counts and executable tests, not a latency or scheduling
proof. Next: reproduce on a separate Linux host if a deployment needs a
CPU or wall-clock verdict.

All eight stream count controls failed their expected test assertions on
this tree (each test command exited 101, control driver exited 0). Focused
HTTP/1.1, HTTP/2, TLS record-turn and HTTP/2 over TLS tests exited 0.
The [paired screens](http2-measure.md#final-paired-screen-verdicts) did not
time this tree. Next: full Checks and the fuzz workflow, including the TLS
stream target with its updated harness.

The first full Checks run rejected a test fixture's tuple type in Clippy
and duplicate checked writes in the Hyper and Tokio adapters. A local type
alias keeps the fixture cases unchanged, and one internal implementation
now checks writes for all three adapters. Futures I/O still maps interruptions
and would-block errors to a wake and retry. No transfer rules changed.

## 2027-01-01 — Independent review of the candidate's nap look

Keep the nap look in the shared-queue candidate. The existing
`a_worker_whose_naps_hide_from_the_lookout_still_helps` test failed at its
help assertion with only the old post-nap behavior restored (101), and
passed with the repair (0). Run it with `cargo +stable test --locked -p
ritsu-core-proto --lib --features replacement-candidate
 a_worker_whose_naps_hide_from_the_lookout_still_helps`. The separate
`python3 scripts/models/help_bound.py` bounded model passed (0), including
its old-rule control. Neither checks a deadline for threads or delivery.

The [review and paired counts](core-park-proof.md#one-task-behind-a-blocked-turn)
limit the two-look argument to eligible observations by one helper. A
just-woken worker can be mistaken for a stalled one without transferring
ownership twice. Nine matched pairs on one Mac added 0.155–0.254 patrols
per reply; three pairs were inconclusive. No timing was judged. Next:
check the exact integrated candidate on the staged replacement screens.

## 2027-01-01 — Who helps a task behind a blocked turn in the replacement candidate

A review found that the proved rule "somebody looks after long turns" is empty for the
candidate, because its lookout replaces the worker watcher. Checking that found a defect: a helper
that naps between two samples of the lookout never looked, and a lone task had no bound. Now
the end of a nap is a look, and [two eligible looks by one helper](core-park-proof.md#one-task-behind-a-blocked-turn) suffice under the stated premises.
Kept apart there: what Verus proves, a search of every state of the clock rules,
Shuttle runs of the shared candidate with the lookout on, native thread tests, and
measurements from a loaded machine. On macOS with Rust 1.101.0, the candidate's
30 `runtime_shuttle`, 13 `lookout_park`, and 13 native `lookout` tests passed in release mode.
`BASELINE_RUST=1.101.0 bash scripts/lookout-model-control.sh` passed the three unmodified cases
and rejected all three controls. The first control revision could abort during teardown before
printing the nap failure; the nap case now records the outcome and joins before asserting.
The simulated timed wait and bounded-shutdown join exception are model-only; the native
clock, condition wait and join behavior are unchanged.

The integration first stopped at two source-text guards, before either
of those scripts reached its verifier controls. The guards now check the
renamed clock and elapsed-time calls, the native and simulated wait
selection, and the expanded model shutdown guard. No theorem, control,
or native wait and shutdown order changed.

Next: does the repaired candidate keep its CPU at 5,000 replies/s on the judged hosts?

## 2027-01-01 — Probe evidence on the replacement candidate

The old idle proof gave cached Pending the same meaning as an empty read.
The [new-core attempt](core-readiness-proof.md#fresh-read-evidence) now proves
that a marked read cannot return Pending past budget admission without its own
WouldBlock receipt. The [HTTP evidence client](http-client-proof.md#one-poll-input-check)
checks reuse from that receipt and denies unconfirmed or foreign Pending.
This is a proof of two production cuts, not of the async path between them.
The generic `AsyncRead` API still erases the receipt. The reported FromTokio
reproduction (20 of 20) is an unchecked producer boundary; its product fix
is separate. [Other such premises](observation-assumptions.md) are classified
by whether their producer can be linked to our implementation.

With the pinned Verus, `source_attempt`, `idle_evidence`, `client` and
`http_server` verified (23, 46, 28 and 75 items, respectively, zero errors).
The readiness and HTTP controls reject skipped attempts, interruption,
Unknown admission and loss of the mark. Native tests pass for the cached
miss, HTTP mark, stray bytes, TLS interruption, Tokio budget and a hostile
read through both futures-io adapters. These are executions, not wrapper
proofs. Next: decide how adapters that can preserve evidence should pass it
through async reads without blessing opaque foreign Pending.

The [nap decision](core-park-proof.md#extracting-the-nap-decision) now proves
that a due shared-queue worker must start a patrol and that two eligible
observations of a fixed awake turn suffice to attempt a steal. The call and
sole deadline write are source checked. The nap regression and the bounded
model passed; neither gives a wall-clock bound. On stable arm64 macOS all
symbol instruction counts stayed equal in three paired builds. Callback and
eager-deadline alternatives grew the loop by up to 44 and 39 instructions,
respectively, and were dropped. Next: native clock and service remain
assumptions; evaluate the integrated candidate on its replacement screens.

## 2027-01-01 — Retire the December handoff

- **Scheduler (`handoff/20261229-shard`):** The old screen and its misses are
  recorded in the [shard report](task-core-shards.md). The follow-up tried fixed
  and adaptive lookout cadences; the fixed 10 ms trial missed the help limit
  and four ARM64 scenarios were inconclusive. The [remaining light-load and
  paid-run gates](status.md#the-new-task-core) belong to the replacement candidate.
- **Callback order:** The [Linux recount](checking.md#callback-order-results)
  recorded the two configurations separately. Its new survivor got a regression
  test; the recount totals were not changed.
- **Nightly seeds (`handoff/20261229-seeds`):** [Deep checks](../.github/workflows/deep-checks.yml)
  use the five-part runner. The [original run above](#2026-12-29--security-audits-and-split-nightly-seeds)
  records the shared seed, scale, coverage and timings.
- **Diagnostics (`handoff/20261229-diagnostics`):** The shard report links to the
  archived comparison script. The pipe-delay patch stays a timing reproducer,
  not a test change to land: it adds a fixed blocking sleep rather than checking
  an ordering. **Admission (`handoff/20261229-fair`):** the branch landed; the
  policy question is still in [status](status.md#for-the-owner-to-decide).
- **HPACK:** The separate review ended without a report and is not counted as a
  pass. The current [known-attack checks](security-protocols.md#http2-and-hpack)
  and [proof boundaries](hpack-proof.md) own the remaining questions. Neither
  is a substitute for a new independent review.

These dispositions come from repository history and the integrator's status,
not new measurements or a rerun of the design screens. Next: finish the
request-cost integrations and start the replacement screens.

## 2027-01-01 — Nightly mutation triage

[Run 53081618274](checking.md#nightly-mutation-triage-2027-01-01) exposed six
regression-test gaps among 28 new survivors. The other cases were equivalent,
acceptable differences, or outside the nightly build or test scope. Tests
cover channel observer behavior, rate-limit diagnostics and readiness under
its opt-in feature; the existing Verus control covers the large HTTP header
estimate. Neither the sampled shards nor their tests constitute a proof of
the whole system. Next: rerun the six workloads on Linux and check the swap
generator's early stop at external test modules before repartitioning.

## 2027-01-01 — WebSocket fragment tail and turn bound

The [old screen](websocket-cost.md#fragment-tail-miss-and-next-pilot) missed one
of 15 cells: x64 p99 exceeded 1.20 on three EPYC 7763 hosts. The unchanged
pair passed, but relabeling its builds could exceed the cap in 5 of 24
comparisons on that CPU. The cause is unresolved and the verdict stands.

The [follow-up](websocket-cost.md#message-path-and-repair) caps one decode
offer and charges headers and controls separately from data. Scripted stream
tests preserve exact echo bytes, reads, writes and task turns. The Linux
ARM64 local loopback count shows +0.05% late instructions for 64 KiB binary
fragments and −41% for the four-byte train. These tests and counts are not
hosted timings, and do not prove async scheduling. The [decoder proof](websocket-proof.md#decoder-invariant-and-scope)
checks the held-data measurement. The [repaired candidate](websocket-cost.md#passing-screen-and-integration)
passed 15 of 15 cells after both pilots and the full calibration.

## 2027-01-01 — Link the TLS adapter observations

`python3 scripts/tls-links.py` checks the `Source`, record/flight and
turn groups in that order. The observation inventory was not imported;
[the TLS proof page](tls-proof.md#production-adapter-links) records the
three groups and their remaining contracts. Verus checked 11 receive,
8 send, 13 turn and 10 meter items. Fourteen semantic mutants were
rejected, including erased EOF/error, reset or missing ciphertext
progress, lower-side substitution, stale allowance and early wake before
fault publication. Source-cut controls also reject foreign guard/window
selection and different batches and epochs.

The record allowance from `0479f939` is an accepted-record bound; a
rejected debit may remain over the threshold in the failed session.
A record that produces plaintext earns credit and cannot hit this
rejection branch. Rustls observations, the physical progress of a
suspended lower write, native mutexes, implicit Drop and delivery remain
premises. No production or dependency input changed. Next: link physical
foreign progress only where the transport's contract can supply it.

## 2027-01-01 — Independent HTTP deadline review

The [review](http-deadlines.md#independent-deadline-review) records the timeout
contracts, two HTTP/1 completion regressions and an HTTP/2 handler-seat alarm
omission. Stable Rust passed 201 native HTTP tests, 101 compatibility tests
and nine prototype test-clock cases on macOS. The three opt-in counterexamples
fail on `318ce63d`; both HTTP/1 cases pass on `893a3e00` and the handler-seat
alarm fails there too. The new checks cover registration-time expiry, rearming
at different stream deadlines, credit and seat return, and HTTP/1 reuse on the
prototype socket. They depend on the scripted transport and sampled clock,
not an end-to-end scheduling proof or a CPU measurement. No product code
changed in the review.

Next: preserve buffered and interrupted completions within the stated work
budget, and decide whether retained handler seats need an exact alarm or a
separately documented patrol bound.

## 2027-01-01 — Deadline review follow-up

The three review reproducers exited 101 before the fix and now pass as normal
cases. Expiry prevents a refill, not consumption of buffered body data or
terminal fields; a blocked upload gets one nonblocking read retry before its
last write attempt. An already decoded HTTP/2 END_STREAM still allows the
handler to read buffered DATA and trailers after the stall deadline.

The retained-seat test checks cancellation by the documented patrol bound.
The exact-alarm scan raised the one-header H2 GET count by 0.28% median and was
not kept. [Counts and checks](http-deadlines.md#review-follow-up) are
userspace instruction measurements and executable replays, not a proof of
OS scheduling or timer delivery. Next: revisit exact seat alarms only if their
bookkeeping can be shared without charging the request path.

## 2027-01-01 — HTTP deadline and idle probe integration

The [HTTP/1.1 idle check](tcb.md#http-idle-probe) now asks known Tokio streams
for current input and refuses reuse for other adapted streams. `FromFutures`
keeps the checked transfer count from round 28 as well as the wake that marks
an inconclusive idle check. The [deadline and reuse rules](http-deadlines.md#interaction-with-http11-connection-reuse)
remain separate. HTTP/2 routes frames to live streams and does not require an
empty wire before opening another stream.

Stable `cargo test --locked -p ritsu-http --features test-clock` and
`cargo test --locked -p ritsu-compat --all-features` passed on macOS, as did
`cargo test --locked -p ritsu-compat --all-features --test tokio_idle` in an
ARM64 Linux container. Merged-source controls each exited 101 when they let
stale readiness or unknown adapters stand for emptiness, omitted the Unix
socket check, or removed a deadline guard. The untimed write control alone
still passed because the explicit retry budget held; disabling both guards
failed the expected test. These are replay and real-socket tests, not proofs
of reactor or timer delivery. Next: full Checks on the integration branch.

The [first full Checks](https://github.com/mkusaka/ritsu/actions/runs/53139004745)
passed the new Windows build but found three stale lockfiles, a duplicated
pending-read condition, two Clippy errors in shared HTTP/2 fixtures and two
HTTP/1 allocation byte limits exceeded. A struct literal fixed Clippy in the
native fixture but could not construct the non-exhaustive type in the compat
fixture; both now set the same fields through the enclosing `ServeConfig`.
The adapters share the pending-look condition without sharing their reads.

With Rust 1.101.0 in x86-64 Linux Docker, the `counts http` fixture reproduced
1,403 and 1,857 allocated bytes per request for one and ten fields. Removing
the spent-rate check recovered 16 bytes but failed its regression. Keeping the
check and ending the allowance's scope before the write await gave the same
1,387 and 1,841 bytes, below the unchanged 1,395 and 1,851 limits. Both still
used five allocations per request. These are allocation counts, not timings;
the full counters and remaining suites are checked by CI.

## 2027-01-01 — Connection retirement and the last seat

The [default accept-scope proposal](accept-scope.md) was withdrawn. Keep
independent detached work and the one-hour HTTP/1.1 retirement policy; require
GOAWAY and drain at that age before native HTTP/2 is public. The new core
[reserves assigned seats](task-core-stage2.md#owner-decision-capacity-handoff)
at replacement, not before. Both pages link to the pinned sources used for
comparison.

On the unchanged source, stable `cargo test --locked` passed all three targets:
`-p ritsu-http --features test-clock --test age` (14),
`-p ritsu-core-proto --lib retry_tests` (25), and `-p ritsu --test spawn` (41).
All exited 0. These are regression tests and source readings, not proofs or
measurements. The tests rely on cooperative polls and do not establish the
future HTTP/2 age path or the final public adapter. Next: check the public
candidate's reserved-seat behavior and implement and test HTTP/2 age-based drain.

## 2027-01-01 — Runtime swap scanner

[The scanner repair](checking.md#runtime-swap-scan) restores 52 runtime swap
candidates hidden by external test module declarations. Of those, 31 have
no exact trial in the earlier archived campaigns. The scanner regression
fails at the old cutoff and passes when only inline test bodies are skipped.
Focused macOS runs tried both restored runtime inventories. Three new tests
reject their exact swaps, and eight mutations fail source-order checks,
four added here. These are generated swaps, tests and source controls, not
proofs of callback order. Next: check the repartition with the full Linux suites.

## 2027-01-01 — All seven Linux swap parts

[All 14 shard artifacts](checking.md#full-linux-swap-campaign) reconcile
against the scanner's 340 candidates. Eight previously unlisted swaps now
fail behavioral tests, and 26 have documented dispositions. The event-role
regression needed a parked-worker precondition and read-only descriptors
to distinguish the two orders on Linux. The TLS fuzz harness is inherited
from main. The regression trials are tests of exact mutations, not proofs;
next, run Full Checks on the integrated branch.

## 2027-01-01 — TLS links and swap scan integration

[Checks 53144923762](https://github.com/mkusaka/ritsu/actions/runs/53144923762)
failed two selector cases: `wire.rs` and `stream/loan.rs` are inputs to the
new TLS links, but the expected suites still described the old proof inputs.
The tests now require the affected proof and control suites; selection is
unchanged. All 44 selector tests passed locally.

The four-worker demo job failed before reaching its load run. The service
fixture treated a WebSocket close during the first drain as a missing text
line. Its burst can already cause a fourth lag episode, depending on when TCP
accepts writes. The test checks the order of every delivered line and requires
three lag notices and the exact policy close if the room evicts the reader
before that drain ends. In either case it still checks that the fast client
keeps receiving and the room records exactly one eviction. The 21 release
library and service tests passed on macOS. No runtime policy or limit changed.
[Full Checks on the merge](https://github.com/mkusaka/ritsu/actions/runs/53147904925)
passed quick and both demo sizes. Stable, features and uring each failed
Clippy: two swap regressions used wakers with empty wake methods so they
could observe when the last reference was dropped. The fixtures now record
unexpected wakes as well as retirement; a static no-op waker would remove
the retirement check. Targeted Linux cross-target Clippy and the scope
regression on macOS both exited 0. Next: repeat full Checks with the fixed
fixtures.

## 2027-01-01 — Projected proof cache inputs

Editing `stream/fault.rs` was not a reproducer: the runner already found it
through `stream.rs`. A temporary TLS turn template module under a different
name, reached only by the generated root, reproduced one reused script pass
after editing that module. The new runner test makes that edit break the
proof and expects exit 1; the old runner returned 0 without invoking Verus.
The first common repair could still hit an old script key after a trace had
been refreshed for a different template. Versioning script keys and traces
excludes those entries without discarding the independently audited verifier
answers. With the fix, the unchanged generated root reuses its pass and a
module-only edit reruns the TLS checks and passes for the harmless edit.

This checks cache invalidation, not any TLS protocol property. Complete proof
results still depend on the verifier and its dependency report. Next: run
full Checks with both layers of reuse disabled on the merged TLS and HTTP links.

## 2027-01-01 — HTTP/1 adapter links

`python3 scripts/http-links.py` checks production text of the
[pool checkout and client exchange](http-client-proof.md#production-adapter-links)
and of [server keep-alive](http-server-proof.md#production-adapter-links) with
Verus and rejects 25 wrong edits. No production code changed. The
[body deadline](http-deadlines.md#review-follow-up) is now stated as one
cooperative budget after expiry and tested as that bound.

Trusted: streams, parser, connector, kernel `WouldBlock`, Rust ownership and
destructors, and the source cuts, which only compare text. Not linked: HTTP/2,
WebSocket, TLS and the lowering of `async`. Next: a fixed row for the
observation assumptions once that page is merged.

The common launcher initially ran the HTTP script without reporting inputs
because its trigger-reporting option was unknown. The option now goes into the
verifier key like other value options. A fresh check stored the projected HTTP
inputs and the unchanged repeat reused its pass. The 15 HTTP age tests and
Clippy for that target passed locally. The first `affected` run stopped at
three old selector expectations: the HTTP links now depend on Tokio I/O and
HTTP serving code, and suite selection conservatively matches the demo's
`server.rs` by basename as well. The targeted selector tests passed with
the corrected expectations.

## 2027-01-02 — HTTP/2 and WebSocket adapter links

`python3 scripts/http-links.py` now also checks the HTTP/2
[driver adapters](http2-output-proof.md#driver-links), and
`python3 scripts/ws-links.py` the WebSocket
[session bookkeeping](websocket-proof.md#session-links). Both require listed
wrong edits to fail. The only production change is a precondition in the
annotation of the HTTP/2 output: no frame head is offered without its body.
Besides that, a refused page store now clears the read offset with the pages.
It kept the offset of a partly read page, which breaks the premise of the
verified `request_pages::read`; no effect was observable, since the empty read
returns first. One stated premise was too strong: a refused store does not
always reset the stream. When the DATA frame ends a stream whose reply is
already closed there is nothing to reset, and
`a_refused_last_page_of_a_closed_stream_ends_the_read_at_the_flush` shows the
reader's error arriving with the flush. An assertion of RST_STREAM fails there.

Trusted: streams, mutexes, the identity of each mailbox, wake delivery,
destructors and the lowering of `async`. Source cuts only compare text. The
projections rewrite comparisons that the verifier cannot specify.

The turn bound from `perf/websocket-fragments` is merged and the WebSocket
links follow it. They now also cover the
[turn bound](websocket-proof.md#session-links): a bounded offer per step, the
charge, the checkpoint and the wake of `yield_now`. The HTTP/2 links gained
the credit hand-over and the seat return.

The page-offset repair was counted with `perf/h2_count.py` (Linux ARM64,
stable 1.101.0, native server, `cd9dbe21` against `2569f7ba`), once with three
repeats of one side then the other and once with five alternating repeats.
Late instructions per request, medians before and after: `post16k-serial`
48,908 and 51,757, then 51,501 and 49,683; `get1-serial` 34,896 and 34,954,
then 34,975 and 34,925. The 16 KiB upload changes sign with the order, and in
the first run the charge and page functions counted the same on both sides: no
difference is established beyond the scheduling noise.

## 2027-01-02 — Mini-Redis application port

Ported the pinned upstream default application to the present Ritsu core.
The [comparison](mini-redis-port.md) records eight ranked findings: native
adds 106 production code lines and compat adds 73, without changing a Ritsu
crate. In particular, a rejected `Send` handler future need not be `Sync`,
and the TTL fixture must scope both worker tasks that read its clock.

On macOS arm64 with stable 1.101.0, all-target checking and Clippy passed
both variants. Targeted tests passed for TTL, subscribed/idle shutdown, and a
16 KiB frame with pipelined commands on both arms, and blocking hostname
resolution on native. Linux Checks runs the full upstream suite and the
added cases for both arms. This is functional evidence, not a proof or timing
result. It depends on OS loopback, the present scheduler and the locked
libraries. Next: run the same suite on the signature-preserving core switch;
review rejection diagnostics before freezing the API.

## 2027-01-02 — The private HTTP/2 driver retires old connections

At `max_connection_age` the driver sends GOAWAY with the largest stream ID and a
PING, and on the reply or 10 s later the final GOAWAY. Proved: the two deadlines
and the cut, for any state of the stream machine ([proof](http2-output-proof.md#connection-age)).
Tested only: a client that crosses the notice is served, and one that never
answers and keeps sending requests, resets, PING, SETTINGS and WINDOW_UPDATE is
closed by the age plus 10 s, 300 s, a patrol and `drain_timeout` (virtual time).
The `h2_driver` fuzz target now reaches the notice and the cut, with the rule that
the server sends that one PING behind it. Trusted: the clock, wake delivery,
handlers that return from a poll. No timing was measured.

[Instruction counts](https://github.com/mkusaka/ritsu/actions/runs/53204546825)
(`perf/h2_count.py`, Linux ARM64, stable 1.101.0, `a89fb573` against `ed66420e`,
one run), late slope per request before and after: `get1-serial` 35,442 and
35,585, `get30-serial` 57,893 and 58,076, `reply1k-serial` 39,489 and 39,804,
`post16k-serial` 48,752 and 50,031, `get1-train` 27,477 and 27,854,
`burst100-window` 30,968 and 30,674. The serial GETs rose by 0.3 to 0.8%. The
last three are within what this count has varied between identical sources, so
no difference is established for them. Open before exposure:
[unread bodies](http2-window-sharing.md) and the owner's [questions](http2-design.md#questions-for-the-owner).

## 2027-01-02 — Record the core replacement trials

Keep the fixed runtime. [Stage 1](task-core-swap-checks.md#stage-1-attempt-1-no-replacement)
rejected `a7e91fa6`; `0e77171c` calibrated ARM64 depth with controls only
(`perf/replacement_power.py --depth-controls`). The immediate-wake pilot
helped one x86-64 host, not ARM64 burst CPU. The `5a0120bd` alarm model
refuted unconditional ring suppression under ideal scheduling; native
clock, OS service and the `e07db46b` production-to-model link remain open.
`aa19860e` rehearsed planning only. None qualifies the next revision.

The [public replay](task-core-swap-checks.md#public-switch-counts-and-coverage)
at `912316a0` and the [task-cell count trial](task-core-prototype.md#six-native-send-task-cells)
at `d13c00e3` are branch evidence, not timings of `main`. The [audit and
mutation replay](security-runtime.md#rows-checked-again-on-the-new-core) at
`bd583d05` and `25ac8038` separate tests, source controls and executable
proofs; they do not prove native wake delivery or all pin/drop paths.
Next: attribute ARM64 burst cost and replay the deadline-safe alarm path;
freeze a revision only for a fresh stage 1 run under the same limits.



## 2027-01-01 — Linux code counts for the integrated candidate

The [six static instruction cells](core-park-proof.md#extracting-the-nap-decision)
match on Linux arm64 and x86-64 targets with stable 1.101.0, both with just the
nap extraction and with the full proof and documentation merges. No cell
exceeded the 0.5% stop threshold. This compares assembly from the same paths;
it neither tests native execution on both architectures nor judges CPU cost.
Next: check correctness and smoke on one immutable ref before stage 1.

The first [correctness run](https://github.com/mkusaka/ritsu/actions/runs/53133391529)
stopped before the Windows tests. Its toolchain install used Bash variable
syntax under the runner's default PowerShell, passing an empty toolchain
name. Run the install under Bash, like the tests it prepares. The failed
run does not qualify; repeat the full gate on the new revision.

On the restart, both prototype correctness runs and the smokes passed, but
[full Checks](https://github.com/mkusaka/ritsu/actions/runs/53136814779)
stopped in the Herd source extractor. The promotion flag's load moved into
`source/attempt.rs`; its store stayed in `source.rs`. Resolve the two sites
where they now live and check extraction locally. Keep the operations, the
memory-order controls, and their expected outcomes unchanged.

## 2027-01-01 — Observe complete HTTP/2 teardown in protocol cells

The [x86-64 protocol smoke](https://github.com/mkusaka/ritsu/actions/runs/53143921381)
checked all six replies including warmup, but the Tokio reference reported
one broken pipe on HTTP/2 over TLS shutdown. Completing the Hyper request
dispatcher does not join its separate connection driver. Keep the client
runtime alive until the driver releases the transport, so it can finish
the existing drain. No reply or server-error check was removed; fresh
connections now include complete teardown in the measured operation.
The regression holds the transport open after the dispatcher completes. It
failed with the dispatcher-only wait restored and passed with the repair.
The local shared-queue smoke checked 720 replies across all three arms
without timing them. Next: rerun the smoke and correctness gates on one revision.

## 2027-01-02 — Replacement attempt 1 missed stage 1

[Attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record) on `a7e91fa6`
missed ARM64 burst CPU/reply (1.126× present) and x86-64 single-arrival p99
(1.283× present) at 64 connections. x86-64 depth passed; ARM64 depth had
no verdict because the clients saturated. These are paired host results,
not correctness claims. All 40 checkouts matched the measured revision;
the local judge exited 1 after the ARM64 power check. The prototype does
not replace the current core. Deep checks still gate replacement and paid
work. Next: compare operation counts and pilot removal of the delivery
wake cut without changing the adoption criteria.

## 2027-01-02 — ARM64 depth client headroom

The [stored depth rounds and new rule](task-core-swap-checks.md#depth-reviews-and-small-loads)
show a saturated client with two ARM64 server workers: Tokio reached 90% busy
in 97/99 rounds out of 100 at the two depths, although every server sample
met its CPU floor. The earlier one-worker x86-64 screen lost no rounds to
client saturation. Use that placement on ARM64, keeping 83/125 closed
connections per worker and the same limits. This is harness calibration,
not a scheduler change or proof. It trusts per-thread CPU accounting and
runner topology. Qualify it with three controls-only ARM64 hosts and
resample their valid rounds before any candidate screen; the paid
multi-worker handoff and contention effects remain open.

## 2027-01-02 — Import the survivor coverage for attempt 2

The [survivor inventory](checking.md#replacement-candidate-survivor-replay)
at `25ac8038` carries a merge from a newer main. Import the scanner,
regressions, and proof controls rather than changing the candidate's
production baseline. The production hunks were empty outside test
modules and test entry points. The Shuttle nap check waits for the child
to be published before it starts its ten-nap budget. The scanner and
controls are validation changes, not scheduler changes. Next: relink
the delivery checks for the immediate wake path.

## 2027-01-02 — Restore immediate delivery calls in the next base

Branch decision 0451 restores the runtime arm from the [pilot](task-core-swap-checks.md#counts-and-immediate-wake-pilot-after-attempt-1).
The worker pays the spare-work offer after releasing the queue lock, not
at the next turn. The driver still detaches the event and timer wakers
before invoking them; the same checked batch drain consumes each entry in
order, with the same panic boundary. The underlying Marks join lemma
remains checkable; the unused held-credit adapter and its control are gone.
The immediate-call model rejects a delivery that loses the call. This change does not solve the ARM64 burst
miss or authorize attempt 2. Next: qualify deadline-aware timer attendance.

## 2027-01-02 — Pilot the unfrozen attempt 2 base

The [alarm model and Linux pilot](task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base)
reject the known lost deadline and split-wait update in Loom, with the
event-waiter's original role path unchanged. Native lookout and Shuttle
timer tests passed. The model assumes a scheduled lookout, terminating
callbacks and the native condition-variable handoff; it proves no wall-clock
bound. `affected` passed 32/32 serially after Kani hit its existing timeout
in the parallel run. The Linux held probes stayed below 3 ms, but the 1 ms
sleep syscall goal failed on both architectures, and one Xeon still had the
single-arrival tail. The HTTP count improvement is a public rehearsal, not
an adoption result. Next: reduce short-alarm cost without relying on the
owner parking before the deadline, and do not freeze without the ARM64
burst repair.

## 2027-01-02 — Stop the private-bell alarm design

[Two serial-sleep traces and the cover model](task-core-swap-checks.md#private-bell-timer-handoff-review)
show that the existing event queue supplies one timed wait and one
timerfd arm per sleep. Neither trace used a timed private bell for expiry.
The model needs a committed replacement cover before either the event
worker relinquishes its alarm or the private worker wakes to another
poll. It also rejects waiting for the registrar to park before arranging
coverage. This is a finite model and a Linux attribution trace, not a
native timing bound. No scheduler code changed and no count pilot or
replacement attempt was started. Next: test early direct handoff without removing the already-covered case's HTTP saving.

## 2027-01-02 — Compare five task-cell alternatives

[Branch decisions 0452–0456](task-core-prototype.md#unsafe-code-and-its-alternatives) keep the
native task path unchanged. On Linux ARM64, `python3 perf/task-cell/count.py` gave
32 / 7 RMW for spawn-join / self-wake with typed rights and 45 / 9 for a safe atomic
box handoff. These are counts, not a timing verdict. The erased Verus cell missed the
implicit drop at last release. The four control `task_history` tests passed under
strict-provenance Miri with both borrow models; they do not prove pinning. Can a shared
pinned slot carry exclusive access and in-place cleanup all the way to last release?

## 2027-01-02 — Reject the event-waiter alarm cover trial

The unfrozen branch incorporated the out-of-lock steal buffer (`46c693e2`),
new-core audit (`ba578871`), task-cell review without its trial code (`ff6df953`)
and main at `82d49303` (`b87043e8`). `affected` passed 52/52 at `af74facc`.
The extra Loom rest-handoff control at `a368ab97` passed with the original
alarm controls; `affected` passed 33/33 there. The integrated local
`bash scripts/check.sh` passed: 2,880 workspace tests passed (five skipped),
all seven expected h2spec differences matched, 227/227 proof checks passed,
and Kani accepted the harnesses and rejected the controls. The alarm model
assumes that a scheduled handoff and committed wait can serve at their
deadline. Neither the model nor the native and Shuttle tests bound timings.

The [six-host pilot and four-way decision](task-core-swap-checks.md#event-waiter-alarm-cover-pilot)
keep the original controls and limits. Event-waiter cover kept HTTP counts
and held help below their limits but increased sleep calls and CPU on every
host versus deadline-aware attendance. Zero echo timer arms does not show
unchanged echo calls. Next: keep deadline-aware attendance as the comparison,
find a cheaper alarm handoff, and do not freeze or start replacement work on
this evidence. The Xeon tail and ARM64 burst CPU remain separate questions.

## 2027-01-02 — Prepare the attempt 2 single-arrival vote

Merged `9ff4d30d`: the [Xeon trace](single-tail.md) locates most slow time
before the waiter became runnable and reproduces the tail with present.
[Decision 0594](task-core-swap-checks.md#single-arrival-p99-votes-for-attempt-2)

[Decision 0521](task-core-swap-checks.md#single-arrival-p99-votes-for-attempt-2)
keeps 1.10 and prepares symmetric duplicates, nine votes and a twenty-host
cap without filtering CPU. Untimed plants exercise a pass, a stable-host
miss, an excluded-stratum false pass and no verdict with too few votes.
The archived resampling and Stage 2 repeat audit are not candidate tests.
They show that a loss on a non-voting stratum can remain hidden. Next:
confirm such strata separately before a fleet-wide claim, and wait for the
idle-protocol lane before measuring attempt 2. No runtime behavior changed.

## 2027-01-02 — Add the non-voter restart confirmation

[Decision 0595](task-core-swap-checks.md#restart-confirmation-for-non-voting-cpu-models)

[Decision 0522](task-core-swap-checks.md#restart-confirmation-for-non-voting-cpu-models)
compares three hosts of each excluded CPU model in the affected cell.
The planted 15% median and doubled-share losses are both rejected; a
weak or unidentified receipt cannot pass. Disagreeing controls print a
named conditional exception for the integrator and owner. The budget is
64 runner-minutes of load per model/cell, excluding overhead and scouting.
Synthetic independent restart states justify the budget only at the
reported slow shares. No candidate timing or runtime change. Next: wait
for the idle protocol and confirm the excluded models before a fleet claim.

## 2027-01-02 — Separate the cost of moving a connection from the cost of sharing work

The [placement control and two pilots](task-core-sticky.md) used the free
Prototype workflow, three Linux hosts per architecture and stable 1.101.0.
Alternating every repeat poll added a median 1,461 cycles per switch on
ARM64 in the controlled TCP replica. The first return rule stranded a
singleton behind a callback with patrols off. The corrected fixture at
`1ec7031d` passed the runtime and blocking-waker tests, with held p99 below
2 ms, but cut worker changes by 0.453/reply for only 0.65% less CPU. The
ARM64 burst still cost 1.153× present; Tokio cost 1.101×. Client saturation
left two-worker depth open. Tests and counts do not prove native service,
cache-transfer attribution or an M:N lower bound. No product or limit
change. Next question: what does remote publication cost compared with the
steal it replaces?

## 2027-01-02 — One active clock, before the pilot

The [shared wait trial](task-core-idle.md#one-active-clock-trial) starts at
`f5245e3f`. `python3 scripts/models/local_alarm_cover.py` rejected seven bad
schedules. `cargo +stable test --locked -p ritsu-core-proto --features
replacement-candidate,counters,ritsu-core-shuttle/replacement-candidate`
with `RITSU_TEST_CANDIDATE_LAYOUT=shared` and `--test-threads 1` passed the
five lookout unit tests and 113 tests across `lookout_park`, `alarm_loom`,
`runtime_shuttle`, `lookout`, `sockets`, `shutdown` and `counters`. The first
negative Loom test panicked with a live thread; it now checks the recorded
cut after joining. A combined library run counted 40,113 rather than 40,000
polls in the process-wide metrics test, which passed in isolation. Linux
Clippy and the HTTP overlay cross-check passed. None establishes native
latency or a proof of the gate handoff. Does avoiding the second signal
pay for a 1 ms standby clock? See the [pilot](task-core-swap-checks.md#one-active-clock-pilot).

## 2027-01-02 — Reject the one active clock policy

[Free Linux pilot](https://github.com/mkusaka/ritsu/actions/runs/53218698485)
on `7778ee4b`, `prototype.yml` with `replacement_pilot=alarm-screen`,
`groups=[]`, `checks=false`. The [three-host medians](task-core-swap-checks.md#one-active-clock-results)
on x64 / arm64 were 2.054 / 2.058 calls per sleep but 1.539 / 1.315 times
Tokio's CPU and 7.442 / 7.118 calls per HTTP request. No lost held wake;
worst adjusted p99 2.005 ms rounded up. The last retry still failed four
burst control rounds for late clients. The moving pair alone suffices to
reject, not to certify a replacement. `bash scripts/check.sh affected`
passed 52/52 on the measured commit. Neither it nor the bounded schedules
prove that a published lookout wait refines event attendance. Can the next
trial keep a direct timeout without a second fast clock during ordinary I/O?

## 2027-01-02 — Price the blocked-poll help promise

Imported the rejected sticky-home and one-clock records, not their product
code. The [help-cost sweep](help-cost.md#results) ran five free Linux hosts
per architecture, ten paired rounds, with the base `f5245e3f` and the
predeclared clock-only override at `9d2968cd`. One x86-64 burst host had
only two common rounds after client-lag failures; that slice is partial.
Fixed 1 ms kept held p99 near 2 ms; 3 ms already took about 6 ms, and
ARM64 burst CPU still missed both controls without regular looks. Native
timings are observations, not scheduling or kernel proofs. Next: separate
the remaining event and sharing costs before proposing another design.
No candidate frozen and no limit changed.

## 2027-01-02 — Attribute the serial sleep excess without changing the runtime

[Serial-sleep attribution](serial-sleep-cost.md#results) paired three free
hosts on each architecture and separated untraced CPU, stack samples and
syscall/role traces on `f5245e3f`. Fixed 1 ms avoids most early-alarm peer
calls; the worker usually handles its own expiry and resumes its own task.
Shortening Tokio's observed sleep reduced CPU on every host, so the later
resumption did not buy the CPU advantage. Unresolved x86-64 kernel stacks
and absent ARM64 perf samples leave the 90% code-attribution requirement
open. No repair meets the evidence threshold. The ARM64 burst question
stays with the owner; no freeze, limit change or qualification run.

## 2027-01-02 — Prepare the replacement lane for the next repaired hash

Integrate main, premise links and the fresh HTTP idle-probe regression
without importing the public switch. Rebind the six production proof cuts
to the current clock gate, offer path and rearm boundary; all reject their
original negative controls. The queue rearm proof does not establish the
later lookout enrollment or native callback service. The [attempt 2
checklist](task-core-swap-checks.md#attempt-2-execution-checklist) records
which gates can overlap, past wall times and the still-unmeasured steps.
No new candidate timing or qualification evidence.

## 2027-01-02 — A self wake can wait for Pending

The [floor pilot](sleep-floor.md) starts at `8e048a96`. The boundary model
(`python3 scripts/models/self_wait.py`) visited 25 alarm states, 12 publication
orders and 1,101 patrol phases and rejected 11 cuts. Two `self_wait` unit
tests exercise a changed or second observer and a child with no lookout.
Linux Clippy and the HTTP port cross-check passed after fixing the worker
index in the public adapter. The model assumes prompt delivery; the additional
park, `will_wake` test and transfer are not verified by the duty proof.

[Six free hosts at `4dccfc00`](sleep-floor.md#six-host-results): the bare
wait cost 6.63 / 2.24 µs on x86-64 / ARM64. Self wait cost 8.12 / 3.51 µs,
below Tokio on every host. HTTP calls and held help passed. Reject the
combination for late returns, concurrent CPU and echo regressions. All six
jobs exited 1; 48 concurrent count slopes and two echo counts were invalid,
not the timing windows. The locked `affected` check passed 52/52 on the
measured code. Can the saving survive tight deadlines and busy queues
without a tax on every poll? No change of limits or freeze.

## 2027-01-02 — Mini-Redis migration follow-up

After merging `82d49303`, the named native flood trial failed: two command
replies arrived before a queued publication. The subscription loop now
switches first poll after each completed command or publication; the
[two-frame regression](mini-redis-port.md#follow-up) passes on both arms.
The boxed rejection test also passes: it keeps the typed cause without
requiring the submitted future to be `Sync`. These are loopback and API
checks, not fairness or scheduling proofs. Sustained-load latency and the
replacement core remain unmeasured.

## 2027-01-02 — Four changes for the API freeze

The [API review](api-review.md) shows before/after callers and the source breaks.
Counts are edited calls, assignments, patterns or annotations, not diff lines
added by formatting: 9 file writes (including examples in docs), 50 HTTP
phase sites (16 production, 33 assertions or test setups, 1 README), 8 client
field assignments, and 7 explicit join-key annotations. Three source-check
anchors for HTTP and the prototype checker's internal key import also changed.
Mini-Redis has no affected sites: its writes are TCP writes, it uses neither HTTP
configuration nor HTTP errors, and it does not use `JoinSet`.

On macOS arm64 with stable Rust, targeted tests passed for `ritsu`'s `fs`,
`blocking_shared`, and `join_set`; `ritsu-core-proto`'s `groups`; and HTTP's
`age`, `client`, `close`, `duplex`, `server`, and doctests. The HTTP phase tests
passed before the field rename, and the same duplex tests hit the real-time
`a_ready_response_can_win_the_expiry_poll_but_not_a_later_turn` pending-poll
assertion in the parallel run after the rename (101). The serial duplex rerun
passed all 16 (0); no deadline or assertion changed. The TLS `https_duplex`
test passed; the changed TLS `https` and compat `new_core` and `requests` tests
compiled. `group_check` compiled, but the modeling cases were not run in the
targeted pass. The first affected check rejected the changed `join_next`
wrapper at the arena source link (30/31, exit 1). The updated link pins the
key conversion, including a control that drops the joined output; the targeted
arena replay verified 136 items and rejected the wrapper and JoinSet controls
(exit 0). The model still uses the raw arena key; this does not add a proof
of the scheduler or establish timing or full cross-platform compatibility.
The first full Checks caught three remaining arena-key annotations in
`join_set_properties` (build exit 101 on Windows, stable, Ohm and ring).
The follow-up changes only those types and the import; the property test
passes locally (0) with its original history generator and assertions.
[Full Checks](https://github.com/mkusaka/ritsu/actions/runs/53220810737)
passed on the follow-up.

## 2027-01-02 — The larger HTTP/2 connection grant does not pass its gate

A grant of 100 stream windows (`e39e8ae2`) gave the hundredth stream a full
window beside 99 unread bodies, with the proof and a driver test. The [paired
upload gate](http2-window-sharing.md#the-larger-grant-is-dropped) on hosted x86-64 and ARM64,
two runs (53217068380, 53217513254), missed under the fixed rule: x86-64 p99 at
100 streams, median ratio 0.897 and then 1.064, limit 1.05. No slowdown is shown.
The tree keeps 1 MiB.
Counted charges show 52 such connections fill the [server
budget](http2-window-sharing.md#when-the-server-budget-is-full); about 111 to
143 can do so at 1 MiB. The grant was later dropped.

## 2027-01-02 — The oldest unread upload gives way to a waiting sibling

The [larger grant is dropped](http2-window-sharing.md#the-larger-grant-is-dropped):
52 instead of 111 connections would fill the server budget. Within 1 MiB, a
[new rule](http2-window-sharing.md#what-ends-a-stall) cancels the oldest stream
that has not been read for `body_timeout` once the connection's credit is all
unread and another stream waits. The choice and the credit sum are proved on the
running code, with six wrong edits refused; the scenarios are unit tests. Held
streams can still fill the server budget: a [known
limit](http2-api.md#held-streams-can-fill-the-servers-budget).

## 2027-01-02 — One-server integration trial

The [proposal](one-server.md) keeps the typed H1 server as control. On
stable 1.101.0, macOS arm64, `cargo test --locked -p ritsu-compat --features
hyper --test requests` passed 11 cases, including a 96 KiB record sent only
after its predecessor was echoed, final trailers over both versions, two
TLS handlers draining together, and a one-request retirement cut. The
`ritsu-http` configured-header, request-body, idle-memory and KV soak tests
passed with `unstable-h2`. All 16 demo service tests passed on the opt-in
server, including an upgraded TLS chat that exchanges messages and drains. The [curl check](../scripts/one-server.py) passed all three HTTP
examples and TLS paste round trips with H2, H1 and no ALPN. The h2spec gate
matched its seven predefined differences (139/146 accepted, no skips), and
its existing wrong-protocol and live-stream controls passed through the
public feature as well as the replay tests.

Trial misses: the first count-cut change kept a frame borrow live across a
wire update; move the last frame use before that update. The first interactive
client failed Hyper's H2 `Unpin` bound; pin the test body. One perf closure
inferred only the TLS transport; give each arm a closure for the same generic
handler. The TLS chat fixture initially passed the signal name without its
required dash. The erased transport would need a second splitter; keep the typed
transport instead. No limits or conformance expectations were relaxed.

These checks trust the OS, scheduler and protocol dependencies, and are not
end-to-end proofs or performance results. Next: decide the receive-window
policy, strengthen the H2 child-cleanup boundary, and repeat the adoption
screen on the replacement core before stabilizing the entry point.

## 2027-01-02 — Accept the four API freeze changes

The owner accepted [all four changes](api-review.md#accepted-for-the-10-freeze-2027-01-02).
After merging the one-listener server and receive-window rule, three new
call sites use `Phase::Body`; the shared TLS fixture now takes its error
from the exported facade. On stable macOS arm64, `cargo +stable test --locked
-p ritsu-compat --features hyper --test requests -- --test-threads=1` passed
11 cases and `cargo +stable test --locked -p ritsu-http-proto --features
unstable-h2 --lib h2::streams` passed 38 cases. These are tests of the merged
code, not new scheduling proofs or timing results. Stabilizing the opt-in
listener remains a separate decision.

## 2027-01-02 — One listener: handlers, header limits and replays

The unstable listener reports unfinished handlers by connection and stream, applies configured head limits to HTTP/2 and has a [compiled TLS example](serve-both.md). Tests through the public entry cover the grace cut, a vanished peer, a panicking handler and a handler that blocks its poll, on both versions. Seven flood and field-budget fixtures run on a test transport and five peer replays on loopback, each beside a healthy loopback neighbour that must answer 32 of 32 requests with p99 at most 500 ms. These are tests on one shared host, not proofs or timings. A replay first sent its SETTINGS acknowledgement before reading the server's SETTINGS and was refused as it should be; it now waits for them. An empty-DATA burst sized for the model's single instant did not trip the allowance in real time and is sent twice. The trailer refusal first sat inside the delivery arm that a proof reads, and merging the window rule left duplicate decision rows; both were corrected. The first handler book kept its entry in the future of each connection and failed the Linux count limits by about 290 bytes a connection. The entry now lives beside that future and the HTTP/1.1 registration inside the boxed handler; locally (macOS, `perf/baseline`, `counts http`) that is 48 to 57 bytes above main. A copy of the peer address in that handler future then cost 16 bytes a request, over the limit; it is read from the exchange now. The first full run also refused an unnamed table type in a test under Clippy, which the local affected check does not run over tests.

Observed on an Apple M1 Max, macOS arm64, stable 1.101.0, debug build: p99 of the healthy neighbour between 0.4 and 44 ms. Commands: `cargo test --locked -p ritsu-compat --features hyper --test requests` (17 passed) and `--test h2_driver public_entry -- --nocapture`. Not replayed against the public entry: the queued-control flood, the tiny-frame stream and the control-queue case. Open: the [adoption gate](http2-design.md#is-it-worth-maintaining).

## 2027-01-02 — Integrate the API freeze with listener supervision and core findings

The merge keeps the typed HTTP timeout and the new handler identity exports.
The [listener guide](serve-both.md) explains body and application timeouts,
and the listener test distinguishes the body deadline from a later read on
that failed body. `cargo +stable test --locked -p ritsu-compat --features
hyper --test requests -- --test-threads=1` passed all 18 tests on macOS arm64.
This exercises the public facade and trusts the scheduler and loopback; it is
not a proof or a timing comparison. The moving-core [diagnostics](task-core-swap-checks.md)
land as documentation, not a core replacement.

## 2027-01-02 — Separate self wait from the clock and the offer

[Five-host rules](sleep-parts.md) after merging `706f4478`. The extended
`python3 scripts/models/self_wait.py` checks 24 offer orders and 2,202
patrol phases; it assumes bounded progress, not arbitrary scheduler delay.
Two new controls failed against the old rule and passed with the repair.
The blocking-waker suite then caught the lookout delivering an outside
alarm when a worker was available. Request a worker for an outside minimum
before recording independent cover. Can one timerfd arm restore the tail
without forfeiting the serial CPU saving?

## 2027-01-02 — Protocol cancellation cuts

The [inventory](protocol-cancellation.md) separates the public drop contracts
from evidence. HTTP/1.1 `finish` previously reported success after a fixed
write debited four bytes, sent two and was cancelled. The regression failed
with `Ok(())` on the old code and passes with `InvalidState`; automatic finish
uses the same gate. The wire stays truncated and cannot be returned to service.

The executable checks compose the production body cursor with the idle return
gate, two independent pool grant ledgers with their wake requests, and the
WebSocket output offer with its commit. The verifier refuses early body End,
retained tickets, lost origin returns, a skipped finish gate, replay of the
WebSocket prefix and lost output commits. `cargo +stable test --locked` on
macOS passed `-p ritsu-http --test client_cuts` (5), `--test server_cuts` (3),
`--test server` (40, one ignored), `-p ritsu-ws --features test-clock --test
write_order` (2), and `-p ritsu-tls --test cancellation` (9).

Trial misses: alternating the script's write attempts let the client's timed
fallback complete the write in the same poll as the one-shot look; the
fixture now suspends before each actual I/O call. A ghost value in the
no-refund control needed an explicit type so the verifier would reject the
postcondition, not type checking. The first WebSocket projection needed
variant tests on the nested result and extensional equality for an empty
slice. Importing the whole client module into the reusable framing proof
also broke type checking in the HTTP/3 proof that nests it; the refill
composition now has its own root and imports framing in the other direction.
The only runtime change is the HTTP finish gate.

Tests cover generated Drop on named traces; Verus checks decisions at cuts.
Neither proves native timer removal, destructor execution in arbitrary
histories, foreign stream effects or unbounded wake delivery. Next: link
actual wake registrations across cancellation and unlock, and extend replays
from successful scripted fixtures to the remaining handoff and failure waits.

## 2027-01-02 — Consolidate performance diagnostics

The [performance guide](performance-guide.md) links the diagnostic order,
tool limits, rejected trials and open questions to their reports. Reproduce
its local link validation with `python3 scripts/decisions.py`; external
trial links pin GitHub commits and the measurements still depend on their
original hosts, harnesses and validity checks. No new timing or proof claim.
The residual ARM64 burst cost and the Xeon wake mechanism remain open.

## 2027-01-02 — Profile capture and assertion trial

The [profile entry point](prof-assert.md) builds a named operation or another
Cargo binary with symbols, stores the viewer file and refuses a ranking above
the unattributed-sample limit. An eight-test corpus exercises planted and
harmless conditions, hard and advisory levels, and matched differences.
Reproduce with `python3 scripts/test-prof-assert.py -v`. On stable 1.101.0,
macOS ARM64, the fast capture showed both probe threads in 2.09 s; the
scheduler capture also showed both but took 28.31 s. The first Linux fixture
misparsed deleted mappings, and standalone Mac System Trace missed a probe
thread. These are parser tests and native diagnostics, not performance proofs
or a calibrated Ritsu threshold. The [native screen](prof-assert.md#evidence-and-tuning)
needs three valid hosts before any sampled-share margin can be recommended.

The first x86-64 host could sample CPU-clock but not cycles; the named
spawn ranking refused 700 of 3,368 bad samples. A 1% planted CPU-work dose
added 70,002 Callgrind instructions with 89 syscalls in both arms. Standalone
ARM64 CPU-clock did not open on the first hosted run, but the native error
was not retained. The follow-up logs separate probes and screens four unwind
settings without changing the 5% limit. The existing Ubicloud pilot runs
separately; the runner guard rejected using its runner on a push.
The Mac scheduler mode remains available as a slow diagnostic, not a gate.

## 2027-01-02 — Keep the serial sleep direction, reject the timerfd combination

The [five-host pilot](sleep-parts.md#ten-host-results) at `35311290` and
`a7f9cd76` found 8.41 / 3.52 µs serial CPU and 23.4 / 10.6 µs p99 lateness
with one timerfd arm. No loss in 60,000 held observations across both clocks.
All 300 warmed syscall windows completed. Nine x86 traced echo windows were
short even after the one allowed retry; their comparisons remain open.
Burst and concurrent misses rule out adoption. Reproduce the duplicate and
profile reductions with `python3 perf/sleep_parts_report.py results`.

`python3 scripts/models/self_wait.py` models two-worker publication and
clock cuts, not kernel or lock progress. The shared candidate passed 245
native tests including two previously failing controls. These and the duty
source checks are not a refinement proof of self wait. After merging
`d792c9bf`, the next question is whether detached cancellation alone saves
CPU under the original protocol without disturbing echo or foreign timers.

## 2027-01-02 — Refuse writes after interrupted HTTP output

A scripted HEAD response wrote two head bytes before `start` was dropped.
A subsequent body write incorrectly succeeded: HEAD selected the discard
path before consulting the broken transport. The new regression returned
`Other` from its unexpected-success branch on the old code (exit 101).
Checking the transport before any response body action returns `InvalidState`
instead, without sending more. Stable macOS `cargo test --locked -p ritsu-http
--test server_cuts` passed four cases, and `--test server` passed 40 with one
ignored. These are output cut tests, not a new proof of scheduling or Drop.

The follow-up replaces the separate write and finish checks with one framing
accessor, also used by buffered responses. The same test commands passed
again, with the fixed-write case now checking both explicit and automatic
finish. The initial source projection could not distinguish the public and
core `write` signatures; it now anchors the core method. The linked server
check verified 52 items and refused both removal of the gate and bypassing
it at finish. The streamed and buffered call sites are source checks, not
proofs of their I/O. Native transport effects and arbitrary cancellation
histories remain outside this evidence.

The [first full branch run](https://github.com/mkusaka/ritsu/actions/runs/53272231088)
confirmed the hosted Creusot install-prefix failure. The merge uses the
upstream `hosted` input and its separate Creusot cache instead of the branch's
own runner override.

## 2027-01-02 — External static cost screen

The [trial](static-cost-checks.md) decoded release controls for x86-64 and
ARM64 in ELF and Mach-O, then screened ten functions of the real moving-core
runtime integration artifact for both Linux targets. The tool found
`Part::look` calling an outlined ARM64 helper; static sites are not executed
counts. Both artifacts returned unknown for some rules, and stack metadata
was available only in separate ELF controls. The two isolated stdio variants
passed the byte-for-byte integration test; one removed a dynamic call and
shrunk text, while generic output callbacks grew it by 6,400 bytes. The
source scan lost its false alarms by narrowing to patterns with no real hits.
These are artifact observations and targeted tests through the native stdio
facade, not runtime performance or safety proofs; compiler metadata and the
decoder are trusted. Next: tie a small linked witness to a counted hot-path
workload before proposing a CI policy.

## 2027-01-02 — Small public conveniences

The [candidate inventory](feature-candidates.md) is separate from the 1.0
conditions. The timed lookup and demo summary use `Response::json_bytes`;
the relay and WebSocket client use `into_tcp_split`. The latter delegates to
`into_split` with the TCP splitter. Strict Clippy rejected the first tuple
signature (`type_complexity`, exit 101); private half aliases keep the same
public types without suppressing the lint. No repository polling caller
needs to distinguish an empty monitor from a closed one. A checked rate
constructor is deferred: the demo needs its refill period independently for
eviction. Its CLI test first reproduced acceptance of an unrepresentable rate
(exit 101), then passed with early validation. The first test invocation
omitted `service` (101); targeting the demo binary with that feature selected
zero tests, so the regression ran in the library target.

On stable 1.101.0, macOS arm64, use `cargo +stable test --locked` with
`-p ritsu-http --test server json_bytes_keeps_status_and_encoded_body`,
`-p ritsu-ws --test loopback tcp_split_sends_and_receives`, and
`-p ritsu-demo --features service --lib rate_needs_a_representable_refill_period`.
All three passed, as did the HTTP and WebSocket doctests and the demo
`--features service --test service service_trial` loopback test. These are
tests, not proof or performance results. They trust the existing header
builder, stream split and local socket implementation. Revisit the deferred
helpers if another example can use them without changing its policy.

## 2027-01-02 — Separate release decisions from rehearsal work

Checked the release ledger against `706f4478`, its Checks and macOS runs,
and the January 2 scheduled deep, fuzzing and TLS duplex results. The
[release checklist](one-zero.md) distinguishes those passes from the open
replacement, stabilization and soak gates. The earlier WebSocket fragment
miss is not erased by the repaired candidate's pass.

The stable suite now checks the six extracted libraries from a standalone
consumer with no private test packages. This checks normalized manifests,
not registry permissions or installation without patches. The Rust 1.95
Linux check uses the repository lock and has a five-minute CI budget; fresh
resolution and a support policy are still open. The release-link test checks
rewriting, retagging and check-only refusal on a fixture, not live tag URLs.
The first selector test run failed on the old counts-runner assertion (1);
the assertion now covers both audit and explicit GitHub-hosted dispatch.
The locked affected check passed (31/31 verifier roots and commands, 30 reader
snippets, 23 example targets and the six-crate dry run; exit 0). The first
[hosted full run](https://github.com/mkusaka/ritsu/actions/runs/53258809827)
restored a Creusot build from a runner with a different install prefix. Why3
could not find its own data (exit 2). Separate hosted and self-hosted cache
keys; keep the proof and its time limits unchanged.

## 2027-01-02 — Profile follow-up after the small conveniences

The [native round](prof-assert.md#follow-up-results) did not qualify a
Linux spawn unwind method or a sampled rule. The larger DWARF dump reduced
the bad fraction from 23.68% to 22.54%, still over 5%. Frame pointers with
shipped std missed, and LBR could not open. Two hosts recorded task-clock
instead of the requested cycles; the third cycle profile missed quality.
On hosted ARM64, counting worked while CPU-clock sampling did not. The
Ubicloud pilot reported timing only. These observations do not qualify any
sampled threshold; keep the exact counts and leave the profiler screen manual.

The next profile trial separates the sampled address from its caller chain.
The corpus covers a resolvable leaf whose broken callers still make a futex
claim inconclusive. Linux self captures now omit the call graph by default.
Reproduce the policy tests with `python3 scripts/test-prof-assert.py -v`;
three-host repeatability and paired runtime rankings remain native measurements,
not properties established by those tests.

## 2027-01-02 — Require live alarm coverage; keep the combined build out

At `0fe551e5` the audit regression and a new Loom schedule failed (101).
At `5b101231` the blocked-callback test, coverage race, 33-key gated prefix
and tied cancellation all passed. The timer module verified 55 obligations;
these do not prove OS progress or driver refinement. The [two free pilots](sleep-gate.md#reproduction-and-disposition)
at `063c0681` did not reproduce the same three burst crossings on new hosts,
but missed replacement limits. Grouping lost CPU on all ten hosts. Pinning
saved ARM CPU and lost p99. Static ARM sites were identifiable, dynamic
sampling failed. The next question is how to reduce peer attendance without
leaving a foreign alarm or a forwarded wake behind a blocked callback.

[Initial full Checks](https://github.com/mkusaka/ritsu/actions/runs/53279590781)
failed on stale similarity entries (1) and a renamed client write deadline
(101). `50f406a4` checks the current write phase and I/O kinds; both hostile
stream tests passed separately. These were integration failures, not pilot
retries.

## 2027-01-02 — The fixture replay of floods failed three times in CI

Refused streams, PING and SETTINGS failed at one assertion, each naming only its case: faults of the test, not of the server or a task core. The fixture held the SETTINGS acknowledgement ahead of time, and the first turn of a connection reads before it writes. An acknowledgement of unsent SETTINGS is a protocol error, which is what the server then reported, for whichever case ran when the start gate won that race. The refused case had a second fault: one stream more than the allowance, which the refill undoes when reading takes 16 ms. The fixture now gives no input before the server has written. Sending four bursts passed on the real clock in the trial below; the integrated fixture instead keeps its original bursts and uses a stopped replay clock. No limit changed.

With eight to twelve copies in parallel on one Apple M1 Max, on sources with the moving core, the old test failed 66 of 4,800 runs: 47 named a protocol error, 42 of them in the ping case, 16 waited without an end in the refused case, and 3 logs named neither. The repaired one passed 12,000 of 12,000. A start gate opened early fails the old fixture at once.

The server's GOAWAY was not involved, since the test reads the server's events. After a connection error the server closes its write side and discards input until the peer's end or `drain_timeout`, so a peer that still sends does not reset the connection under the GOAWAY within that time. The GOAWAY gets one write attempt: a socket that takes none or part of it gets no more.

## 2027-01-02 — Floods from real sockets, the open-head limit

The three replays the entry above left out, and the floods whose fixture transport took every byte at once, now run from real sockets against `serve_requests` beside a healthy neighbour: PING, SETTINGS, reset, empty DATA, refused streams, 12,288 unknown frames, and two ways to the control queue. The queue fills only behind a peer that reads nothing: the kernel buffers are small, a 1 MiB reply blocks, and rounds that stay within every allowance end the connection once more than 128 replies wait, after two rounds of 72 or six of 24. All end with ENHANCE_YOUR_CALM; 32 of 32 probes stayed under 500 ms, for the two queue cases also 32 after each round, while replies waited. Command: `cargo +stable test -p ritsu-compat --features hyper --test h2_driver floods_from_real` (one shared Apple M1 Max; a test, not a timing).

The open request heads of one HTTP/2 connection stop at 1 MiB (decision 0479). The existing replay of 100 held replies used 100 heads of 64 KiB, which no longer fit, and ended with ENHANCE_YOUR_CALM after 64 refusals: it now uses heads of 10 KiB.

The header-limit test that had failed once, with its message lost, passed 300 runs of 300 on `35cc82c8` (debug build, Apple M1 Max). With the `peer.ready()` before its HTTP/1.1 sends taken out again it failed 9 of 300 with `hyper::Error(Canceled, "connection was not ready")`: a fault of the test, since repaired.


h2spec then failed twice in CI the same way, on 6.1/2 and on 5.1/5 against `serve_requests`: WINDOW_UPDATE where it expects a reset. The case sends its bad frame in its own write, and the five-byte reply had retired the stream before it arrived. The gate accepts that only beside a replay with zero stream credit that requires RST_STREAM, as for 6.3/2, now for 5.1/5, 5.1/6, 6.1/2 and 6.3/2. The seven standing differences are all of Ritsu's own driver, none of Hyper, and stay as decided in 0216.

## 2027-01-02 — Move untimed CI away from the hosted queue

The [baseline job and step durations](ci.md#hosted-minutes-moved-in-january-2027)
price the shift at about 519 gross hosted job minutes across the sampled runs,
not net slot use or elapsed savings. Protocol screens still need four layouts
per host: a single executable pair per architecture would remove that control.
The producer builds all four per host and the consumer checks their SHA-256
hashes before using them, trusting the build runners and the run's artifact store.
The local archive fixture used stand-ins for the compiler and verified three
bundles, including refusal after a binary changed. The first `affected` run
passed the source and package checks but stopped at missing local Verus;
`bash scripts/bootstrap.sh` followed by `python3 scripts/run-proofs.py --changed ''`
passed all 23 selected checks. This changes CI scheduling and evidence, not a
proof or a runtime performance claim. Next: compare real transfer time and
runner waits with the old build time.

## 2027-01-02 — Separate ARM64 pilots from qualification

The owner allowed paid ARM64 hosts to look for effects without opening a
qualification path. [Pilot rules](ci.md#arm64-timing-pilots) bound each
manual run and require the actual runner environment beside the samples.
The local guard test refuses missing and self-hosted provenance for a
qualifying verdict. That is a workflow test, not a measurement. The short
calibration repeats the same executable and reports its observed spread;
no prior run is reclassified or used to relax a limit.

## 2027-01-02 — Mini-Redis expiration is independent of purge order

The relocated [native Mini-Redis check](https://github.com/mkusaka/ritsu/actions/runs/53267679884)
returned the old value at its expiry deadline. The deterministic regression
creates a database without a purger and repeats the exact deadline with a
scoped clock. Before the fix it returned the value and exited 101. Lookup now
checks the deadline, leaving reclamation to the background task. The existing
loopback assertion is unchanged. This is a test of the example, not a proof of
purge progress or a change to Ritsu's scheduling rule.

## 2027-01-02 — Move the landing gate off the shared Mac

The shared local-check lock delayed working-branch pushes even after the
scope of the local verification was reduced. The [new rule](ci.md#before-pushing-and-landing)
keeps targeted checks before push and full Checks on the exact candidate
revision before landing; it removes no CI suite or proof. The calibration's
[paid and hosted repeats](ci.md#arm64-timing-pilots) showed that a diagnostic
pilot is useful without treating its greater timing spread as a regression.
[Full Checks at the runner and expiration fixes](https://github.com/mkusaka/ritsu/actions/runs/53275352406)
passed on `4e0be794` before the documentation and landing-policy update.

The next [full run](https://github.com/mkusaka/ritsu/actions/runs/53279197853)
failed the public h2spec gate: case 5.1/6 saw the completed reply instead of a
stream reset (138 of 146 passed instead of 139). The test now always checks
that case against a still-live stream on both entries and requires the exact
reset. It accepts the known completed-reply observation only in the external
case, which cannot force the live state. The seven baseline exceptions and all
other gate results remain unchanged; there is no production change.

The [next full run](https://github.com/mkusaka/ritsu/actions/runs/53280843684)
failed earlier, at the public listener's fixed-time `FloodPing` replay (stable
exit 100; Ohm passed). Use the [existing stopped-clock repair](https://github.com/mkusaka/ritsu/commit/5d320a8862eefc27c912b5ec9df9cd4c80eed9578d2861442eeb45cb6aca103b):
propagate the test clock to the spawned connection and assert its identity
before releasing the fixture. This preserves the fixture counts, the expected
protocol error and the separate real-time neighbour and watchdog checks.

## 2027-01-02 — Rust 1.95 floor

Run [53270926783](https://github.com/mkusaka/ritsu/actions/runs/53270926783)
kept the source and lockfile fixed for the 1.95.0–1.101.0 comparison, then
compared two independent source changes on 1.101.0. Both Linux jobs completed.
The [report](rust-version.md#results) gives paired instructions, separate
allocations, stripped sizes and the identical-binary control. These counts
are not latency or proofs. Neither source change qualified. On macOS ARM64,
Rust 1.95.0 checked `ritsu` and `ritsu-compat` with all features and passed
one HTTP authority/target test; that was not a fresh dependency resolution.
The 1.95 policy is accepted. Keep the locked Linux library job and the
standalone package checks from the release rehearsal.

The [first full check of the merged branch](https://github.com/mkusaka/ritsu/actions/runs/53279041777)
failed the public HTTP/2 `FloodSettings` replay (nextest exit 100) after
32/32 healthy replies. The fixture could release its prebuilt SETTINGS ACK
before the server committed its own initial write. Gate reads on that write
as well as the healthy peer, and print any unexpected terminal event. The
first gate implementation repolled a completed future; a direct fixture test
caught that (exit 101). After ordering the two gates, both the direct test and
public replay passed on macOS (exit 0). This is transport-test sequencing,
not a change to flood limits, timing limits or the protocol implementation.

## 2027-01-02 — Test lint rules against historical defects

The [defect lint screen](defect-lints.md) counts 50 historical obligations,
compares archived parent/fix sources without running broken network paths,
and retains two conventions with a five-fault compile-only corpus. The
stable compiler comparisons found none of the target sites. The source gate
passed locally and ran in 0.45–0.56 s on macOS ARM64; Linux and macOS x86-64
are separate full Checks jobs. The model shelf regression failed at its lock
assertion before repair (101), then passed (0). The historical alarm predicate
and idle-probe controls failed their Loom and Shuttle assertions (101) and
the fixed controls passed (0). Those are bounded models, not native delivery
or memory proofs. The first affected run stopped at the shelf proof-gap
inventory (1): the new `prepare()` callback name collided with a shared
step. The inventory now tracks `poll_take` as the same unproved transition.
The next affected run passed the source gate but stopped for missing
Verus (1); the repository bootstrap provisioned Verus and Kani in the
checkout (0). When the static-cost branch became available, the defect
check switched to the same pinned Tree-sitter frontend. It kept the archive
signals, added a sixth planted fault for a shadowed guard, refused an
unparsed Rust candidate, and ran in 0.60 s locally. The scanner still does
not infer a scheduler role or a transport receipt.
Next: check the exact branch in full Checks and find a type-level boundary
for callbacks and in-flight I/O rather than expanding the lexical rules.

## 2027-01-02 — Callback recall and the cancelled HTTP output cuts

The [recall trial](defect-lints-recall.md) installed Dylint's pinned nightly
locally. Both published controls and both historical package comparisons
ran (0); the stock lints missed the target callback sites. A scratch
interprocedural MIR probe found 5 of 10 archived defects, not the required
8. The role rounds added no historical hits, and none of 86 distinct
current-tree candidates was confirmed actionable from its witness. A failed
archive build and unknown receiver/role boundaries did not count. The probe
is not a gate and the eight conditional cancellation/permit cases were not
started. No reverted network implementation was run.

The optional HTTP/1 preflight catches the cancelled finish and cut HEAD
paths on their actual source parents. The standalone receipt behavior test
passed (0), and forging or reusing its receipt failed to compile (1). This
checks Rust visibility and borrowing, not real transport completion or
runtime performance. The original Checks passed both Linux lint jobs but
ARM64 macOS failed during dependency setup: the runner's Python 3.15 had
no wheel for the pinned parser. The follow-up pins Python 3.13 for quick
and the platform matrix; it does not relax the file checks or timing bar.
The pinned packages resolved as CPython 3.13 wheels for both macOS and both
Linux architectures (0); this checked availability, not hosted execution.
Next: retain the narrow audit and decide whether to make the
transport/framing pair produce a typed receipt in a separate change.

## 2027-01-02 — Finding guard replays

The [inventory](finding-guards.md) maps the 50 historical obligations and
performance mechanisms to their checks and records 48 raw lint screens.
On stable 1.101.0, the scoped Clippy arithmetic rule reported both restored
operations and no fixed-scope report. The wide 314-report trial and the
first function-level WebSocket scope were too broad. The existing WebSocket
maximum-buffer test still passes. The Tree-sitter empty-read pilot found the
historical file cut but confirmed no action in five of 17 present reports;
the pilot is not an enforcement rule.

`cargo +stable test --locked -p ritsu --test native_sync
without_waking_an_overtaken_peer` passed both fixed cuts (0) and rejected
both restored forwarding cuts (101), after correcting an obsolete ticket
lookup in the first replay (compile failure, 101). The harmless next-seat
release still wakes its observer exactly once. Strict Clippy on that test and
both linted libraries passed (0), as did the unsafe inventory (31 unchanged
sites; 0). The wake counts trust the fixture, not native scheduling or actual
syscalls. Next: measure a real worker or timer boundary only when its event
can be separated from setup, normal handoff and unrelated scheduling.

The restored arithmetic operations also fail at `deny` (101 each), and the
two fixed wake tests pass in an optimized test build (0).

## 2027-01-02 — Keep the listener's budget replay on the test clock

[Full Checks](https://github.com/mkusaka/ritsu/actions/runs/53279144418/job/164997863187)
failed the fixed-input listener replay on stable (suite exit 100); the Ohm
suite passed. A clock-identity assertion reproduced the missing scope on
stable macOS (101): the test installed a stopped clock at the listener, but
spawned connections still read wall time. Under `test-clock`, capture that
clock at the accept loop and re-enter it for connection polls. With the fix,
`cargo +stable test --locked -p ritsu-compat --all-features --test h2_driver
native::network::public_entry_refuses_existing_budget_fixtures_beside_a_healthy_peer
-- --exact` passed (0). The model inputs, protocol limits, expected disposition,
healthy loopback replies and real-time watchdog are unchanged. This is a
fixture repair, not a change to supported production clocks or a proof of
wall-clock timing.

The [first finding-guard Checks](https://github.com/mkusaka/ritsu/actions/runs/53281311792/job/165004714801)
failed the same replay at `FloodSettings` (stable suite exit 100), after
passing the wake assertions. Integrate the stopped-clock repair before
redispatching; do not loosen the expected protocol result.

The follow-up CI exposed a separate scheduling dependency: the second
[branch received `Protocol`](https://github.com/mkusaka/ritsu/actions/runs/53281282509/job/165004650584)
before the budget refusal. The fixture supplied its buffered acknowledgment
before any server SETTINGS had been accepted. A transport-only test refused
that ordering (101) and passed after deferring the acknowledgment until the
initial server output is complete and flushed (0); a partial output cut
still withholds it. Both public listener replay tests passed (0). A
[library-proofs job](https://github.com/mkusaka/ritsu/actions/runs/53281139853/job/165004199587)
also caught the old textual seat-boundary check (1). The updated cuts pin
both seat retirement and submission of the boxed connection; the targeted
HTTP server link verified 51 items and rejected ten wrong edits (0). No
protocol budget, wall-clock responsiveness limit or theorem was changed.

## 2027-01-02 — Evening integration candidate

Combined the replay repairs without changing protocol limits: the input waits
for the initial SETTINGS write, and the fixed model bursts keep their stopped
clock. The integrated native H2 driver network tests passed (4, exit 0), as
did the model shelf observer test, formatting, decision validation and the
source defect checks (exit 0). The 45 CI selector tests passed (exit 0);
plain actionlint rejected four already-present `concurrency.queue` keys,
and reported no other diagnostics when that unsupported key was excluded.
These are tests and source checks, not protocol or scheduling proofs.

The Rust 1.95 change retains the existing locked Linux job and no experimental
production code. The ARM64 compiler attribution is an instruction count on
the specified hosted setup; it does not establish a measured latency change.
The [first full Checks dispatch](https://github.com/mkusaka/ritsu/actions/runs/53283068085)
passed stable and Ohm but rejected the stale connection-seat source cut in
`library-proofs`. The follow-up pins retirement and boxed submission
separately. The targeted HTTP server link verified 52 items with zero errors
and rejected 11 wrong edits (exit 0). All four native H2 driver network tests
passed again (exit 0), including the replacement test that withholds the ACK
through a partial SETTINGS write. Full Checks on the repaired candidate decide
whether it can land; ARM64 timing pilots are outside that qualification.

## 2027-01-01 — Link the first three candidate premises

The [ranked inventory](observation-assumptions.md#priority-for-linking) now
points to three executable projections: the unwatched candidate's queue and
lookout choices, stock CAS predecessor/refund and parked-seat selection, and
timer store selection through waiter routing and the alarm recheck. Run
`python3 scripts/premise-links.py`: Verus checks 60, 32 and 33 items. Its 26
controls include a false empty observation, a foreign seat, stale CAS input,
and the historical global-hint suppression of an earlier store deadline. The
packed word suite also refuses the carry into the stopped bit.

No production text or dependency input changed from `d54ad17b`. On stable
Rust 1.101.0, compare that revision and the proof branch in the same source
and Cargo target paths, with `cargo +stable rustc --locked --release --target
"$target" -p ritsu-core-proto --lib --features "$features" -- --emit=asm
-Ccodegen-units=1`. All four emitted assembly files compare byte-for-byte
with `cmp`. Counting lines beginning with a tab and instruction mnemonic:

| Target | `replacement-candidate` | With `counters` |
| --- | ---: | ---: |
| `aarch64-apple-darwin` | 71,033 → 71,033 | 73,942 → 73,942 |
| `x86_64-unknown-linux-gnu` | 78,885 → 78,885 | 81,596 → 81,596 |

The Linux result is cross-emitted assembly, not a native run or a timing.
The proof adapters still rely on the actual lock and atomic semantics, lawful
role and allocation association, observation freshness, and native service.
No `watched` theorem gives the adaptive candidate a live helper. Next:
connect TLS record and turn observations, without treating foreign results,
implicit destruction, or a wake request as verified delivery.

## 2027-01-01 — Confirmed work without a thief

The universal bound in eligible looks fails. In the worker-owned arm, a
pinned helper can return from each turn and immediately take its next pinned
poll. Both workers remain awake, so the lookout repeatedly confirms and
offers the lone movable task behind the blocked turn but cannot call a
sleeper. Busy and post-nap patrol are both disabled in that arm. The clock
advances and the locks are available; neither fact makes the helper search.
In the shared arm, the sleep gate stays mixed until the rung helper resumes
and leaves it. Weak fairness allows any finite delay there and therefore any
finite number of further confirmations before a steal attempt.

Reproduce the owned case with `cargo +stable test --locked -p
ritsu-core-proto --features replacement-candidate,counters --test counters
owned_lookout_repeatedly_offers_a_lone_task_without_a_thief -- --exact`.
The test waits for 16 confirmed finds and helper progress, not for a fixed
sleep. It then ends the pinned work; the helper takes the child before the
owner is released. This is a native counterexample to treating a confirmed
look as service, not a Verus proof. The fixed-turn observation lemma and
bounded search keep their narrower claims. No scheduler design changed.
The next question is which candidate service rule guarantees that an offer
reaches a steal attempt, and what bounds that service in eligible looks.

## 2027-01-01 — A shared busy patrol can stop before the blocked owner

Only the shared queue is a replacement candidate. The owned test above
records why worker-owned queues cannot qualify before their help path is
repaired. In the shared layout the scheduler's delay before running a rung
thread belongs in `S`; a count of lookout confirmations cannot bound it.

The shared busy path does not give each continuously turning helper a
bound to reaching a particular blocked peer. With workers ordered 0, 1,
2, worker 1's scan begins at worker 2. Whenever that turn changed, the
busy scan stops there without reading worker 0. The shared lookout does
not offer the child in this all-awake state. This refutes the per-helper
coverage claim, not the two-look lemma for a helper that actually reaches
worker 0, and does not establish starvation when another helper can serve it.

Run `cargo +stable test --locked -p ritsu-core-proto --features
replacement-candidate,counters --test counters
shared_busy_patrol_can_skip_the_blocked_owner -- --exact`. The native test
uses three real worker threads and the running lookout. It steps worker 2
one turn at a time between 16 due patrols by worker 1 and checks one peer
read per patrol, with the child still queued. Holding worker 2's turn
fixed then lets worker 1 reach the owner and steal while that owner remains
blocked. This is a controlled schedule, not a timing bound or a temporal
proof. The open question is a collective service bound that accounts for
which helper can reach a particular owner.

## 2027-01-01 — Parked help waits for the lookout's callback

The three-worker test does not falsify collective busy help: worker 2
is the nearer predecessor, and the test deliberately keeps it from taking
its own due looks. For `d` fixed visible intermediate rows, a responsible
helper needs at most `d + 2` due looks: each intervening row can cut a scan
short once, and two visits to the awake owner suffice. A count of cyclic
distance cannot rank arbitrary handoffs, because a nearer helper can block
again. A stable zero is an ordinary row, not evidence that a peer was already
observed. Retirement follows stopping and does not patrol; the scheduler does
not clear every retired worker's turn counter to zero.

The parked case lacks a wall-time bound under returning helper turns and
wake-to-resume scheduling bounds alone. In the shared candidate, an
all-awake sample can deliver a timer by invoking a foreign waker on the
lookout. The new test holds that callback runnable, parks the only helper,
and queues a lone child on the other worker without ending its turn. It
observes at least 200 ms with no new lookout sample, helper call or steal,
and execution inside the callback. With `c = 32` and `T = S = 1 ms`, the
old expression gives 68 ms if `S` means only resume latency; no helper turn
or owed resume occurs in the measured window. The small search instead
charges the whole nap to `S`. Once the callback returns, the lookout calls
the helper and steals are possible again. This does not refute a bound that
also budgets the lookout's time in callbacks, nor the conditional count of
looks once they occur.

Reproduce with `cargo +stable test --locked -p ritsu-core-proto --features
replacement-candidate,counters --test counters
a_shared_lookout_callback_delays_help_to_a_parked_worker -- --exact --nocapture`.
The test releases the callback and checks that the helper takes the child
while its owner is still inside the same turn. No scheduler code changed.
To prove a collective time bound, first bound or remove foreign callbacks
on the lookout's help path, then compose that bound with patrol and wake
service.

## 2027-01-01 — Shared patrol proofs and the lookout batch budget

- `python3 scripts/premise-links.py patrol patrol-due watch` checks the
  production cyclic order, busy scan, clock branch and post-nap call site.
  A failed due look changes exactly one previously unprimed row before or
  at the owner. There are at most `d + 1` such changes, so the next due look
  attempts under fixed visible turns. An early break never primes the owner.
  Over at most `m + 1` such intervals the failed-look budget is
  `(m + 1)(d + 1)`. The caller supplies the cuts, including backwards
  handoffs; no bound on the number of handoffs is assumed or inferred.
  The controls reject scanning from worker zero, giving up on a matching
  turn, using one sample as confirmation, the old nap rule, disabling busy
  patrol, and ignoring the budget reset. No production text was replaced.
- The shared, persistently mixed gate confirms a visible stable owner in
  one or two observed samples. The ordinary repark edge follows a search.
  `scripts/models/help_bound.py` additionally exhausts 12 offer/park orders
  for a selected helper and rejects skipping search. It does not prove
  selection, service of a specific offer, or physical delivery through a
  pre-existing search claim. The busy-suffix `verus-tla` proof consumes the
  projected rank under weak fairness of due looks; it is not collective
  eventuality when every prospective helper parks or responsibility churns.
- Bounding one foreign callback by `W` does not bound a lookout iteration.
  `Waiting::fire` drains every due timer and `task::deliver` invokes the
  detached wakers serially before the next lookout sample. There is no
  callback-count limit from `T`, runnable resumption `S`, `W`, `d` or `m`.
  The native test registers 128 equal-deadline timers, parks the only helper
  and publishes one child during the first callback. The child remains under
  its owner's queue lock at the last callback; the worker takes it after
  the batch. One run took 134 ms from publication through the batch, with
  the longest individual callback about 3.7 ms. No helper turn or owed
  resume occurs while the child waits. The first callback's setup wait is
  included in that observed longest callback. The earlier blocking-waker
  test stays as a separate boundary case. An elapsed guarantee needs the
  aggregate batch budget (and quantitative lock/step service), not a
  larger interpretation of `W`.

Reproduce the native case with `cargo +stable test --locked -p ritsu-core-proto
--features replacement-candidate,counters --lib
runtime::lookout::tests::a_due_timer_batch_delays_shared_help_beyond_one_callback_budget
-- --exact --nocapture`. These timings are from a controlled schedule, not a
performance benchmark. The [public callback rule](runtime.md#a-waker-must-not-block)
links the locked Tokio 1.55.0 driver call chain for comparison.

## 2027-01-01 — Lookout batch and claim closure

**There is no fixed callback limit `B`.** The shared normal-return `Rest`,
`Stop` and mixed `Wait` branches of `Shared::keep_watch` do not dispatch
callback batches; `Collect` calls `Driver::rescue` once. The experimental
owned branch of `Wait`/`Collect` can collect several drivers into one
vector. In either layout a kernel event buffer only bounds event records
(default 128, configurable), not the callbacks they produce:

| Work | Production cut | Callback count |
| --- | --- | --- |
| Timers | `Driver::collect` → `Timers::take_due` → `Waiting::fire` | One per due timer, draining all stores. The 128-timer test needs only one owner turn; the store credit and a worker count are not timer limits. |
| Sockets | `Driver::collect` → `Readiness::report` → `edge` → `Table::take_all` → `Woken::append` | One per waiter on every reported side. The `Few` table has one slot per side, but `Many` moves the whole row; even one event can contribute many wakers. |
| Both | `Driver::rescue` → `task::deliver` | Every detached socket and timer waker; the counts add. Normal delivery is sequential and does not return to the lookout between callbacks. |

The smallest unbuilt cap is to retain the detached FIFO tail and run at
most `B` callbacks after each help decision, checking for help again
before the next slice. Transfer the tail to shutdown ownership rather
than dropping it or invoking it inline at lookout stop. The cost is a
pending queue retaining `O(Q)` wakers, one dequeue and isolated waker
call per item, and about `ceil(Q/B)` decision rounds for a backlog of `Q`
with no arrivals. This moves notification latency to the tail. An
illustrative `B=32` gives at most 32 ordinary wake calls per slice (not a
nanosecond estimate), or 32 ms of callbacks for `W=1 ms`. This does not
bound detachment, allocation, locking or OS service; a full deadline also
needs a bound on those costs, possibly by slicing the producers too.
The candidate has not been changed or benchmarked for this proposal.

**A selected park notification is not a victim-specific search claim.**
`python3 scripts/premise-links.py help-claim` links the confirmed queue to
`Shared::offer`, checks that `Shared::call` forwards a `Wake`, and checks
that `Shared::wake` rings only the returned seat. The token premise is
[iRC11 `core_token::coalesced`](../crates/verus-memory/irc11/core_token.rs):
that proof gives the order and visibility for a single seat. No actual
bell delivery follows from it. `Duty::found` clears the selected search
mark without changing the offer bit, including before polling unrelated
local work and on entry to `retire`. A panic from the unrelated poll is
caught after that clear; an unexpected worker unwind aborts the process.
Retirement follows runtime stopping and does not service the victim.
The offer remains published until the locked queue is empty, but no
one-to-one search obligation is transferred. A later mixed sample can
retry the call; a distinct live helper can also steal.

`a_called_helper_can_run_local_work_without_searching_the_offer` runs real
workers: the first claimed seat runs pinned work, the spare stays parked,
and the victim still holds the child. Driving the next confirmation
lets the spare take it. `call_loom` also finds two concurrent calls for
the same offered queue choosing two distinct parked seats; one token is
not rung twice. `offer_shuttle` exhausts the two-thread confirmation and the three-thread
independent-notice cuts using production arming, Duty, marks and token
code. It rejects the control that discards the selected `Wake`. Loom's
weaker cross-word `SeqCst` modeling admits a double miss in the publish/enter
cut; the positive search uses Shuttle. The two-thread case explores 1,980
schedules. The full three-thread cut explored 1,565,678 schedules; it is
opt-in (`--test offer_shuttle confirmation_notice_and_park_all_race --
--ignored --exact --nocapture`) so ordinary checks use the smaller race
between notices after the park. These are finite cuts, not a search of
all scheduler histories or proof of victim-specific handoff. Both earlier
callback tests stay.

## 2027-01-02 — Stage 2 rehearsal preflight

Recorded [the observation rules and budget](task-core-swap-checks.md#stage-2-fault-finding-rehearsal)
before any rehearsal dispatch. The stage 2 and endurance planners printed
shell syntax that passed `bash -n`; enumerating the measurement matrices
gave 110 jobs per architecture as printed and 44 per architecture with the
rehearsal host counts. This checks the plan, not a measurement or a proof.
The remote had no branch or tag at the intended checkout, so no rehearsal
workflow was started. The archived one-minute soak supplied only a smoke
receipt. Next: obtain an immutable published ref for the exact checkout,
then check paired controls before reading any rehearsal ratios.

## 2027-01-02 — Stage 2 rehearsal first results

The owner published the immutable subject. The [rehearsal report](task-core-stage2-rehearsal.md)
records original protocol observations, control-only pacing calibration, the
first resource receipts and the full free-runner soak. Closed-client CPU and
paced launch lag invalidated many original protocol cells before comparison.
The first confirmation job refused to compare two different probe trees;
replace the archived fixture with the exact committed current fixture before
retrying that comparison. These results are observations, tests or a bounded
soak, not pass evidence for a public replacement or a shutdown proof. Next:
complete the remaining host matrices and attribute the qualified tail loss.

## 2027-01-02 — Stage 2 rehearsal results on the immutable subject

All 88 planned measurement jobs produced evidence after one refused
confirmation build was retried with the same committed fixture on both cores.
The [rehearsal report](task-core-stage2-rehearsal.md) separates 66 protocol
cells without a verdict from the qualified protocol misses, the five-host
x86-64 sustained-tail miss and the after-rest observations. Both quota/help
matrices and all memory, idle, lifecycle and overload bounds held in the
rehearsal. Counts show concentrated socket service in the x86-64 busy tail
but do not link that activity to individual slow replies. The 9,000 s soak
finished 45,902 rounds on the standard public x86-64 runner without a finding;
it used Rust 1.100.1, unlike the 1.101.0 paired screens. No paid run or public
replacement verdict follows. Next: improve client headroom and trace
readiness-to-wake versus wake-to-poll on the exact tail workload, then repeat
stage 1 before spending the estimated 81 runner-hours on the final stage 2.

## 2027-01-02 — Calibrate client headroom without the candidate

[Protocol headroom](task-core-stage2-rehearsal.md#headroom-results) split
closed clients, isolated the paced clock, and tested a longer lead using
only present, its same-binary repeat and Tokio. Of 120 workload/architecture
cells, 81 passed equal arms and every 15% plant using the tested profiles
(63 at original server widths). Client CPU or launch lateness left 36
without a verdict; one repeat missed and two p99 plants escaped. These are
controls and offline plants, not adoption or new runtime behaviour evidence.
Confirm capacity on the approved placement before spending paid time;
extra CPUs have no established effect on the remaining launch or p99 noise.

## 2027-01-02 — Fixed-window cost qualification

The [workload and runner rules](zero-cost-checks.md#qualification-rule) separate
scripted costs from native timing. `python3 perf/test_costgate.py` and
`python3 perf/test_cost_map.py` exercise the calibration and parsing rules,
not the runtime. A stable macOS arm64 test completed the scripted workloads
on both local owners. The first HTTP/2 fixture tried to overwrite pending
server SETTINGS; it now finishes both SETTINGS directions before opening
a stream. The first compile also caught obsolete polling and transfer APIs.
The trial trusts the compiler, Callgrind's executed instructions, objdump's
linked RMW classification, strace and the Rust allocator shim. Next: qualify
four free runner boots per architecture, run all four planted costs and
hold out at least ten unchanged launches before recording limits.

[Qualification 53278925095](zero-cost-checks.md#hosted-qualification) caught
all four controls and kept all 12 x86-64 held-out runs silent. Two ARM64
held-out runs missed the HTTP/2 limits in outlined atomics; record ARM64
as report-only, not as a pass. `python3 perf/costgate.py record RECEIPTS
--update` generated 576 rows, with 141 x86-64 deny rules. These are counts
for named fixtures, not proofs or timings of runtime operations. The new
hosted job took 122 seconds in its first full Checks. Next: diagnose ARM64
atomic variability before trying another held-out screen.

## 2027-01-02 — Compile HTTP wire rules without an allocator

The [inventory and build recipe](no-alloc-protocol.md) distinguish the
core-only HTTP compilation from owned codecs and from the source audit of
WebSocket, TLS and the prototype task core. Rust 1.95 on
`thumbv7em-none-eabi` accepts the clean feature-off check and rejects the
planted `vec!` in `is_token` (0 / 101 / 0 with restoration). This is a
compiler check, not a target execution, a performance result or a check of
explicit allocator imports/FFI. The `alloc`-only bare-metal build also passes.

Official stable on macOS passed 98 HTTP proto unit tests. Verus checked
HTTP/1 framing (291), HTTP/2 frames (99) and HTTP/3 frames (60) with zero
errors. Kani 0.69 checked the HTTP/3 length harness and rejected the planted
limit defect. The first Kani control failed with a generic assertion instead
of the named check: importing Kani's `std` macros restores its diagnostic
without changing the assertions. The first bare-metal warning-denied build
also found two private H3 stream helpers whose caller disappeared, and
host test compilation found three unimported stderr macro calls. In the
[first full Checks](https://github.com/mkusaka/ritsu/actions/runs/53281297947),
the trusted-boundary scan refused `verus_only` on feature-gated executable
items (1). A host build script now selects the core-only items without a
verifier condition; the unchanged source scan passes. The
[second full Checks](https://github.com/mkusaka/ritsu/actions/runs/53282241318)
found that a top-level build script made Cargo Shear scan the standalone
proofs as Cargo targets (1). Put the build entry point in its own directory
rather than exempting any files from the check.

The optimized [allocator link trial](no-alloc-protocol.md#link-refusal-trial)
failed both refusal links, even the empty cut, and a vtable branch hid the
allocating wake from a direct-call inspection. No refusal ships in the std
crates. Next: check dynamic instructions and worst-case stack for the bounded
WebSocket close payload before replacing its temporary buffer.

## 2027-01-02 — Measure Rust heap use in named test windows

The [memory assertions trial](memory-assertions.md) adds a zero-allocation
macro, separate budgets for requested/live/peak bytes, and a future-size
check. The readiness and task-cost controls pass on stable macOS ARM64; a
lazy test barrier was found and moved out of the measured window. These are
executed paths, not proof of the absence of other allocations. The next cuts
are optimized protocol poll stacks and the allocation-site inventory.

## 2027-01-02 — Record warmed heap sites and native poll watermarks

The [memory diagnostics](memory-assertions.md#heap-sites-on-hot-paths) found
five HTTP/1.1 sites and five worker-spawn sites on macOS ARM64, including two
lazy pthread mutexes. Optimized HTTP/1.1, HTTP/2 handler, TLS and WebSocket
polls wrote no deeper than 37,056 bytes from the worker stack top in this
fixture; debug TLS reached 158,688. These are observations, not stack bounds.
Debug and release fixtures passed (0), as did six strict-provenance Miri heap
controls (0). The first normalized spawn inventory missed the name of the
signal mutex (101); its allocation stack identified the transition that
initialized it. The original retained-size limits are unchanged. The next
question is whether the recorded sites and controls transfer to both Linux
runner architectures.

The first [full Checks dispatch](https://github.com/mkusaka/ritsu/actions/runs/53281742867)
failed selection (1): it treated the manual whole-program code comparison as
a CI gate and omitted the macOS trigger for the painter. Keep the whole-program
comparison manual. Test release erasure with a small binary using the actual
macro, and include the two macOS inputs. The narrow binary comparison and
its positive optimized-test control passed locally (0); the process counter's
aligned allocate/grow/free control passed in stable and Miri (0 each).
The same public replay passed on Linux in the [second full run](https://github.com/mkusaka/ritsu/actions/runs/53281857219),
which was cancelled before an overall verdict. The first run's Rust 1.95
library job passed.

## 2027-01-02 — Spawn/join compiler attribution

The hosted [release sweep](https://github.com/mkusaka/ritsu/actions/runs/53279049296)
found the ARM64 instruction jump on both cores at Rust 1.101.0. Linked
assembly and executed helper counts isolate the load-exclusive/store-exclusive
path of the outlined atomics; instruction totals are not elapsed time. The
[reproducer and guarded diagnostic](rust-version.md#spawnjoin-attribution)
keep the CPU baseline and runtime code intact. The diagnostic was queued when
GitHub API polling hit its rate limit; no private ABI workaround ships.

## 2027-01-02 — Native ARM64 LSE verification

The public Rust tracker already records the affected initialization path.
The [native matrix](rust-version.md#scope-supported-builds-and-the-ci-receipt)
adds the runtime flag check, the minimal `fetch_add` loop and a symmetric
`+lse` comparison without private startup calls. The guard rejects unknown
or differing flags rather than reclassifying old burst data from symbols
alone. The matrix defines the remaining native evidence; the previous
Callgrind results neither time the loop nor cover other linkers or targets.

## 2027-01-02 — Make the cost gate independent of wall time

[Checks 53281963150](https://github.com/mkusaka/ritsu/actions/runs/53281963150)
rejected an unchanged WebSocket count: 320,386 to 320,428, attributed to
`Instant::add`. The old virtual clock did not reach direct standard-library
clock reads, and its own base still came from the live clock. The counted
Linux binaries now pin their monotonic and realtime inputs before creating
fixtures and prove that `Instant` sees both planted boundary phases before
pinning. Named libc and loader self instructions remain in the receipt but
are not gated; their callers, heap calls and bytes are still counted. The
[30-run minimum](zero-cost-checks.md#qualification-rule) requires both phases
and matching executable digests. Local fixture and parser tests passed.
[Run 53290798414](zero-cost-checks.md#fixed-clock-requalification) then
validated the Linux shim and matching executable digests on four hosts per
architecture. `python3 perf/costgate.py record RECEIPTS --update` exited 0:
all 32 held-outs per architecture stayed silent; all four x86-64 controls
and both ARM64 heap/syscall controls failed their bounds as intended. No
x86-64 ceiling rose; 23 instruction ceilings fell with the boundary change.
ARM64 adds 95 exact limits, with native LSE off; CPU counts remain diagnostic.
This verifies executed fixtures on those images, not a proof of CPU cost or
latency on other hosts. Next: see whether ARM64 outlined atomic variability
can be separated without changing the portable build.

## 2027-01-02 — Typed peer guards and wake budgets

The [typed screen](finding-guards.md#typed-screen) replaces the 48 raw
probes. Clippy 0.1.101 collected deduplicated all-target reports; the full
Send audit hit the demo's trait recursion limit (101), while all other crates
and the demo without that one lint completed (0). Narrow production scopes
now deny the reviewed operations, with no changes to executable peer-path
expressions. Broad arithmetic, slicing and async policy were not promoted.
The compile-only unchecked control emitted all eight intended diagnostics
(1); the checked twin passed (0). Strict all-target/all-feature Clippy passed
(0). The failed first strict run exposed the H2 test replay's `include!`;
apply its attributes where the production module is declared instead.
The framing projection first rejected the new attribute (1); it now accepts
only that optional lint expectation, with the same matched body. The HTTP
server, HTTP links and WebSocket codec roots passed (3/3, 0), and the final
WebSocket rule/mask root verified 68 items (0). The targeted mask and Loom
fixture tests passed (0). The lint-only production diff restores the exact
prior source when its added attributes are stripped.

The [wake budgets](finding-guards.md#observer-wake-budget) cover two channel
cuts, cancellation redelivery in `Notify`, two virtual timer properties and
H2 page delivery; all six tests passed (0). The helper is only available
through the off-by-default internal feature. The unsafe inventory is still
31 sites (0), and nine existing test blocks have local safety reasons.
No Linux costgate numbers were measured locally. Next: use recorded counts
or history tests for bounds that are not source lints.

The first typed [Checks run](https://github.com/mkusaka/ritsu/actions/runs/53289524217)
matched all four [default-core instruction counts](https://github.com/mkusaka/ritsu/actions/runs/53289524217/job/165030704058)
against the [preceding counts job](https://github.com/mkusaka/ritsu/actions/runs/53284718350/job/165015573265)
(3,248; 628; 154; 299; exit 0). The ungated prototype lock moved from 150 to
151 displayed instructions across separate runs; neither run isolates why.
The test assertion now has its own opt-in feature, absent from the normal
prototype dependency graph. Both versions of the H2 upload test and the
channel tests passed with that feature (0). This does not qualify the
separate costgate ledger or establish a paired prototype count.

The stable suite failed (1) at h2spec 6.1/2, observing a connection grant
rather than the expected reset. Bring in the [live-stream repair](http2-design.md#h2spec-differences)
already on main instead of adding a standing exception or rerunning the same
input. All four exact live reset controls passed against both local listener
modes (0). The protocol implementation and seven standing differences did
not change.
## 2027-01-02 — One dev crate for scoped budgets

The [shared crate trial](scopebudget.md) moves the heap and process meters,
stack sampler and their controls, joins the observer and layout budgets, and
retains an optional adapter for the external copy/Arc hook. The implementation
shrinks from 913 to 904 nonblank, noncomment Rust lines, counting the source
probes at `c530ee09`, `cab216b2` and `e4fe52bb` but excluding tests. The native
runtime, TLS and channel fixtures stay with their products as test consumers.

On macOS ARM64, the five doctests, moved heap/stack/process controls, scoped
worker and channel regressions passed. Strict-provenance Miri ran the portable
controls and checked the unsupported native fallback; the normal release
fixture kept identical symbols and instructions. These are tests, not proofs
or performance bounds. Ledger identity and the existing process sampler's
quiet-window assumption are unchanged. The next step is Linux native replay
of the optional copy hook; do not publish or infer unobserved copies or wakes.

## 2027-01-02 — No new crate from the development tools

The [reuse survey](reusable-crates.md) recommends existing crates for ordinary
counts and collections and records which live branch files rule out a cut now.
On Python 3.13, `python3 -B` on `perf/test_http1_screen.py`,
`perf/test_ws_screen.py`, `perf/test_readiness.py`,
`perf/multicore/test_measure.py`, and `scripts/test-atomics.py` passed all 49
fixtures (each exit 0). The three standalone capacity-analysis fixtures also
passed (0). The full capacity fixture could not run its loopback cases without
the debug client binary (1). These are fixture checks and source comparisons,
not timings or proof results. Next: check whether the live judges can share
validity and verdict logic without sharing experiment thresholds.

## 2027-01-02 — Trial the paired verdict as a standalone crate

The [quality bar and calibration](paired-screen.md) fixed matched rounds and
same-binary repeats before testing. The new `hostpair` crate passed its
single-package tests on stable 1.101.0, with 199/200 planted 3% losses and
200/200 planted 15% losses detected under the narrow noise model. The wide
noise case was inconclusive. The original Attempt 1 judge still exits 1 on
its downloaded artifacts; the new judge refuses to pass any of their 44
comparisons because the necessary unchanged repeat was not collected. Tests
and archival replay trust the supplied build and host provenance, and are
not claims about new runner timing or proofs. The first affected check refused
an unlisted `forbid(unsafe_code)` declaration (exit 1); list the declarations
without changing the source check. The first full run then refused three
constant `chunks_exact_mut` calls in the calibration test (Clippy exit 101);
the test now uses fixed-size chunks without changing the fixtures or bar.
The [same run's reference jobs](paired-screen.md#reference-tool-probes) passed
and expose the gaps in multi-host evidence and late-client detection. Next:
collect true repeated controls before considering migration or building B.

## 2027-01-02 — Remove the standalone verdict trial

The [consumer replay](paired-screen.md#consumer-replay-no-safe-replacement)
ran 726 archived comparisons through the Rust CLI and its existing controls;
`cargo +stable test --locked -p hostpair` passed before removal (four tests,
exit 0). All 500 final HTTP and WebSocket host artifacts recorded different
binary digests for the two control builds. The genuine repeats in the early
HTTP and promotion rehearsals had only three hosts per architecture. Even
pretending rebuilt controls had identical provenance would turn a recorded
WebSocket miss into inconclusive. The replay trusts archive identities and
workload checks; it is not new timing or a proof. The trial crate and its
reference-tool runner were removed, and the original judges are unchanged.
HTTP, WebSocket, readiness, and the archived promotion judge passed their
26 targeted Python fixtures (exit 0). The [assertion-family survey](reusable-crates.md#one-small-test-crate-not-seven)
recommends sharing a test-report contract before extracting a small scoped
assertion crate; next establish independent consumers and backend limits.

## 2027-01-02 — Path-scoped artifact cost follow-up

The [two rounds](static-cost-checks.md#two-path-sensitive-rounds) separated
Rust ELF landing pads, named panic exits and marked cold boundaries from
ordinary returns. The two Linux targets passed the planted scope and
simple-path RMW controls, including a two-branch maximum of two rather than
three. Exact-site assumptions are tied to a release-image digest and refused
when stale or unused. One of ten real roots resolved on each architecture;
the two planned task-dispatch exclusions were unused, not passing results.
This is evidence about decoded artifacts and compiler unwind metadata, not
about poll frequencies, contention, or atomics per reply. Keep the checker
on demand. The source-hint families remain refused after the shared MIR trial
below; the run-time heap and stack meter is a separate experiment.

## 2027-01-02 — Read the native ARM64 LSE matrix

[Run 53287610908](https://github.com/mkusaka/ritsu/actions/runs/53287610908)
completed on Neoverse N2. Default musl timed 4.18 ns per atomic with LSE on
in 1.100.0 and 4.75 ns with it off in 1.101.0; the tested distributed beta
and nightly recovered. GNU receipts reported `on` even for the slow
constructor-less cells, so use the [linker split and qualification note](rust-version.md#native-matrix-results),
not the raw receipt alone. The native spawn, echo and notify measurements
are a wall-time diagnostic, not the burst CPU gate. The open question is
how much the executed dispatch changes server CPU in a matched burst run.

## 2027-01-02 — Trace the ARM64 receipt from its call site

Qualification pins portable official Rust 1.100.0 on both ARM64 arms and
reports a confirmation on then-current stable under unchanged limits.
The receipt now traces the actual linked add, CAS and swap probes and
checks each loaded dispatch byte against the taken branch. The new native
controls distinguish outlined on/off and inline LSE; an unrecognized or
mixed trace cannot qualify a comparison.

## 2027-01-02 — Freeze the public-listener HTTP/2 rehearsal

The [adoption gate](http2-gate.md) inventories the existing conditions and
separates a free-runner rehearsal from dedicated qualification. Its fixture
uses the public Cargo package, not the scripted-peer manifest. The first
fixture sent an explicit `Trailer` response field through the H1 exchange and
received 500; it now uses the public `finish_with_trailers` contract and still
checks the final trailer. The older request-cost harness stays on its separate
manifest so pre-listener commits remain buildable. The first workflow edit
failed the runner-selection check; a separate six-job matrix now pins the two
free hosted Linux labels without changing the existing paid-runner rules.

`cargo +stable test --locked --manifest-path perf/h2-gate/Cargo.toml --test smoke`
passed the plain and TLS workloads on macOS ARM64. The Python judge unit tests
check whole pairing, invalid and missing rows, same-binary ordering and a
synthetic loss. These are test results, not timings or proofs. The Linux
measurement trusts the OS counters and the peer's timing and ALPN checks; the
next question is which paired cells qualify and whether the live 1 ms plant
is detected on both architectures.

## 2027-01-02 — Pin the 1.0 HTTP/2 client and the upload attribution

The owner chose Hyper through `ritsu-compat` for the supported 1.0 client;
a native client remains a feature candidate. No server feature is promoted.
The [attribution plan](http2-attribution.md) records the three x86-64
rehearsals, paced exclusions, separate counting windows, and diagnostic
interventions with the existing 1 MiB grant. The repaired fixture reuses the
core's isolated pacer; the first compile needed an explicit `Instant` channel
item type. The public-listener smoke passed on macOS ARM64 and the diagnostic
parser, profile and judge checks passed. These are fixture tests, not Linux
performance or proof evidence. Next: inspect the Linux artifacts for credit,
copy and frame-size sensitivity and send any delivery change to the listener
lane.

The [first Linux readout](http2-attribution.md#first-linux-readout) retained
all three artifacts. DHAT located TLS live allocations; the isolated pacer
cleared most mixed samples but not the burst. Packet capture did not reconcile
with the verified upload and the one-worker peer invalidated the untraced
upload pairs. The retry reconstructs successful syscall prefixes instead and
uses the original two-worker upload peer. A native upload unit replay on the
merged tree also passed, with 131 read polls, 33 grants and 65 handler wakes;
it is not a live kernel count.

## 2027-01-02 — Reconcile the HTTP/2 upload wire counts

The [three-host upload retry](http2-attribution.md#upload-retry-settings-credit-and-subdivision)
passed on free x86-64. Counting only successful socket prefixes reconciled
all upload bytes. Native took 96 DATA and 33 WINDOW_UPDATE frames per MiB
versus 81 and about 19 for Hyper. Smaller peer pieces raised read pressure;
forcing stream grants amplified one-byte frames. Both intervention pairs
were incomplete on one host under the original 80% peer cut. Adding a whole
copy cost 2.6–3.9%, which did not account for the native–Hyper CPU gap.
These are diagnostic counts and paired observations on stable 1.101.0, not
an adoption result. Socket tracing perturbs batching; the untraced CPU data
are separate. Next: measure whether coalescing already-ready deliveries can
reduce wakes and total CPU without putting the live credit paths at risk.

## 2027-01-03 — Morning integration train

### Paired lock replay

The guard merge (`5c9b15f9`) and the integrated measurement code (`bd87fb82`)
were compared with the night train (`92242e46`) in the same Linux ARM64 VM
using official Rust 1.101.0, Callgrind 3.24.0 and glibc 2.41. On each revision:

```sh
python3 perf/costgate.py sample --operation lock --repeats 2 --validate 2 --out lock.json
```

All twelve default-runtime observations matched at **5,354 instructions per
16 lock operations**, including the gated per-symbol profile, with the same
105 RMWs and zero allocations or syscalls. Both fixed clock phases ran twice
per revision and all ARM64 receipts reported `off`. Moving-core observations
were 5,801–5,810 before the guards, 5,801–5,806 after the guards and 5,801 on
the integrated run; the spread came from outlined atomic helpers. The
present-core comparison found no repeatable product cost to repair on this
host. This is neither an x86-64 replay of the earlier unpaired +1 reading
nor hosted ledger qualification. No tolerance, baseline or gate was changed.

The scoped assertions erased from the ordinary release fixture; the native
Linux copy control ran once and detected both copy and balanced-Arc faults.
The Rust wake tests, public HTTP/2 harness smoke, strict Clippy and attribution
unit tests passed locally. HTTP adapter proof projections also verified and
rejected their planted wrong versions; those checks do not measure runtime
costs. The upload intervention, source path checker, and unselected product
branches are not part of the train. Next, accept a later night-train head
when available and dispatch full Checks only after the current night-train
head passes or reaches `main`.

## 2027-01-02 — Control the HTTP/1 duplex expiry cuts

The [deadline replay](http-deadlines.md#http1-client-deadline-replay) reproduced
the failed pending assertion on ARM64 macOS with an injected in-poll delay
(101), but not in 160 original replays under CPU load (0 failures). The stopped
clock tests now distinguish a reply that completes on the expiry poll, one
that needs another turn, and input that is still absent at expiry. They also
showed that client write inactivity and its wait slices used different clocks
under `TestClock`; two write regressions failed before unifying them (101).
`cargo +stable test --locked -p ritsu-http --test duplex` passed (17, exit 0);
with `--all-features --test duplex --test age --test recovery --test client`,
69 passed (exit 0). No wall-clock limits or response settlement rules changed.
These are executable
client/transport replays, not proof of scheduling or timer delivery; the
hosted Checks and macOS workflow check the branch separately.

## 2027-01-02 — Copy and clone source screen

The [screen](copy-lints.md) found 14 removable clones in 15 nursery lint
sites and one extra owned-buffer copy on stable 1.101.0, macOS arm64. It
turned on package-local warnings for the cleaned scopes. Strict local
Clippy on those packages, `ritsu` Clippy for `x86_64-unknown-linux-gnu`,
and eleven selected tests passed (exit 0). The HTTP echo selector first
failed without `hyper` (101), then exercised connection reuse and all
four body sizes with it. The nightly move fixture warned twice during
object generation but not metadata generation; Dylint refused to scan
without a library (1). These are source/fixture observations and tests,
not proofs or release measurements.
No runtime code or unsafe sites changed. Next: calibrate copy length and
strong-reference meters on Linux before ranking the hot-path candidates.

## 2027-01-02 — Price eleven isolated copy changes

The [fixed-window results](copy-lints.md#fixed-window-trials) include 108
pairs per architecture for ten HTTP, WebSocket and TLS patches, plus three
x86 pairs for the moving task waker without queue or parking work. Borrowing
H1's shutdown token and monitor both saved RMWs with no instruction rise.
Inlining the handler saved instructions but could raise RMWs on ARM64. The
moving patch saved 35 instructions and four RMWs per checked spawn and join.
The cached TLS writer waker saved 6.44–8.67% RMWs per established record, but
its setup and extra retained waker are not priced. Smoke tests and these
instruction/RMW observations are not latency measurements or proofs.

The instrumented [costgate pilot](copy-lints.md#diagnostic-costgate-ledger)
passed both planted controls and matched exactly in 16/16 cells on hosted
and configured x86. ARM64 first failed to link: the C hook's `atexit`
dependency needed a later libc search. After that repair the hosted job
passed both controls and repeated exactly in 16/16 ARM64 cells, with
architecture-specific linked copy totals. The data exclude inline copies
and other threads. Keep both new units report-only and set no moving-core
pair limit. Main's CI
policy and proof guide supersede the branch copies.
[Full Checks 53290347490](https://github.com/mkusaka/ritsu/actions/runs/53290347490)
was dispatched at `f2fc193c`, before the diagnostic link repair.

## 2027-01-03 — Qualify the night and morning trains together

The combined branch supersedes separate dispatches: one full Checks and one
macOS readiness run go to the same head. The night train's fixed clock and
all existing performance limits remain unchanged. The ARM64 receipt follows
the actual helper call; the latest published compiler lane was already
included. Runtime-debug and the HTTP/2 upload intervention stay out.

On macOS, the stopped-clock HTTP suite passed all 69 duplex, age, recovery
and client tests. The copy harness passed its three workload tests with both
cost build features enabled; nine probe tests and strict Clippy for the
three affected packages passed. All diagnostic patches still apply without
changing tracked product sources, including the TLS counterfactual updated
for the typed lint attribute. Linked-copy byte and Arc increment columns
remain report-only. Next: inspect the two hosted results at this exact head.

## 2027-01-03 — Repair quick checks and carry the qualified ledger

Combined run [53296799779](https://github.com/mkusaka/ritsu/actions/runs/53296799779)
failed two quick checks. Moving the test meters under `scopebudget/src`
made eight existing executable-only paths visible to proof coverage and
surfaced two pairs in the similarity audit. The inventory now records those
paths and the two exact pairs have reasons to stay separate. No checker
threshold or proof claim changed.

Ran `python3 scripts/ci-run.py --full selection coverage decisions shear
similar deny` locally. Five suites passed on the first run; the installed
Cargo Shear development build reported false positives. The CI-pinned
1.14.1 passed the separate shear replay without source or allow-list changes.

Night head `725e0d34` brings 141 x86-64 and 95 ARM64 limits backed by 32
silent held-outs per architecture. The merge retains its ledger and
per-function profiles byte-for-byte. A Linux ARM64 VM check matched 94 of
95 rows directly; its longer file path added 1,232 requested bytes to the
16-read window. At the hosted checkout-path length, the same counted binary
matched 64 allocations, 2,608 requested bytes and zero reallocations in
both fixed-clock phases. No ceiling was re-recorded. Full Checks still must
verify the exact integrated head on hosted Linux; macOS readiness is separate.

## 2027-01-02 — Leaf-only native profiles

The [profile guide](prof-assert.md) separates sampled addresses from caller
stacks. The hosted ARM64 probe resolved all 1,443 cycle leaves with no call
chain; spawn resolved 2,002 of 2,044 CPU-clock leaves. The older Ubicloud
pilot detected no hardware counters and did not test sampling. On one
hosted x86-64 runner, all ten paired named captures passed the whole-process
leaf gate; the user-only catalog did not qualify. The [ten-leaf readout and
fixed-window counts](performance-guide.md#where-the-two-cores-spend-cpu)
show scheduling-related kernel symbols leading both cores, not the callers
or a cause. One fixture host missed the fixed sample minimum, so the x86-64
spread is inconclusive. Neither those observations nor the 11 targeted
policy tests are proofs of runtime behavior.

## 2027-01-02 — Explain static costs by source site

The [ir-debug replay](ir-debug.md) uses the workload's release recipe and
compiler-produced locations, coroutine layout and inlining reasons. On
stable 1.101.0, an independent rebuild produced empty IR diffs for the
present signal and moving parker; the five planted costs were attributed to
their five outer lines. The moving process future's 1,296 B suspension
state is not its 1,312 B allocation-free poll type. The cached native
replays on both cores finished below five seconds per query. These are
compiler-artifact tests, not bounds on dynamic calls or a production timing
measurement. When IR and the measured binary disagree, use the linked
artifact to locate backend and linker changes.

## 2027-01-03 — Stage noon diagnostics without dispatching Checks

Noon adds profile assertions (`088b4b47`), compiler artifact diagnosis
(`636db4be`), and corrected ARM64 receipts (`da7b2e3c`) to the exact morning
head. The virtual-machine CPU-clock interpretation remains advisory. The
11 profile corpus tests and the IR corpus passed locally. The original IR
lane had failures in quick and Linux memory diagnostics; the merge does not
inherit a clean full run from that lane.

The ARM64 comparison uses official Rust 1.100.0 and checks the executed mode
in plain and allocation-counting binaries on both revisions. The 1.101.0
limit files are byte-for-byte unchanged. Local receipt and costgate tests
exercise fixed compiler selection and rejection of unequal or unknown modes;
they do not run the ARM64 Linux binaries. The five native control cases are
recorded in [the compiler report](rust-version.md#scope-supported-builds-and-the-ci-receipt).

The local quick run exposed extra selector inputs from placing the standalone
IR corpus under the workspace build. Run it with the profile corpus in quick
instead. That keeps its checks unconditional without sending unrelated
measurement and proof-script edits through the stable build. The affected
selector cases passed on replay, without changing the expected suite sets.
Full Checks was not dispatched for noon; the next step is the owner's dispatch
of the final combined candidate.

## 2027-01-02 — Explain symbols and editor ranges in one command

`python3 scripts/test-ir-debug.py -v` passed the release fixture and the
column-boundary test on stable 1.101.0/arm64 macOS. The controls separate a
same-line allocating call from its neighbor, select both macro-location
modes and two generic instances, and distinguish a removed expression from
a missing source file. Independent revision builds and a planted cost diff
still work. The shared process range exposes `Suspend0` and its 1,296 B field
extent without treating that as the 1,312 B future size.

The [IR-debug screen](ir-debug.md) compares five historical questions with
raw tools. It also records why the local-body lint is not shipping: five of
ten hot functions were decided (eight required), and a planted erased call
was not conclusively dyn. These are compiler-artifact tests and workflow
observations, not timing claims about Ritsu or executable proofs. Next:
check whether repeat agent use warrants a persistent artifact index; keep
source attribution and linked/runtime evidence separate.

## 2027-01-03 — Diagnose the Linux process census failure

The [IR-debug memory job](https://github.com/mkusaka/ritsu/actions/runs/53296572300/job/165052651385)
failed in Miri after the release fixture passed: `zeroed_grown_and_released`
saw two allocations where it expected one. The process-wide meter included
libtest's concurrent allocations; the test had one case, not one thread.
The x86-64 Linux Miri target reproduced the same 2-versus-1 result on noon
before the fix. Running the exact census assertions from a standalone test
`main` removes the harness thread without changing allocator code or limits.
The all-feature Miri suite on that target and the native optimized suite
passed after the change.

Noon also merges `0c44885c`: the symbol and source-range corpus passed on
both of its tests, and the body-only lint remains recorded as rejected. The
[explain lane's quick failure](https://github.com/mkusaka/ritsu/actions/runs/53300652949)
was the selector pulling the stable build into two unrelated measurement
edits, already addressed by running the IR corpus in quick. Noon may submit
its hosted runs only after the morning candidate's full Checks are green.

## 2027-01-02 — Debug a task without waiting for its worker

The [runtime debug pilot](runtime-debug.md) identified the suspended channel,
lock acquirer and blocked poll in three executable fixtures. It checked
ring overwrite/stale slots and compared 268,160 normalized echo-server
instructions with the feature off (identical). The local stable arm64 CPU
pilot measured 0.964× median CPU per validated reply with recording active;
this is evidence on one host, not a throughput or fairness proof. The seeded
TLS/WebSocket control passed 20 times off and 20 times on, so it supplies a
trace of a passing path, not an explanation of the reported hang. Linux
kernel stack access is opportunistic and user stacks are not captured.
Next: see a failing TLS schedule under observation and repeat the cost/stack
screen on the supported Linux runner shapes before considering adoption.

## 2027-01-02 — Where a task's time went

The [debug crate and tracing bridge](runtime-debug.md) split a stopped-clock
190 µs lifetime into 90 running, 60 ready and 40 suspended (test), and found
three planted delays in a real loopback HTTP/1.1 server but none in its
clean control. The published Perfetto processor, with networking denied,
imported the faulty capture as 134 slices and six flow arrows. The normalized
feature-off echo executable matched 268,161 instruction lines on stable.
The tracing tests exercised both cores, actual migration, cancellation and a
planted entered guard across await. The 1.95 library check passed; the active
application bridge costs six allocations per span in the local microprobe,
so it is not default telemetry. These are tests and local observations, not
scheduler proofs or Linux throughput evidence. Next: read the six paired
Linux hosts, including the sampled fallback if necessary; do not infer that
an active bridge meets the runtime-only CPU target.

## 2027-01-02 — Recheck the debugger's proof cuts

The [first Checks failure and six repairs](runtime-debug.md#first-checks-repair)
separate gate/inventory drift from actual model execution. The channel, duty
and gap-close proof/control drivers passed locally, and the FIFO and
observer source controls still reject their negative cases. The relaxed mutex
owner annotation is a recorded proof gap, with an explicit atomic review and
a feature-on Miri test; no runtime proof row was removed. Native herd7 and
GenMC results are left to CI; local checks compiled the herd inputs and
generated the GenMC cuts.

The local IR probe located a 128-byte Arc at each application boundary.
Using inline storage in the subscriber-only feature removed all warmed
allocations in nine release starts. CPU was 0.81 µs median (0.35–1.35 µs),
above the 0.5 µs threshold. This is a span microprobe; the runtime-only
Linux screen still uses the prior compact record and remains applicable.

## 2027-01-03 — Check the afternoon seat and diagnostic boundaries

The per-address admission merge preserves one `Held` release per accepted
socket. Its registration is shared with the serving task; cancellation or
panic drops that task's share, and a handed-out WebSocket (including split
halves) keeps the socket's share until it closes. The semaphore permit stays
in the seat pool until the single release returns both counts. The seat
proof verified 16 items, and the HTTP link controls rejected a double return
and an over-limit admission. The proof assumes the registration ownership;
11 listener tests and five WebSocket tests exercised the adapter behavior.

`bash scripts/same-code.sh 6304bc56 proto` compared the feature-off echo
build immediately before and after the runtime diagnostics merge: 268,731
normalized instruction lines and 6,685 symbol lines matched. Recorder,
tracing, timer/join and cancellation tests passed, and the Linux target build
checked with recording enabled. The diagnostic re-exports remain gated by
the feature, not by a verifier-only condition. This is evidence for the
selected builds and probes, not Linux recording-cost qualification.

The package reader initially could not resolve the unpublished, optional
`ritsu-debug` dependency from its extracted workspace. It now supplies that
private archive only for the reader. The independent feature-off publish dry
run still rejects the debug crate in its lockfile and passed with all six
user crates; 23 packaged examples passed. All six quick suites and the
observer, FIFO, duty, wake and channel controls passed locally.

The TLS waker experiment remains [rejected](trials/README.md#rejected);
its patch is linked but not part of the train. No full Checks are dispatched
for this candidate yet.



## 2027-01-02 — Trace the undivided WebSocket stress hang

No root cause has been established. A fresh run now retains the client and
server phases of `questions_with_and_without_tls`, and an optional trace
records socket and TLS I/O boundaries. The watchdog adds Linux wait channels,
registered epoll events and timerfd settings where available. These are
observations, not proof that an edge was delivered or a timer was serviced.

[The failure](https://github.com/mkusaka/ritsu/actions/runs/53268546187/job/164963686594)
was at `61ee9248`, at case 6 from base `53268546187`. Seed
`10003283729034557508` uses TLS and requests TCP, but the suite's TCP budget is
zero, so it uses a Unix socket pair. Both endpoints are futures joined on a
libtest thread with the harness's `block_on`. This case does not spawn a
runtime worker or acquire an admission permit; the shared reactor and timer
thread drive its waits. The worker suite setting does apply to the concurrent
split chat test. The watchdog, not a reported WebSocket deadline, ended the
case 124 seconds after the test binary started its tests.

The previous nightly full Checks [passed at e27fb6f3](https://github.com/mkusaka/ritsu/actions/runs/53179207488).
`22983cfe` changes documentation only; `61ee9248` adds workflow and profiling
files. The merge at `d792c9bf` changes HTTP output and adds proof and test
coverage, but does not change the TLS stream, WebSocket connection, readiness
or timer implementation used here. Between `e27fb6f3` and `61ee9248` the direct
TLS and WebSocket source changes are an example/doc export and an opt-in HTTP
upgrade; neither is used by this test. No native readiness or timer source
used by the case changed in that range. `ritsu-core-proto` uses different
readiness and timer implementations. The protocol adapters are unchanged in
this investigation and would still run above a replacement core.

On macOS ARM64, stable 1.101.0, the unmodified code passed 1,000 repetitions of
that seed under existing CPU contention. The 5-second base-sequence replay
ran only five cases and did not reach the failing seed; a separate 15-second
replay reached 59 and passed. Neither result reproduces the Linux failure.
The Linux replay runs the original four-test binary and base seed in fresh
processes, then repeats the exact seed; a second job adds CPU contention.
The replay was a temporary `ws_replay` input of `duplex.yml` at `312a3a57`. The host, clock, short reads and cancellation cuts can change the
schedule even with the seed fixed.

The first [Linux replay](https://github.com/mkusaka/ritsu/actions/runs/53278967767/job/164997027607)
passed the 20 fresh sequences, then reproduced the exact-seed hang (exit 101).
It did not stop polling for 120 seconds: the timestamp of the last wire
operation is within a few milliseconds of the watchdog report. Both socket
interests were registered. The last 38 ms repeatedly show the client writing
six plaintext bytes and the server receiving them, with four-byte server
writes reaching the client and successful flushes. At the last cut both sides
were waiting for more input, not waiting on a blocked flush or driving close.
The timer and reactor were servicing the connection during this interval;
worker admission, machine starvation and a permanently lost wake are not an
explanation for this final state. This does not yet locate the missing data
or rule out a transient wait earlier. Wire traffic displaced all application
phases in that replay; keep the two traces separately for the next one.

The [WebSocket service clients](websocket-proof.md#shutdown-and-peer-waits) assume
serviced cuts, and the [TLS adapter links](tls-proof.md#production-adapter-links)
check byte and ownership transitions without proving native wake delivery.
The local TLS cancellation (9) and WebSocket write-order (2) controls pass;
neither exercises this two-peer exchange schedule.

## 2027-01-02 — A WebSocket send that never returned

The [second replay](https://github.com/mkusaka/ritsu/actions/runs/53280133825/job/165000719928),
with separate tails for the phases and the wire, located the hang. The server
never returned from sending its fifth answer. The client had the whole answer,
had queued its next question and waited in `recv`, pinging every 3.178 ms. Each
ping reached the server, which queued a pong. The earlier reading that data
was missing somewhere was wrong: the question could not be answered because the
server's `send` still ran.

`flush` ran until nothing was left to write. A write that stays blocked for
20 ms makes an undivided `send` read between its write attempts, and it keeps
doing so while input arrives within 20 ms. Each step writes or flushes once, and
the read after a completed flush takes the next ping before the loop looks for
more work. So there was always a pong to write. `send_timeout` did not fire,
because the writes made progress. The sender of a split connection has the same
loop: pongs that the receiver queues during a write or flush kept it running.

A flush now stops after two chunks have been flushed. What was queued at the
call is in the chunk of that moment or in the next one, which takes everything
queued; `Frames::load` has that contract. Later pongs stay queued for the next
`recv`, `send` or `flush`, as a pong that arrives just after a return does.

Any peer could cause this, with Ritsu or not: delay reading for 20 ms while a
send is in progress, then ping more often than every 20 ms. An undivided
connection with `read_ahead` of zero does not read in a send. A split
connection needs a receiver that answers pings faster than the sender finishes
a write and its flush. The loops date from `ca460e80` (2026-12-27); the crate
has not been published. The core under the adapter does not matter, so a
replacement core would run the same code.

Two tests in [liveness.rs](../crates/ritsu-ws/tests/liveness.rs) script the
undivided and the split case. Both failed on their five-second limit before the
change and pass after it. The [service clients](websocket-proof.md#suspension-boundaries)
did not see it: they prove cuts of one step and assume that the loops around
them end. No loop termination proof was added.

With the change, [both replay jobs](https://github.com/mkusaka/ritsu/actions/runs/53283606971),
idle and under CPU load, passed the 20 sequences and 5,000 repetitions of the seed.

## 2027-01-02 — The TLS ending test ran against the delayed acknowledgment

`every_end_of_a_websocket_ends_tls_properly` failed once in full Checks and
[again under repetition](https://github.com/mkusaka/ritsu/actions/runs/53291301433):
`Client, PeerCloses, divided true: Err(IdleTimeout)`. It is not the flush above.
The test limits silence to 50 ms. In its client cases the peer is a TLS server
which has just sent its session tickets, and Nagle's algorithm held its close
frame until they were acknowledged. On Linux x86-64 the exchange, which includes
a 20 ms wait for the server to close, took more than 40 ms in all 704 client
runs, and at most 18 ms in the server cases. With `TCP_NODELAY` on both test
sockets the client cases that were printed took 20.3 to 21.3 ms, in
[a run](https://github.com/mkusaka/ritsu/actions/runs/53294773970) that then ran
out of local ports. The test sets the option; its limits and assertions are
unchanged, and its failures now name the case and the error.

## 2027-01-03 — Bound WebSocket flush and repair debug build combinations

The WebSocket merge keeps the bounded flush, both liveness regressions and
the outbound proof. The TLS ending test keeps `TCP_NODELAY` and its original
deadlines. Neither temporary timing output nor its workflow remains.

[Runtime-debug Checks](https://github.com/mkusaka/ritsu/actions/runs/53301895838)
failed `features` and `ohm` because `serde_json` adds another `PartialEq`
candidate for the untyped empty HTTP/2 expectations. `b53406f1` checks
emptiness directly and accounts for the one caller-location pointer in the
opt-in timer test, retaining the 56-byte feature-off bound. The same type
ambiguity in the supervisor example is avoided by explicitly summing `u32`.
`e39a33af` fixes Stable's two verifier-mode guards; `3f249268` separately
keeps unpublished diagnostics out of the publish dry run while making them
available to the isolated reader workspace.

## 2027-01-02 — The handler book misses the CPU rule for plain serve

Under the rule fixed before the first run, at most 1.01 in CPU per request in every cell, the [request-cost screen](one-server.md#cost-of-the-handler-book-for-plain-serve) puts the listener's handler book over it: up to 1.024 on ARM64 and, after removing an unneeded signal, still 1.017 on x86-64. p99 stayed within 1.05. Registration under a listener-wide lock for each HTTP/1.1 request is the likely cost (inferred, not counted in `serve` mode: the workflow's instruction counts run the single-connection server). The open question is whether to accept it or to redesign the registration.

## 2027-01-02 — The recorder's client, not its qualification, hit a limit

[Screen 53299809911](runtime-debug.md) reported nine raw ratios above 1.05×
but no valid host/profile/workload cell: all 24 client CPU peaks exceeded
85%, and one ARM64 sampled echo duplicate also exceeded 5% drift. This
cannot distinguish clock costs from other recorder costs. Release IR shows
the clock dispatch and lock paths, not a sampled Linux attribution. The
follow-up keeps the recorder unchanged, paces eight validated replies per
2 ms slot and rejects runs with at least 1% late slots. A stopped-clock
pacing test checks lost slots and no catch-up; local socket smokes exercise
both transports, not a performance result. Next: read the one paced Linux
screen before changing recorder timing or reporting a qualified price.

## 2027-01-03 — Evening: socket seats and the accept-loop handler book

Merged `d8bf9125` (upstream [full Checks](https://github.com/mkusaka/ritsu/actions/runs/53303972239)),
retaining socket-owned seats and restricting the handler book to accepted
connections. `python3 scripts/http-links.py` passed both sets of proof links
and their negative controls. The links trust Rust's drop order and the
standard synchronization primitives; they do not prove the runtime socket
model. The HTTP and Compat tests exercised the 1 MiB head cap and its refunds,
real-socket floods beside a healthy peer, and the ALPN matrix. The release
listener census read 33,234 B for idle H1 and 58,987 B for idle H2 per
connection on macOS (charges 226,544 B and 458,752 B); the mixed H2 census
returned the same live bytes and objects after 55 and 550 connections. These
are local checks, not the Linux baseline counts gate for this combined train.

Decision 0216 and best-effort connection-error GOAWAY stay; refusals keep
`HeaderRejected`. The handler book still misses the 1% CPU bar: the book lane
will redesign registration. Added the three pacing controls from `5430788d`;
the paced Linux recorder cost is not qualified. The direct-body trial is
[recorded](h1-direct-body.md), not merged. Next: qualify the exact train's
Linux counts and run full Checks when requested.

## 2027-01-03 — Attribute the afternoon cost gate failures

[Checks 53305729686](https://github.com/mkusaka/ritsu/actions/runs/53305729686)
left the HTTP/1 first-connection cells, x86 spawn and x86 WebSocket over
budget. Each HTTP/1 fixture constructs one `ServerConnection`, which
creates a `Monitor` shared allocation. Client isolation adds exactly two
8-byte counters to that allocation, `peer_limit_rejections` and
`connection_limit_hits`. The synthetic transport never takes a listening
socket seat. Each cell gained 256 requested bytes per 16 connections on
both architectures, with no increase in allocation or reallocation count.
`ir-debug.py --against origin/main` on the Mac confirms that `Monitor::new`
makes the same allocation with size 112 instead of 96. The extra bytes pay
for visibility into the connection limits, not for a socket permit allocation.

The x86 spawn increase of 16 self instructions is entirely in
`Output::poll` (`executor_output.rs:50`); no other function grew in that
profile. The executor, cleanup and delivery source is unchanged from the
recorded window and Cargo resolves only `internals` and `test-clock` on the
fixture's `ritsu` dependency. The Mac release IR for the same monomorphization
is unchanged against main; that does not identify the particular x86 machine
instruction. A one-instruction increase on this compiled path does not
justify changing the ordering of future destruction and result publication.

The x86 WebSocket increase of 576 instructions splits into 480 in
`Outbound::load_owed`, 80 in `WebSocket::flush` and 16 in `Whole::poll_flush`,
with unchanged RMW and allocation counts. All are part of the bounded flush
path. The [fast-exit trial](https://github.com/mkusaka/ritsu/actions/runs/53309008029)
avoids reloading after a successful flush probe with no queued work. In
three x86 windows it changed 49,682 to 48,978 instructions, below the old
49,106 limit, without changing any other unit. On ARM64 the range was
50,253–50,257 instructions versus 50,813, and 109–110 RMWs versus 109, inside
the recorded report-only RMW band. The stalled and split paths retain the
two-chunk guard. Both liveness regressions passed and the outbound proof
verified 209 items with zero errors; the local negative-control suite timed
out after rejecting eight wrong rules. The extra exit is pinned to an empty
outgoing queue. Adopt the fast exit without raising the WebSocket limit.

[Qualification 53308419455](https://github.com/mkusaka/ritsu/actions/runs/53308419455)
recorded the pre-fast-exit revision on four distinct boots per architecture.
The local `record --update --reason` calls caught the planted controls and
passed 32 held-out suite runs per architecture. Only the six HTTP/1
byte rows and the x86-64 spawn instruction row were copied from those
qualified results, in separate commits with reasons and unchanged zero
tolerances. The WebSocket exit has its own paired screen and retains its
existing ceiling. The final integrated revision still needs full Checks.

## 2027-01-03 — Remove the listener book flag's configuration padding

The evening [hosted count screen](https://github.com/mkusaka/ritsu/actions/runs/53312378235)
at `9cd2b223` measured 128 extra requested bytes per 16 connections in each
H1 first-request window, with unchanged allocation counts. One x86-64 and two
ARM64 receipts agreed across all 11 launches per host, with no other deny miss.
The equivalent macOS release IR shows the configuration allocation grows from
256 to 264 B. The extra bytes also affect standalone
connections that never use the book. Select registration statically at the two
listener call sites instead, leaving public methods and the registration policy
unchanged. The macOS allocation returns to 256 B with the original 1,392 B
fixture future. The linked book proof and nested manual-connection regression
cover that boundary; socket-seat ownership is unchanged. Do not raise a ceiling
for this padding or tighten a ceiling from these diagnostic changes. Next: check the repaired
revision in full Checks, including the Linux budgets.



## 2027-01-03 — Select the sleep floor for candidate 3

Candidate 3 takes the fixed-clock cost gate and related source and memory
checks from `30b2aa37`, and only `39c8cbef` from the sleep-floor lane. In
that lane's recorded comparison, sleep calls fell to 2.108 / 2.104 per
sleep, below 2.7, and serial CPU fell to a third of base. The 100-sleeper
x86-64 CPU at 1.152× base and a 105.088 µs serial p99 window remain open.
On the merged candidate the blocked-callback regression passed; with the
old coverage predicate it failed (exit 101, deadline still pending). The
lookout and timer Loom fixtures passed within their stated test bounds.
These tests do not measure latency or prove that a callback returns.

[Accepted TCP seats](core-park-proof.md#accepted-connection-seats) now
follow a readiness registration in the prototype. The socket tests check
denial and both drop orders; the registration-error test checks a single
release. The source link connects those owners to the readiness boundary
without extending the modeled lock theorem to Rust's `Arc` or teardown.
The [burst-gap overlap plan](sleep-gate.md#candidate-3-decision-and-burst-merge-plan)
is for later review, not a merged result. Re-run the public gate with the
fixed clock and carry the alarm semantics to the public adapter before
any replacement claim.

## 2027-01-03 — Port the selected alarm path to the public rehearsal

The [parity inventory](candidate-3-sleep-parity.md) lists the shared sleep
rules and remaining adapter differences. The flipped public regression
failed with the previous predicate and passed with committed-wait cover.
The standalone branch imports only the additional tests and diagnostic
record from `a7f2c7c1`. Neither rejected notification trial nor the
burst-gap package enters production. Run the Linux count windows next:
public sleep and HTTP have not passed their ceilings after the port.

[Fixed-clock Checks](candidate-3-public-costs.md#fixed-clock-checks-owner-disposition)
attribute the timer-free local file overhead separately from the +2 RMWs
of entering and leaving the local owner. Skip only the unneeded alarm
lock. The public lifecycle test now waits for the detached job's seat
rather than treating its destructor notice as a receipt for the seat;
the memory fixture checks the single submitted-future allocation already
observed on Linux. The cost references and limits are unchanged.

## 2027-01-02 — Keep the shared candidate base, not the two wake changes

Decision 0539 accepts `39c8cbef` only as the [candidate base](sleep-gate.md#candidate-base-only).
[Run 53303791574](sleep-wakes.md#paired-results) at `82d0e897` completed
all 900 independent rows, including 120,000 held observations. Nine jobs
passed; ARM host 4 failed (exit 1) on one unmapped zero-result WAKE. Keep
its independent timing, reject that attribution trace. Reproduce with
`python3 perf/sleep_offers_report.py results` on the downloaded artifacts.
Neither timer-batch offers nor signalling outside the gate halved futex
calls. No production change. Can we avoid competing for the park gate
without dropping the handoff of the next deadline?

Local candidate `call_loom` and `lookout_park` tests passed (7 + 23,
including planted failures); Verus checked 28 lookout obligations and
rejected 18 mutations. These are bounded races and a gate proof, not a
proof of the disposable builds or elapsed help time. The [first full
Checks](https://github.com/mkusaka/ritsu/actions/runs/53303796376) rejected
an unused initial attendance obligation in the new test (stable and
features, exit 101). The fixture now checks that no sleeper was present and
the first obligation was consumed. Targeted Clippy with warnings denied and
both test targets passed again, exit 0.

## 2027-01-03 — Triage the candidate 3 full Checks

The first two public syscall ceilings passed at `99869c71` in [Checks
53328176568](https://github.com/mkusaka/ritsu/actions/runs/53328176568):
2.11/2.7 calls per sleep and 3.24/6.8 per HTTP request. The [cost
readout](candidate-3-public-costs.md#fixed-clock-checks-owner-disposition)
records the remaining denies and the new source cuts; no threshold changed.

| Old failed job | Cause and disposition |
| --- | --- |
| Base deterministic x86 costs | TLS +224 instructions per 16, +0.16%; still exceeds the recorded exact limit. The planned +2% owner policy is not in this change. |
| Base quick | `ae07510a` records the separate seat-aware native accept adapters. Local similarity: 31 pairs, none unexplained. |
| Base and public miri-proto | The refused-seat unit started a process fallback thread. `853ea328` scopes it to a local driver; `e204c1a7` carries it into public. The targeted Linux Miri test passed under both borrow models on both branches. |
| Public quick | Imports `ae07510a` and adds the distinct native constructor pair exposed by the alarm port. Local similarity: 162 pairs, none unexplained. |
| Public stable/Ohm, features, uring, Windows | `bf9c9e72` fixes the old clone lints and waits for a detached seat in the lifecycle fixture. Additional room/test clones are removed in this follow-up. The targeted lifecycle tests and stable lint builds, including portable Windows and Linux uring, passed locally; this is not a native uring run. |
| Public liveness/library proofs | Relink the public timer delivery and HTTP accepted-seat cuts to the moving source, preserving the reordered-delivery and dropped-owner controls. |
| Public memory assertions, both architectures | `bf9c9e72` updates the single submitted-future inventory but leaves H1 exposed to a cold worker after warm-up. The H1 fixture now stays on one worker for scratch and Date reuse. A local debug run passed with exactly five H1 calls; repeated runs also exposed an unrelated OS thread-startup allocation in the process-wide spawn window. |
| Public deterministic costs, both architectures | Keep and attribute the owner reference pair. Share virtual and real timer storage; replay fixed-clock H1 bytes. See the cost readout for exact historical denials. |
| Public counts | Sleep and HTTP syscalls passed; allocation and accepted-connection counts still failed. Retain a small waiter buffer and defer only uncharged accept registration. Replay the unchanged Linux windows before claiming an improvement. |

The new waiter and accept tests exercise storage and registration, not
an end-to-end progress bound. The next open question is whether the
exact Linux replay clears the remaining allocations without shifting
cost to a different connection path.

## 2027-01-03 — Drive the H2 response while testing head release

In [Checks 53331847028](https://github.com/mkusaka/ritsu/actions/runs/53331847028)
at `853ea328`, the H2 head-release test timed out after the expected
handler panic. It joined a responding handler while the in-memory driver
was stopped. The handler cannot return until its terminal response is
flushed. The fixture now samples its five head charges before releasing
handlers, and pumps the wire while polling the response join. Holding the
response until after the prior driver's turn deterministically reproduced
`Elapsed` with the blocking join under Ohm; the repaired acceptance suite
passed all 83 tests. No production scheduling or protocol rule changed.
The separate TLS instruction denial was +0.16%, below the owner's planned
2% margin; this branch does not change the gate.

In the public [Linux count replay](candidate-3-public-costs.md#public-repair-count-replay),
uncharged accept and H1 request allocations passed after `8eeaa30b`.
Charged connection setup still exceeded the allocation limit by 0.820.
A disposable macOS census removed exactly one open allocation by inlining
promoted waiter storage, but that also enlarged the ordinary source table.
Keep the experiment out of the candidate. The x86 release memory gate saw
one separate 13-byte runtime thread-start allocation; do not add it to the
per-spawn allowance or silently discard it.

## 2027-01-03 — Hand off service before a second callback can block

[Decision 0763 and reproduction](audit-candidate-3.md#repair-and-checks): six native
failures on the old runtime, six passes on both repaired cores combined. Public library
and alarm tests passed (200 + 4), candidate library and lookout tests passed (122 + 17).
Shuttle caught the planted rule; Loom checks the gated race. `scripts/duty-proof.py`
rejected 48 mutations and `scripts/premise-links.py watch help-claim` verified 66 + 8
items. [Neither proves callback attendance](core-park-proof.md#attendance-across-callbacks).
Assume SC ordering, service of calls and kernel delivery. Local macOS medians were
1.132 / 1.154 calls per public / prototype sleep and 5.334 per HTTP request. Do Linux
counts on the combined candidate stay within the same ceilings?

The [seat and census follow-up](candidate-3-public-costs.md#public-repair-count-replay)
keeps the seat inline without enlarging ordinary sources. On macOS the
connection census median fell to 10.325 across three runs, with both
request widths still at 5.000. The startup receipt separated the lookout
allocation from eight passing release spawn censuses. Native alarm and
seat cases, the readiness proof and source controls, Windows cross-target
Clippy, and the sequential Kani task-pin controls passed locally. Kani's
no-worker guard is only in the checker; it does not establish the runtime
post-poll attendance property. The hosted fixed-clock gate for `8eeaa30b`
lost a job to an apt 404. Linux counts and costs on the new tip remain due.

## 2027-01-03 — Strengthen the attendance guards

Merge `67d47075` and replay the late-lookout order on both shared adapters.
The [audit follow-up](audit-candidate-3.md#guard-follow-up) records the
planted public source deletions, ungated Loom fence control and Shuttle
controls at delivery, poll, retirement, and lookout callback entry. The
native retired-scope and shutdown tests cover blocking destructors and
shutdown after callbacks return, not every overlap with a nonblocking
look or all exit schedules. No runtime rule changed.

## 2027-01-03 — Advisory function budgets from operation windows

The [function-budget table](zero-cost-checks.md#function-budgets-in-the-same-window)
records five promises at warn. Ten launches on each architecture from the
[fixed-clock qualification](https://github.com/mkusaka/ritsu/actions/runs/53290798414)
replayed the five seed observations without a miss (50 verdicts per
architecture). Those are historical self counts or zero whole-window bounds,
not fresh call-arc qualification. The operation limits did not change.

The local Python tests cover masked costs and uncertainty in measure/check,
crossing and disappearing generic matches, compressed Callgrind arcs and
incomplete syscall stacks. `python3 scripts/test-ir-debug.py` independently
finds the inlined allocator under the surviving owner. These are executable
controls and compiler-artifact tests, not a runtime proof. The first
[hosted probe](https://github.com/mkusaka/ritsu/actions/runs/53307015276)
showed that the installed ARM64 strace lacks stack support. The collector now
keeps the original syscall trace there and uses whole-window bounds rather
than guessing a caller. Both release control binaries also completed on the
local ARM64 Mac with exactly 16 allocations and 128 requested bytes, but
that run cannot attribute Linux counts. Fresh Linux control and preparation
cost evidence comes from the two-runner `function_budgets` dispatch; the
historical replay does not establish it. Next: check that evidence and look
for a real escaped regression before proposing deny.

The [first native qualification](https://github.com/mkusaka/ritsu/actions/runs/53309511333)
failed the masked allocation control on both Linux architectures. Its window
had 16 native allocations but the analyzer could not reconcile Callgrind
`calls=` with the meter: the arc counter can include calls made with
collection off. ARM64 also returned `inconclusive` on three advisory rows
in all ten repeats when they used the inclusive graph. The old prep maxima
were 1.868 s on x86-64 and 0.133 s on ARM64. These are timing observations,
not a passing qualification.

The repair uses collected instructions at identified Rust allocator call
sites and reconciles them with the existing meter. It removes inclusive
splitting, per-function bytes and syscall stacks. All 50 narrow-policy
verdicts on each archived host now pass using only the recorded self costs
and whole-window zero bounds. The fresh dispatch adds a pre-window call at
the planted allocator site and requires all ten rounds to pass on both
architectures with at most 20 s of preparation plus evaluation per round.
The five limits stay advisory and unchanged in value.

## 2027-01-03 — Rank locks by time spent waiting

`cargo +stable test --locked -p ritsu-core-proto --features runtime-debug --test debug_locks --test runtime_debug` exercised real locks on the moving core. The planted waiter exceeded 60 ms, the 1,200-take lock stayed below it, and the report showed the holder and await lines and one reversed order. The clean run had no application contention, hold across await or inversion. The tests assume successful polls and releases reach the observation hooks; the data is not a wait-for graph or a lock protocol proof.

`bash scripts/same-code.sh 4a93cf34 proto` matched 268,721 normalized feature-off instructions and 6,685 symbols. The default fixture matched 157,413 instruction lines and 2,686 symbols. Feature-on Clippy, the atomic inventory, FIFO and observer source mutations, and the native channel, duty and gap-close proof controls passed. The lock instrumentation has no authority over admission; transfer and release still use the same cuts.

The single status read of the prior paced screen found it queued. On macOS the local recorder-only/lock-on ratios were 1.087×/1.027× for echo and 1.006×/1.117× for HTTP, both inconclusive because the client missed slots; HTTP also missed the duplicate limit. Next: read the paired Linux arm with and without locks on three valid hosts per architecture and workload. Keep the separate lock switch in the meantime.

## 2027-01-03 — Night: bounded replies, advisory budgets and lock reports

The bounded-replies x86-64 gate attributed broadcast's +15 instructions to
executor `with_budget` and test-clock TLS code. Notify's +355 net instructions
came from different B-tree helper, polling, and executor code generation; the
bounded-replies branch did not change those runtime bodies. The H1 +384 B in
each first-request cell was the evening's 256 B monitor charge and 128 B of
configuration padding per 16 connections, already accounted for and removed,
respectively, on main. The WebSocket +3,227 instructions and +260 RMWs were
mostly the test-clock `now` calls; the map also showed the old extra bounded
load that evening removed. Ready input no longer starts a timer for a complete
message and ready output arms no stall timer. An unfinished message keeps its
first timestamp across waits and continuations. The ready-path change does not
move the cap or remove the bounded flush or its checkpoints. Confirm costs at
the integrated Linux revision before recording any operation-wide increases.

The [function-budget qualification](https://github.com/mkusaka/ritsu/actions/runs/53315553946)
bounded extra work at 0.056 s on x86-64 and 0.123 s on ARM64, below 20 s.
The five budgets are advisory and cover only the named collected work. The
[runtime-debug Checks receipt](https://github.com/mkusaka/ritsu/actions/runs/53316255086)
showed one Ohm failure in the guard layout test. Its bound now includes the
16-byte hold token only with `runtime-debug`; the ordinary bound and address
stability checks remain. The separate lock switch stays opt-in until its cost
qualifies.

[Partial hosted counts](https://github.com/mkusaka/ritsu/actions/runs/53320437683)
of `ea309857`: one x86-64 and three ARM64 receipts matched the H1 byte gates.
On x86-64, broadcast counted 9,501 instructions, notify 13,774, and the
WebSocket window 34,885 instructions and 44 RMWs, all below their ceilings.
The new H2 stream miss (72,446 vs 71,984 instructions) was +480 in generic
result drop glue, offset by −18 elsewhere. The fixture now binds and drops
the already validated head explicitly inside the same window instead of
dropping the generic action-and-fields tuple. Its stream/response checks,
workload, and ceiling stay in place. Next: validate that shape in full Checks
on the final head; do not record new operation limits from partial receipts.

## 2027-01-03 — Preserve pending-write order and requalify night counts

[Checks 53322120906](https://github.com/mkusaka/ritsu/actions/runs/53322120906)
found an x86-64 H2 miss of 142 instructions per 16 streams, a Stable failure
for verifier-only executable lock switches, and an Ohm write-order failure.
An untimed write probe discarded its pending future, so the timed fallback
polled a replacement in the same turn and could complete before the timer
ever owned its observer. The first pending poll now arms the timer for that
same operation; the successful step still commits before retiring the outer
timer. Lock recording is selected by ordinary features, not by the verifier.
The observer test and its wire assertion were not changed.

[Hosted counts 53323965502](https://github.com/mkusaka/ritsu/actions/runs/53323965502)
at `af93be46` used four boots and 32 held-out launches per architecture. The
planted controls triggered and the new counts repeated. The recorder job
stopped because limit increases need an explicit reason. WebSocket stayed
within budget at 38,830 instructions and 44 RMWs per 16 messages on x86-64.
Keep the fixture, runtime behavior, and zero tolerances. Adopt only these
three x86-64 instruction values per 16 operations:

| Window | Old → new | Executed source and reason |
| --- | ---: | --- |
| `broadcast` | 9,622 → 9,654 | All +32 are in [`with_budget`](../crates/ritsu/src/coop.rs#L68) around the executor poll; the fan-out path did not grow. Keep the cooperative budget and wake order. |
| `notify` | 14,643 → 14,903 | The same [`Notified::poll`](../crates/ritsu/src/primitives/signals.rs#L99) consumes the same grant; the map shifts instructions from subscribe/extract/credit bodies into B-tree `insert_entry`, `remove_kv`, iterator `next` and the poll wrappers. Keep the existing wait and grant order rather than changing it for compiler outlining. |
| `h2-stream` | 71,984 → 72,128 | All +144 are in [`H2::stream`](../perf/connmem/src/cost_gate.rs#L166), nine per request; `Streams::receive`, codec calls and allocation counts match. Keep decoding, dropping the decoded head, and checking and committing the full response in the same window. |

The function map localizes executed work to these source bodies; it does not
prove why LLVM chose its particular instruction sequence. No fixture or
production HTTP/2 source was changed in this repair. The other recorded and
advisory rows are untouched.

## 2027-01-04 — Keep an exact instruction reference without failing on small drift

Decision 0641 keeps the reference fixed, warns on any growth, and denies
above 2%. Replayed six archived instruction observations through the check:
five code-generation cases now warn, including notify at +1.78%; the real
WebSocket clock regression still denies at +6.57%. Restored the four older
x86-64 reference values and their function maps; the H2 drop-glue spike was
not recorded. [All four planted faults](zero-cost-checks.md#instruction-warnings-and-the-2-denial-threshold)
still deny on their non-instruction counters. The same archived night
qualification still checks 32 silent held-outs per architecture under the
unchanged calibration rule. Synthetic +1% instruction-only controls warn;
they are not native counts. Next: watch for recurring warnings without moving
the reference and require a qualified reason before any future increase.

Merged the task-recorder price table and the empty lock-lookup repair; the
[rerun](https://github.com/mkusaka/ritsu/actions/runs/53324240996) was in
progress at its single status read. Imported the
[rejected burst package report](tokio-burst-gap.md#serialized-retry-pilot),
not its queue, idle, or waker code.

## 2027-01-04 — Repair the night failures on morning

Night [53322120906](https://github.com/mkusaka/ritsu/actions/runs/53322120906)
also failed `suites / counts`: job `165133374560` measured 1.958 allocations
and 19,592.668 requested bytes per 10 KiB echo. This was omitted from the
initial report. Both that run and
[53326668768](https://github.com/mkusaka/ritsu/actions/runs/53326668768) hit
the same buffer bug: cancelling the first read left a zero-length vector,
and the timed retry treated it as a short completed read and discarded its
capacity. The latter run also exceeded the idle WebSocket limit at 2619.840 B
per connection after the write-order repair increased the echo task frame.

Keep capacity after an empty cancelled read, not after a short completed
read. A new test polls two cancelled reads over one large buffer. Borrow the
pinned step from the deferred timer state, share the output wait, and keep
single output polls from storing a pump across suspension. The native macOS
release smoke changed the 10 KiB echo from 1.978 allocations / 19,782.820 B to
1 / 10,000 B, and idle live bytes from 3076.160 to 2933.440 per connection.
The repaired task is 1984 B in the macOS compiler layout. These readings
reproduce the extra allocation and show the frame reduction, not a Linux
limit verdict. Use the baseline workflow's `counts_only` input to run the
unchanged `scripts/check.sh counts` on x86-64 Linux before full Checks.

The other failure on `53326668768` was the macOS defect-lint wall deadline,
not a finding. Skip valid punctuation and branches with no candidate while
retaining syntax checks on erroneous subtrees, including missing punctuation.
The exact CI command with the unchanged five-second cap passed three times
on macOS (scan wall time 1.80–2.32 s). Next: check Linux counts and dispatch
only the morning train.

## 2027-01-03 — Price the recorder on paced Linux bursts

The [paired CPU verdict](runtime-debug.md#paced-linux-verdict-at-105) retains all 24 valid task-only cells from `53306137001` and all 46 valid lock-era cells from `53316250077`. Full recording missed all four workload/architecture groups in both screens. One-in-ten passed the first screen; in the repeat, ARM64 HTTP recorded a valid 1.0525× miss and one sampled ARM64 echo host had 9.48% duplicate drift. Full recording plus locks cost 1.1651–1.1777× on ARM64 HTTP. Use the sampled recorder with locks off for targeted diagnosis and keep recording off when the 1.05× ceiling is required.

Release IR located the separate event clocks and serialized ring writes. A local macOS `prof-assert` HTTP capture showed mutex-wait samples under the shared application suspension check, but is neither a paired attribution nor a Linux CPU percentage. The one repair skips that lookup when a task's upper bound on observed holds is zero. The stopped-clock test carries a hold across workers, clears a stale hint after a foreign release and proves an empty poll completes while the tracker is locked. The planted and clean runtime controls and Clippy passed. `bash scripts/same-code.sh 6a8bfff7 proto` matched 268,731 normalized instruction lines and 6,685 symbols. These tests cover the observer path and feature-off build, not Linux timing. The [paired rerun](https://github.com/mkusaka/ritsu/actions/runs/53324240996) at `e79f9275` had 48 valid comparisons but no profile met the 5% CPU rule on both architectures and both workloads. Sampled ARM64 HTTP passed one of three hosts with or without locks and peaked at 1.0655× without and 1.0880× with them. Keep one-in-ten with locks off for diagnosis only.

## 2027-01-04 — The HTTP/1.1 peer row clears the CPU rule

The [paired screen and line counts](one-server.md#the-peer-row-design-passes-the-paired-screen)
qualify `b7ae7b98` against `bbcf284b`, closing decision 0612: all 16 timing
checks pass, with CPU at most 1.006 and p99 at most 1.005. Replaying the 50 raw
host artifacts through `perf/http1_screen.py judge --handler-book` gives the
same verdict. The two separate Callgrind jobs reduced book-attributed self
instructions from 216.469 to 32 on x86-64 and 200.469 to 28 on ARM64; the new
builds acquire no book mutex on the request path. The x86-64 SC fence still
executes one locked instruction. The Apple ARM64 driver layout and peer row
save 24 requested bytes before allocator rounding, not measured Linux RSS.

The linked Verus row proof checks ownership, publication and retirement with
stale, wrong-row and missing-report controls; it trusts the atomic steps and
Rust drop order. The local listener and handover tests cover selected
schedules only. On macOS ARM64, release `perf/baseline` `counts http` on the
merge against `c8ae8745` measured 64 fewer live bytes per idle connection but
16 more requested bytes per reply for both head sizes, and approximately one
more allocation per open (16.830 → 17.825). These are local observations, not
fixed Linux limits. The next train must check the exact merge's Linux counts;
the `serve` line receipts and the macOS comparison qualify no limit decrease.

## 2027-01-03 — Backfill the performance and tooling trial index

The [trial board](trials/README.md) and [earlier history](trials/history.md)
now share one ID space. The reconciliation counts the numbered decisions
separately from attempts; the dated rounds link legacy reports and pin
branch-only receipts. `python3 scripts/decisions.py` checks both indexes, and
`python3 scripts/test-decisions.py` covers a duplicate ID across them and a
trial page linked only from history. These checks validate the index, not the
underlying performance results.

The HTTP/2 batching [exact screen](trials/h2-ready-batch.md) found no count
growth on either architecture after the split frame header was completed in
the wire page. That is a paired count observation on one host per architecture,
not a timing or adoption verdict. Next: time the repaired batch on the new
core before trying the combined payload/header read.

## 2027-01-04 — A delayed demo log write is not a dropped line

[The failed demo-4 job](https://github.com/mkusaka/ritsu/actions/runs/53330561596/job/165160219757)
finished the 300-second phase and failed the idle check at 304.85 s:
`demo_log_dropped_total` was one, not a request failure or a 5xx count.
The [kept server log](https://github.com/mkusaka/ritsu/actions/runs/53330561596/artifacts/18479840307)
has 2,132,944 intact lines. All 1,421,835 request IDs are present,
and all 709,997 successful PUTs reconcile one-for-one with their hook
records. There is no missing request to identify. Four successful PUTs
(run `6b39314c`, requests `907076` and `907078`–`907080`) took about 5.42 s.
This shows slow progress, not which logger wait expired. The aggregate counter does not identify an
individual write or distinguish a queue rejection from a writer failure.
The same mixed-load test ran and passed at main `60c7d039` in `53315372479`,
and in `53326668768` (`d2bf440e`) and `53322120906`.

The logger has had a five-second batch timeout since `ad1076bf`, with no
change to the logger or stdio write path in this train. Its timeout drops
the async waiter, not an already submitted blocking write, but counts it
as lost even if stderr already has the bytes. The stopped-clock model
commits a line, withholds acknowledgment past five seconds, and gets the
same one-versus-zero assertion with the old code (exit 101). That is an
older application defect consistent with the complete request and hook log;
the artifact cannot independently prove which branch incremented the
counter, and does not implicate the HTTP or WebSocket timeout changes.

Wait for the actual write result while serving. Queue capacity and
rejection accounting are unchanged. `server::run` still closes the log
queue and bounds runtime drain by the original service deadline plus
`STRAGGLERS`; a pending writer is cancelled at shutdown, and the runtime
never joins shared blocking stdio jobs. The stopped-clock test and all 15
service tests pass. Keep the mixed-load assertions and repeat the 300-second
screen in the dedicated demo workflow, not as an explanation of the failure.
The [300-second confirmation](https://github.com/mkusaka/ritsu/actions/runs/53334700472)
passed before the merge.

## 2027-01-04 — Accept the line-attributed code generation counts

[Run 53334367010](https://github.com/mkusaka/ritsu/actions/runs/53334367010)
counts 16 operations with the same x86-64 host and official Rust 1.101.0.
The two nonbuilding intermediates carry only the recorded WebSocket
borrow-scope repair; their artifact directories include the overlay patch.
The last stage replays the fault on the diagnostic head.

| Revision | Echo instructions | Notify instructions |
| --- | ---: | ---: |
| Main `60c7d039` | 3,966 | 14,643 |
| Bounded replies `de3516b3` plus borrow-scope overlay | 3,941 | 15,007 |
| Function budgets `0ee96761` plus borrow-scope overlay | 3,941 | 15,007 |
| Runtime-debug `478ec010`, feature off | 3,941 | 15,007 |
| Night `d2bf440e` | 3,949 | 14,903 |
| Recorder update `2dea81b4`, feature off | 3,949 | 14,903 |
| Morning repair `c8ae8745` and diagnostic head `d0ff1837` | 4,096 | 15,001 |

The archived function maps and IR attribute echo's growth against main to
+147 in [cooperative polling](../crates/ritsu/src/coop.rs#L68-L78) and +27 in
[the window wrapper](../perf/connmem/src/cost_gate.rs#L190-L193), offset by
−44 in the clock and owner wrappers. Notify's growth is in the lowering of
[`Notified::poll`](../crates/ritsu/src/primitives/signals.rs#L99-L102),
[grant subscription](../crates/ritsu/src/primitives/grant_steps.rs#L21),
[credit polling](../crates/ritsu/src/primitives/credit_steps.rs#L57),
[wait extraction](../crates/ritsu/src/primitives/wait_steps.rs#L155), and their
B-tree and executor bodies. Both runtime-debug merges left the counted
feature-off windows unchanged. RMWs, allocations, bytes, and syscalls agree
across the lineage; the changed instructions are code generation, not extra
semantic work. H2's +142 (+0.2%) is still a warning.

Used `record --update --reason` on the four-host-per-architecture receipts
from [run 53333156979](https://github.com/mkusaka/ritsu/actions/runs/53333156979).
All four controls and 32 held-outs per architecture checked. Retained only
`echo-script` and `notify` instruction rows and the matching x86-64 function
maps. No tolerance, fixture, other ledger row or denial rule changed. Next:
replay the Linux counts on this train and dispatch one full Checks.

## 2027-01-04 — Merge the morning train into the public rehearsal

Import `44b3fd8e`, retaining the candidate attendance protocol and the
morning bounded replies, debug locks and cost ledger. The public remote
allocation probe now waits for the lookout's startup receipt before its
process-wide measurement. Its exact 256 submissions and zero-cost abort
handle split assertions are unchanged. The liveness failure was a stale
`Driver::deliver` projection after adding the attendance check, not the
reported rejection of a planted actor mutation. The relink and the
changed-batch negative control passed in the local liveness suite.

The [rejudged hosted receipts](candidate-3-public-costs.md#rejudge-the-hosted-receipts-under-the-morning-rule)
show 19 exact RMW denies and five instruction denies on x86-64. The old
job recovered after the apt 404 and did run the gate. Update apt before
installing the instrumentation, preserve all adopted limits, and remeasure
the merged revision instead of transferring the old receipts.

## 2027-01-04 — Calibrate protocol placements without the candidate

`chore/qualification-main` starts at the morning integration `d0ff1837` and
changes no product crates. The candidate-specific adoption judge and its
layout fixtures stay on the candidate-based branch. The portable judge
passed the equal-repeat, plant, missing-host and narrow-placement controls.
The local H1 smoke checked 12 replies across three fresh processes, the
HTTP/2 fixture verified the close barrier, and the local quick suites passed.
These are fixture and replay checks, not hosted performance evidence.

[Run 53340383167](https://github.com/mkusaka/ritsu/actions/runs/53340383167)
uses `cc7f1631` and eight free jobs for the [39 control cells](trials/protocol-control-headroom.md).
No full Checks or candidate measurement was dispatched. The replay trusts
host topology and the executable receipts; a narrow placement cannot pass
for a wide one. Next: review the completed artifacts once and leave any
unfit or missing cell open.

## 2027-01-04 — Close the handler-book allocation check on noon

The [hosted comparison and source attribution](one-server.md#exact-allocation-follow-up-on-the-noon-train)
found the listener cost in the book, not the morning train, on x86-64 and
ARM64. Keep the independently owned driver row and the request's lifetime
marker across the handler await. Specialize standalone H1 to use no marker;
all six fixed-window checks passed three rounds per architecture at the
unchanged limits, with 128 fewer requested bytes per 16 replies than morning.
The listener still spends one more allocation per open and 16 requested
bytes per reply while retaining 64 fewer idle bytes per connection.

The listener tests cover selected schedules; the linked handler-book module
checks state transitions and rejects the planted wrong rules. The allocation
attribution uses release IR and the hosted counts, not an OS allocator or RSS
proof. The earlier native CPU verdict stays attached to its measured commit.
Next: full Checks on the combined train after morning lands.


## 2027-01-04 — One protocol placement clears the free calibration

The [39-cell readout](trials/protocol-control-headroom.md#round-1-2027-01-04) replays
all eight artifacts from run 53340383167. Only ARM64 paced WSS/1 MiB download
passes: 37 common rounds across four hosts, 12.5% peak client occupancy and
all planted losses rejected. The 38 remaining cells lack the required
physical placement. The closed samples are saturation scouts; x64 paced
was not measured. Present/Tokio ratios are calibration, not adoption evidence.

A paired bootstrap with the recorded invalid rounds estimates that 36.22%
of 15-host screens retain enough eligible hosts; it does not establish a
90%-detected loss unconditionally. It trusts the four recorded hosts as a
pool and does not price new binaries. The [Stage 2 checklist](task-core-swap-checks.md#stage-2-checklist-the-calibrated-protocol-slice)
keeps the original limits. [Run 53343721506](https://github.com/mkusaka/ritsu/actions/runs/53343721506)
was dispatched once with four free ARM64 jobs and no candidate. Next: check
whether it preserves the isolated pacer path without repeating the unfit
placements.

## 2027-01-04 — Separate protocol cost and tail from sustained rate

[Round 2](trials/protocol-control-headroom.md#round-2-2027-01-04) fixes
four representative loads before the free controls-only dispatch. The
[old/new table](task-core-swap-checks.md#split-protocol-decision)
is a proposal, not a change to the gate. `python3 perf/test_protocol_controls.py`
checks duplicate, loss and invalid-input replays. Two Rust fixture tests and
48 smoke replies passed; the local 150 ms pause was detected but even the
unpaused peer missed the launch cut. These are tests, not performance or
proof results. The hosted test trusts guest CPU topology, scheduler clocks
and receipt identity. Next: can all four hosts per architecture deliver the
fixed load, and which ARM64 cells actually saturate the server first?

## 2027-01-04 — Keep the HTTP listener below its open-allocation ceiling

The [paired listener census](trials/handler-peer-row.md#round-8-2027-01-04) on
hosted x86-64 and ARM64 measured 10.325 allocations per open against the
unchanged 10.5 limit, 3,106.960 requested bytes per open, and 8 fewer idle
bytes. Direct submission shares the runtime's existing task box; the seat
keeps one driver handle while the listener still owns its reference to the
peer row. The served book line tables agree after excluding the controller's
changing PID. The focused proof linked both owners to the same row and
rejected the planted wrong transitions; it still trusts Rust drop order and
atomic ordering, not timing.

[Full Checks 53344237065](https://github.com/mkusaka/ritsu/actions/runs/53344237065)
denied the open allocation count and two served reply-byte totals, reported
an items-after-test-module lint, and denied x86-64 `notify` at 15,519
instructions per window. Record only the two accepted reply-byte totals;
leave the open and idle limits alone. Move the handler test module to the
end of its file. Inlining the unchanged credit transition returned x86-64
`notify` to 14,025 instructions with 264 RMWs, one allocation and 368 bytes,
without raising a fixed-window limit. Both hosted counts suites and
fixed-window checks passed in [run 53346056699](https://github.com/mkusaka/ritsu/actions/runs/53346056699).
The four legacy instruction ceilings remain x86-64-only; ARM64 reports those
counts separately. Next: qualify the combined train with full Checks.

## 2027-01-04 — Qualify fixed HTTP/1.1 response fields

The [hosted readout](trials/h1-content-type.md#round-4-2027-01-04) uses the
original judge: 42 passes, no misses or undecided cells. Windowed text used
0.981× CPU/reply on both architectures. Both hosted warmed heap fixtures
observed four allocations and 1,354 requested bytes; the matched local idle
census was unchanged. ARM64 Callgrind shows fewer text instructions in both
depths. These measurements qualify the screened revision, not the combined
train. The targeted framing proof checks the packed view and the source
projection; it does not establish an execution cost. Next: qualify the
combined train while retaining its existing listener-byte and idle ceilings.

## 2027-01-04 — Only ARM64 WSS download capacity clears the split calibration

[Round 2](trials/protocol-control-headroom.md#round-2-2027-01-04) replays
all eight artifacts from run 53345693753 with `perf/protocol_controls.py`.
All 64 eligible plants were rejected, but 11 of 12 measured cells lacked
four usable hosts. The resampling model trusts four hosts per architecture,
not future fleet stability. [Decision 0677](task-core-swap-checks.md#split-protocol-decision)
requires calibration for every vote and assigns the omitted combinations.
Next: one longer-window controls repair, then larger hosts for remaining
cells subject to approval. No candidate, paid run or switch authorized.

## 2027-01-04 — Bound the approved paid replacement reservation

[Decision 0678](multicore.md#paid-replacement-qualification) fixes three
ARM64 and three x64 reservations, at most 255 machine-minutes. Only the
free plan job can authorize them. Local receipt fixtures rejected missing
IDs, another candidate SHA, a red run or job, non-free placement and an
oversized request without publishing a paid matrix. The gate trusts the
checked-in review for coverage and uses GitHub for run identity and status;
green status alone cannot establish a measurement verdict.

The dry plan priced the six jobs at about $2.10, capped at $5.63 at the
reference rates. No paid run, candidate measurement or full Checks was
dispatched. Next: finish and review the free stages on one exact candidate
before publishing any passing inventory.

## 2027-01-05 — Assemble the first train after noon

From noon `647cd1af`, integrate the adopted [fixed HTTP/1.1 fields](trials/h1-content-type.md)
at `b26e773d` and the qualification harness and paid gate at `f83248b1`.
The [repair calibration](https://github.com/mkusaka/ritsu/actions/runs/53349564188)
has no verdict in this train; it does not authorize paid qualification by itself.

Import [ARM64 burst rounds four and five](tokio-burst-gap.md#round-five-fewer-visits-still-over-budget)
and [delayed rescue](trials/delayed-rescue.md) from `31f5c17a` as documentation
only. The paired N2 screen rejected both visit cuts at the existing CPU limit;
Shuttle checks support the recheck boundaries but do not measure CPU or
prove OS service. Delayed rescue remains an archive-based prediction, not
a built or timed arm. The collectors and patches stay at the pinned branch
revision. Next: qualify the merged train and review calibration separately.



## 2027-01-04 — Keep the second-lookout regression on the adaptive path

The standalone default build in Checks 53349255152 and 53349260120 runs the
legacy watch, not the shared adaptive protocol whose callback order the test
asks for. Four CPU burners and three native runs reproduced the failure in
300 trials: 284 had two worker callbacks and 16 did not see the second entry
inside the order window. In one failure worker 1 held the event role at A1
(50 ms), worker 0 slept on its bell with no timer deadline of its own, then
worker 0 took the role and A0 (53 ms). Both called `attend_if_calling` before
callback entry, but `lookout_calling` was false; no adaptive alarm lookout was
attached. With `adaptive-lookout`, all eight traced runs reached worker A1
then lookout A0 while T (250 ms) was still pending. In the matching trace the
lookout set `lookout_calling`, notified attendance, and the worker holding the
event role returned for T while the two callbacks were still blocked.

The native fixture now explicitly selects the adaptive build and checks the
identities of both callbacks as well as their threads. The features suite
executes it without changing timing limits or retry counts. This was a wrong
test premise, not an observed missed handoff in the audited protocol. The
native runs do not prove progress under arbitrary scheduling; the existing
attendance models and wrong-rule controls retain their separate bounds.

The features compile failure came from the prototype Shuttle import: it
builds the adaptive lookout with modeled mutexes but the lock macro was
hidden. The macro now covers that configuration without using the debug
wrapper in a model. The actual library-proofs failure was the timer source
projection's direct lock spelling; the adapter still guards the same timer
store and the linked proof rejected all eight planted wrong rules. The
liveness suite itself had passed. The next open question is the exact
post-noon Linux result, including the public fixed-window cost gates.


## 2027-01-04 — Check native handoff and worker reaping on main

[GenMC smoke 53352578466](https://github.com/mkusaka/ritsu/actions/runs/53352578466)
passed two upstream tests and the `park` and `seat` IR cuts, rejecting both relaxed
controls under RC11 and IMM. The orphan CTest registration is removed before
configuration; the unresolved `spin-fmutex` count remains in the full suite.

The [handoff and lifecycle ledger](core-model-gaps.md) records 20 and 21 distinct
TLC states, Apalache safety checks through 12 steps, and one rejected fault per
history. Native, Loom and Shuttle checks exercise corresponding code, not a
refinement proof. Progress assumes delivery and worker/OS steps finish; there
is no elapsed-time or whole-runtime proof. Next: recheck the Linux queue and
attendance mappings on `exp/replacement-candidate-3` before transferring evidence.

### Replacement branch replay

With `8acbd124` and `c09f6356` merged, the replacement feature on stable
macOS passed the five native system-model cases (including the deliberately
misrouted descriptor), partial startup unwind, the Loom first-park shutdown
race and the Shuttle migration history. These are bounded replays, not a
whole-runtime proof. The Linux queue paths and full suite remain for Checks.
