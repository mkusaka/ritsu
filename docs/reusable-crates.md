# Reusable crates and tooling gaps

Keep existing crates for ordinary allocation, syscall, and storage needs.
The [paired-screen trial](paired-screen.md#consumer-replay-no-safe-replacement)
removed its standalone judge and left the existing gates intact. Keep oha
and the existing TCP client for load. For the [assertion family](#one-small-test-crate-not-seven),
share a reporting contract; only the in-process assertions look like one
small test crate, and that is not a publication decision.

## Candidates

Screened `crates/`, `perf/`, `scripts/`, and `examples/` at `706f4478`. A cut
needs two in-tree users or a concrete need outside Ritsu, a small API with no
Ritsu dependency, and the same outcomes in the existing suites, including
failure and inconclusive cases. Prefer an existing crate if it meets the
contract. The upkeep column is an estimate from the source, not a benchmark.
Versions below were refreshed against the crates.io `max_stable_version` field
and the corresponding release text on 2027-01-02; these are comparisons, not pins
for existing Ritsu dependencies. `rtrb` 0.4.1 is the highest stable version,
though the most recently published release by date was 0.3.6.

| Candidate and likely users | Existing crates and the gap | Coupling, upkeep, and recommendation |
| --- | --- | --- |
| [Instructions per operation](zero-cost-checks.md): library maintainers who want a CI ceiling rather than a noisy time budget | [Gungraun 0.20.2](https://crates.io/crates/gungraun/0.20.2) runs Callgrind and can detect regressions. Ritsu additionally uses a two-size slope to subtract fixed setup cost, with its compiler and limit table pinned. | [`baseline.py`](../perf/baseline.py) chooses each workload and normalizes counts; a crate would still need those choices and Valgrind. Use Gungraun for new instruction tests; keep only the project-specific workloads and policy here. |
| Allocation and live-byte budgets: library CI and server authors checking for retained state | [stats_alloc 0.1.10](https://crates.io/crates/stats_alloc/0.1.10) already counts process-wide allocations in `perf`. [allocation-counter 0.8.1](https://crates.io/crates/allocation-counter/0.8.1) measures one thread, including signed net bytes. Neither configuration gives both views at once, nor do the counters necessarily mean the same thing: `stats_alloc` reports reallocations separately; the [core task test](../crates/ritsu-core-proto/tests/task_cost.rs) uses the default allocate-copy-free `GlobalAlloc::realloc`. | Little runtime coupling in the counters, but changing allocator behavior can change results. Prefer those crates for their respective scopes, and retire duplicate meters after a like-for-like replay. Keep test windows, settling and limits in the callers. Do not wrap either crate under a new name. |
| [Cohort allocation census](../perf/connmem/src/count.rs): services attributing live memory to one workload despite cross-thread frees | [dhat 0.3.3](https://crates.io/crates/dhat/0.3.3) profiles the heap by allocation site and supports heap assertions; `stats_alloc` gives aggregate totals. Neither is the census's small table of caller-assigned labels and requested sizes. | One binary uses the census; the fixed 2,048-entry log, peer exclusion and reporting are experiment policy. Use dhat for site attribution. Revisit only if a second consumer needs labels rather than sites and will share validation of overflow and cross-thread attribution. |
| [Syscalls per operation](../perf/socket_calls.py): Linux I/O and runtime maintainers | [pete 0.13.0](https://crates.io/crates/pete/0.13.0) exposes `ptrace` events, not a ready-made per-operation budget. Linux `strace -f -c` plus the caller's completed-operation count is already sufficient. | The parser and process tracing are Linux-specific; budgets depend on the workload, kernel and which threads are traced. Keep `strace` and the fixture parser; do not build a tracer crate. |
| Paired A/A/B-style verdicts: benchmark authors comparing a change across changing CI hosts | [Criterion 0.8.2](https://crates.io/crates/criterion/0.8.2) is a good microbenchmark baseline tool, but does not provide a multi-host judge with duplicate controls, invalid-round accounting and loss taking precedence over missing coverage. | HTTP/1, HTTP/2 and WebSocket share the idea but do not all share a rule. The current HTTP and WebSocket screens use A/A/B/B and host medians; [readiness](../perf/paired_readiness.py) uses two arms and sign agreement. Python already runs the fixture suites. The [consumer replay](paired-screen.md#consumer-replay-no-safe-replacement) rejected the independent judge; keep the gates unchanged. |
| [Paced load generator](../perf/multicore/client.rs): authors testing tails under load without hiding coordinated omission | [oha 1.17.0](https://crates.io/crates/oha/1.17.0) offers HTTP rate limits and latency correction; use it for ordinary HTTP loads. [hdrhistogram 7.6.0](https://crates.io/crates/hdrhistogram/7.6.0) supplies mergeable histograms and correction for a known interval; prefer it to another histogram. Neither supplies the TCP echo client's distinction between queued server work and late client launches, its busiest-thread CPU fraction, or its actual arrival shape. | Scheduling and accounting currently share a Mio TCP loop, sequence-checked echo, and a text protocol consumed by the Python judge. Transport, clock, CPU accounting and end-to-end fixtures would be ongoing upkeep. The [reference probes](paired-screen.md#b-native-loopback-controls) support keeping both existing clients, not building or publishing a third. |
| [Atomic source inventory](atomic-accesses.md): maintainers reviewing changes to memory ordering | [syn 3.0.15](https://crates.io/crates/syn/3.0.15) can visit Rust syntax with spans; it does not resolve which receiver is atomic or account for unexpanded macros. | This is a lexical drift check, not a runtime instruction counter. The Python checker shares a source scanner and knows the repo's macro aliases, skipped harnesses, and checker ledger. Keep it as a source check, not a crate claiming complete atomic counts. |
| [Local and concurrent queues](storage.md): schedulers, bounded pipelines and message passing | Use `VecDeque` for local FIFO, [rtrb 0.4.1](https://crates.io/crates/rtrb/0.4.1) for SPSC and [crossbeam-queue 0.3.14](https://crates.io/crates/crossbeam-queue/0.3.14) for bounded MPMC. They do not cover pinned-versus-movable admission, worker signalling, or the [seven-byte-ticket FIFO](queue.md)'s single-word semantics. | Tickets and the admission deque already live in `verus-memory`. The prototype [queue and proof](../crates/ritsu-core-proto/proofs/queue.rs) depend on the scheduler's admission and steal rules; a mechanical move would not make that a general queue. Use the existing crates for standard FIFO; defer only the scheduler-specific boundary. |
| [Slab and arena](storage.md#arena-and-joinset): registries, handles and object pools | [slab 0.4.12](https://crates.io/crates/slab/0.4.12) is a fit for reusable indices; [slotmap 1.1.1](https://crates.io/crates/slotmap/1.1.1) adds versioned keys, but using a key with a different map is unspecified. Ritsu's arena rejects foreign keys and retires a slot rather than wrapping a generation. | The arena already lives in `verus-memory`. The prototype [bare-slot slab](../crates/ritsu-core-proto/src/slab.rs) has an [executable proof](../crates/ritsu-core-proto/proofs/slab.rs) and caller-owned identity; exporting it would mean maintaining that proof and defining the caller's obligations. Use the existing crates unless those precise guarantees or evidence are needed. |
| [Timer storage](time.md#storage): runtimes and deadline queues | [tokio-util 0.7.20 `DelayQueue`](https://docs.rs/tokio-util/0.7.20/tokio_util/time/struct.DelayQueue.html) is suitable on Tokio. Use an ordered map for independent deadline storage when it fits. | The old checked wheel was deleted after neither runtime adopted it; the prototype's [timer queue](../crates/ritsu-core-proto/src/timers/queue.rs) is wired to cancellation and native wakes. Do not revive the wheel or export the driver. Revisit only with a consumer and a workload that beats the ordered-map control. |
| [Derived concurrency checks](checking.md): authors of concurrent collections | [Shuttle 0.9.12](https://crates.io/crates/shuttle/0.9.12) and [Stateright 0.31.0](https://crates.io/crates/stateright/0.31.0) cover schedule exploration and model checking, respectively; they do not turn one specification into all Ritsu's checks. | `ritsu-check` already has no Ritsu production dependency; its subjects, witnesses and dev-dependencies are the integration. Document a non-Ritsu consumer before splitting it further. `verus-async` already owns the shared async proof contracts. |
| [Mini-Redis](../examples/mini-redis/README.md): learners and runtime integration testers | [mini-redis 0.4.1](https://crates.io/crates/mini-redis/0.4.1) is the upstream example. Ritsu's difference is exercising its native and compatibility paths, not providing a new general Redis client. | The backends, drivers and tests are the point of the port. Use upstream to learn its Tokio path; keep the Ritsu port as a test application, not a new crate. |

## Cuts that wait for live work

Compared branch tips with their merge bases on main. No files in the live
lanes were moved. The HTTP/2 gate was a local branch at the time of review.

| Live branch and reviewed tip | Leave in place |
| --- | --- |
| `exp/sleep-floor` `35311290`, `exp/tokio-burst-gap` `dee4cf9d`, `exp/stage2-rehearsal` `553099f2` | All three touch `perf/baseline.py`, `perf/multicore/client.rs` and prototype runtime wiring. The sleep and burst branches also change the counts binary and the prototype queue and its proof; the burst branch adds a separate dynamic atomics experiment. Defer count-runner, pacing and queue cuts; do not merge the dynamic and source inventories. |
| `perf/http2-gate` `573e7c92` | `perf/h2_gate.py` and the `perf/h2-gate/` peer have different arms, paired intervals and distinct promotion rules. Leave them in place. |

## One small test crate, not seven

A scoped assertion crate could serve a library maintainer testing a hot path
without depending on Ritsu. It should not be a distribution vehicle for all
seven toolchains. These are branch observations, not new performance or
platform qualification results.

| Lane and inspected source | Evidence and boundary | Reuse recommendation |
| --- | --- | --- |
| **memassert** — [`ee0bde69`](https://github.com/mkusaka/ritsu/blob/ee0bde69303a580cd9896de1200bcf1b747f590906bdafc9459ace0734f2da4f/docs/memory-assertions.md) | Scoped allocator distinguishes new allocations, reallocations, cohort bytes/peak and unmarked-thread frees; tracing changes cost. Existing allocators cover ordinary single-thread or process-wide counts. Poll watermark is an exercised lower bound on macOS ARM64, with separate per-platform, unwind and guard-page upkeep; a future size is not a stack bound. | Best seed: share the heap assertions only where the cohort semantics earn their keep. Require explicit opt-in to the test executable's allocator. Keep stack optional and non-publishable until its platform and unwind contracts are checked. |
| **copylint** — local `exp/copy-lints` at `b78a356c` | Clippy `redundant_clone` found 14 right and one wrong hit; `clone_on_ref_ptr` found 1,252 spelling changes, no demonstrated avoided clone. A linked copy hook misses inline copies; adjacent same-address Arc events on a patched sysroot are candidate pairs, not ownership evidence. The Arc controls passed, but no Ritsu workload was measured with that mode. | Use actionable Clippy lints first. Keep linked copy/Arc probes outside the crate. A later macro may assert a scoped byte/count observation only after the backend's coverage is established. |
| **guards** — [`73d26f1b`](https://github.com/mkusaka/ritsu/blob/73d26f1b5a7bb7d361d07ce55c901e93b820101094fa4240ac40d34cc67d149c/docs/finding-guards.md) | The synchronous named-observer budget caught one extra wake in each of two old cuts; the paired test still needs its legitimate wake. A wake callback, lock acquisition, kernel notification and thread activation are different events. Source lints and types see different defects than a count. | Share an explicit fixture-counter delta assertion with heap assertions. No generic `assert_no_locks!` or syscall macro until a backend identifies the measured events and its exclusions; keep source lints and native tracing separate. |
| **noalloc** — [`2ee1f0ab`](https://github.com/mkusaka/ritsu/blob/2ee1f0ab9db64989c678003af0244e3fab517cac90bf616ca3d58645d0396a15/docs/no-alloc-protocol.md#link-refusal-trial) | The undefined-symbol allocator control failed at link even for an empty named block (101); direct-symbol absence also missed an allocating indirect wake. A `no_std`/no-`alloc` boundary is useful for closed wire code; it does not constrain arbitrary FFI or caller callbacks. | Keep feature/type boundaries, not a link-refusal macro; `assert_no_alloc!` is an executed-path meter with different evidence. The `noalloc` crates.io name was already occupied. |
| **costgate** — [`d11434cb`](https://github.com/mkusaka/ritsu/blob/d11434cbfe7fcdf7071d1a6fc50ada0d95054b15f3a6da3334cb3cb4819a5e6c/docs/zero-cost-checks.md#hosted-qualification) | Pins the compiler, binary, checked operation window and receipts for allocation, instruction, RMW and syscall counts. 141 x86-64 deny counters qualified; ARM64 refused unchanged held-out cells. Gungraun covers general instruction benches, not Ritsu's receipt and fixed-window policy. | Keep a workload recorder and a policy command in CI, not a macro that appears to measure one arbitrary test closure. Share a report format, not its arch-specific limits. |
| **costlint** — [`affb5d61`](https://github.com/mkusaka/ritsu/blob/affb5d6182cb6bdb599411de880ec18d8ce28388052bc16891926b0a7034988c/docs/static-cost-checks.md#artifact-readout) | A linked symbol/call-graph witness can name a forbidden instruction or outlined call; it is not an executed count. Unknown indirect edges, incomplete stack metadata and absent instantiations cannot pass a negative assertion. `cargo-show-asm` helps inspection, not a gate on a separate release image. | Keep artifact analysis as a tool. Share scope IDs, evidence and verdict names, not a default Cargo dependency for disassemblers or object readers. |
| **profassert** — [`af6f063b`](https://github.com/mkusaka/ritsu/blob/af6f063bb500d0d011d029add09e1f2f6c28486219391c766ab58f805bac2af1/docs/prof-assert.md) | Captures and validates native stacks from `perf`, Samply or Xcode, distinguishing self share, incomplete frames and unsupported events. The first native three-host screen did not qualify; sampled shares are not exact operations and CPU-clock is not cycles. | Preserve native viewer artifacts and keep sampled rules advisory. A typed observation may share the report format without bringing collectors or profiler permissions into the assertion crate. |

**Candidate shape:** one unpublished dev-dependency to start, with a named
synchronous `assert_budget!` over an explicit meter and convenience heap and
observer-counter assertions. Scope setup and settling explicitly; asynchronous
heap accounting must follow the selected polls and report unmeasured work.
Keep capture providers opt-in and the no-op/non-test build free of instruments.
Do not treat `lock`, `syscall`, or `copy` as portable counters just because
multiple backends use the words.

First agree on a small report contract: package/module/item/case, target and
build ID, method and units, measured scope and coverage, observed value,
limit, and disposition. Keep `allow` / `warn` / `deny` separate from
`pass` / `over` / `inconclusive` / `not found`; a missing or unsupported scope
is not a pass. Record exact counts, static witnesses and sampled estimates as
different methods, and leave their readers and policies in their current
commands. No proc-macro crate is needed for a block-taking assertion.

Before publishing, find two actual independent consumers (one non-Ritsu),
retain their positive, harmless and unsupported controls on supported targets,
and show identical normal-release code with the meter off. Stabilize only
features those consumers use, not all the experimental backends. Working
names for the small crate: `scopebudget`, `workbudget`, or `costassert`.
Crates.io returned HTTP 404 for each on 2027-01-02; none was reserved.

## What was checked

The original survey used source inspection and versioned crate docs, not
substituting dependencies or comparing timings. The [follow-up](paired-screen.md)
records the executable trials separately. The unchanged Python
fixture suites for HTTP screens, WebSocket, readiness, multicore analysis and
the atomic inventory passed (49 tests). The three standalone capacity-analysis
tests passed separately. Both HTTP and WebSocket judges also returned a loss
(1) for `('big-loss', 1)` followed by a repeat with `('missing', 25)`, using
`Screen.decide` from their fixture files. Running the whole capacity fixture
locally failed in its loopback subtest (1): it requires a built
`multicore_client`, which was not built on the shared Mac. Nothing changed in
a consumer, count limit, test, model or proof.

Before any later cut, replay the archived inputs as well as tests: a real
loss must still fail when another host is missing, duplicate and saturated
samples must still be reported, and the generator must still reject corrupt
or missing replies. Use the existing pinned count limits unchanged. The
assertion-family comparison is based on the named branch snapshots and their
reported trials; those branches are not merged here.
