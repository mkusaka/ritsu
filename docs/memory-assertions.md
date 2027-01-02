# Memory assertions trial

## Bar before running the trial

Control: the existing seven counters and the limits in
[`limits.csv`](../perf/baseline/limits.csv), unchanged. Use official stable,
with optimized as well as debug controls. An allocation event is a successful
Rust global allocator call; record new allocations and reallocations separately,
requested bytes (not usable bytes or RSS), bytes still live from the measured
cohort, and peak cohort bytes. Check exact counts, not a latency threshold.
Exclude unrelated parallel tests and setup/first-use work from scoped windows;
include a task that moves between threads and a deallocation on an unmarked
thread. Do not count libc by implication.

Require all planted faults (dynamic allocation, Vec growth, worker allocation,
forgotten block, a cold large frame and recursion) and their paired harmless
cases to classify correctly. Require the original limits and each deterministic
before/after count to match under the old convention, or explain the difference
before changing the caller. An unexecuted selector or an exhausted/unsupported
stack probe must not be green. Use a note on precision rather than turning a
stack watermark into a static bound. Profile only the HTTP/1.1, HTTP/2, TLS and
WebSocket paths that the fixture actually drives, and separate allocation-site
and stack diagnostics from uninstrumented timing. Do not change runtime policy,
protocol code or the recorded limits in this trial.

## Scoped heap assertions

Install `scopebudget::heap::Allocator` as the integration test's global
allocator. Use `assert_heap!(Scope::new("warmed waiter", Level::Deny),
Limits::NO_ALLOC, { waiter() })` or supply call and byte limits. Use
`assert_future_size!` for a future's layout. See the [assertion crate](scopebudget.md)
for the test-only dependency boundary and the other questions.
`Allow` returns the verdict silently; `Warn` prints it; `Deny` rejects anything
but `Pass`. `NotFound` means no selected entry ran. `Inconclusive` includes a
missing allocator or unusable counter. Failure records the first allocation
that crossed the call/bytes/peak limit, or the largest still-live block.

`Heap::enter` selects a synchronous window and `Heap::poll` selects the
current thread for each poll; the same heap census can be used by several workers.
An arbitrary spawn is not inherited: pass the scope to the child explicitly.
Poll instrumentation excludes future construction and destruction unless
those are selected separately. Nested windows credit new work to the innermost
scope. A free on an unmarked thread finds the original allocation by address.
Reallocation on an unmarked thread retains that origin; in an explicitly
selected different scope it removes the old block and charges the replacer.
Wait for the intended participants before checking. No heap check observes
allocator-elided objects or non-Rust allocations. Warm each first-use path
outside the window rather than subtracting guesses about allocator noise.

On stable 1.101.0 (macOS ARM64, base `aa667bd4`) the migrated readiness and
task-cost tests passed (0). The waiter remained at zero, warmed owner
spawn/timer/socket counts stayed `[32, 0, 0]` per 32 operations on both cores,
and the one-allocation task and nine retained-size rows matched. Cold setup
and queued-burst samples were not identical and are not gates. The first
parallel-isolation control picked up the test's own lazy barrier allocation
(101); the paired test warms it outside the measured window. The repaired
controls pass in debug and release (7 each, exits 0), and the six portable
controls pass under Miri strict provenance (0); Miri does not execute the
native stack probe, native unwinder or real worker I/O.

## Alternatives tried

A stable 1.101.0 macOS ARM64 trial started a worker and waited for it on
atomics before measuring. The worker made one 128-byte `Vec`; the measuring
thread took it from a shared slot and freed it. A separate `black_box` local
plant was checked with and without the release guard. No timing comparison
between these tools is implied.

| Tool | Trial outcome and boundary |
| --- | --- |
| [stats_alloc 0.1.10](https://crates.io/crates/stats_alloc/0.1.10) | Exit 0: process saw two allocations / 192 bytes and the 128-byte free; first-use mutex noise shared the window. Keep it for the existing baseline, not a named task attribution gate. |
| [allocation-counter 0.8.1](https://crates.io/crates/allocation-counter/0.8.1) | Exit 0: caller saw zero allocations and −128 live bytes after freeing the worker's block; a local forgotten `Vec` correctly remained at +128 bytes. Thread totals alone cannot track a migrating task. |
| [dhat 0.3.3](https://crates.io/crates/dhat/0.3.3) | Exit 0: process total/peak 192 bytes, 64 live. Good separate process profiler but the two allocation sites shared one profile, without test/poll attribution. |
| [assert_no_alloc 1.1.2](https://crates.io/crates/assert_no_alloc/1.1.2) | Worker allocation escaped a guarded caller (0). Freeing the block in the caller's window aborted (SIGABRT; Cargo 101), as did the local plant in debug and release with the guard enabled. The default release-disable feature let the local plant through (0). It checks frees too, not allocation budgets. |
| [stacker 0.1.23](https://crates.io/crates/stacker/0.1.23) | Exit 0: remaining stack 2,106,752 before, 2,073,920 in the planted debug array call, 2,106,752 after. Sampling remaining space after return misses the high-water mark. Use it for checking the current point, not this budget. |
| Painted stack | The 4,096-byte cutoff found the executed cold 8 KiB array and recursion, and passed the unvisited branch and shallow call. Per-poll coverage is still limited to changed bytes and the executed paths. |
| `-Z emit-stack-sizes` | Nightly `543beefebe` compiled the optimized Mach-O fixture (0) but `otool -l` showed no stack-size section. The local cross-ELF command could not find nightly target `std` (1); no ELF result from that attempt. Even usable per-function records do not close indirect or recursive graphs. |
| [cargo-call-stack 0.1.16](https://crates.io/crates/cargo-call-stack/0.1.16) | Invoked directly on this toolchain and the installed nightly; both refused (1), requesting nightly-2023-11-13. The emitted call graph would be a complementary static witness, not an executed poll budget. |

## Which counters to use

The scoped allocator is for named work and tests run in parallel. Its fast
inactive path checks an atomic; an active scope accounts by pointer under
one mutex. The unwinder runs outside that lock with accounting muted. Trace
only the window of interest; capturing every call in a long run is deliberately
not the default. A cheap process census keeps atomic totals in dedicated
binaries; sample at a quiet point because its loads are not one atomic snapshot.
The tagged connection census also needs identity, to exclude the blocking peer
and show what stays live after a poll. These modes are diagnostics, not a way
to measure uninstrumented CPU. The hosted overhead diagnostic rotates seven
rounds of 512 allocations through the inactive shim, count-only and traced
arms; it prints medians and ranges in ns/call, without a timing gate. No
shipping crate imports the allocator or painter. `bash scripts/memory-release.sh`
compares a normal release fixture with and without the feature that gates the
actual macro, compares all its instruction and symbol lines, and runs a
separate optimized test to prove the meter is armed in that configuration.
It passed on macOS ARM64 (0). The production source diff is empty and the
runtime unsafe inventory check passed (0). This is a targeted erasure check,
not a global exact-code gate against unrelated runtime changes.

The migrated HTTP process tests both passed on macOS ARM64 (0). The replay
matched the settled live bytes/objects in all eight cases, including mixed
inputs (55,182 bytes / 489 blocks); churn totals differed slightly in queued
cases. Per-connection idle observations were 17,796 → 17,836 bytes for h1
and 44,534 → 44,576 for h2, both below the unchanged charges (226,544 and
458,752). These process samples include scheduler and first-use work; do not
claim equal process totals. `connmem` and counted `cost-work` compile (0);
no paired timing or seven-binary equality claim follows from that check.

Costgate's fixed window takes `counts::heap()` on both sides of `gate_window(f)`
and emits `allocations`, `reallocations` and `bytes` from those same snapshots.
Archived cost-map builds include the same meter. Requested bytes include the
full new size of a successful realloc, not just the growth. The fixed-window
ledger owns aggregate counts for scripted empty replies and local-owner spawn.
The site inventory owns identities and multiplicities for its different
fixtures: a real-socket text reply and a worker's remote spawn. Do not put an
aggregate bound for either of those site windows in the fixed-window ledger.

## Stack evidence, not a proof of an upper bound

`stack(name, Level::Deny, 4096, work)` tests the executed stack watermark.
`Polls::measure(future)` resamples on each poll on the pthread where it runs;
`Polls::turn` measures a single synchronous poll. The probe paints a 128 KiB
window below the current frame, leaves 256 bytes at the top unpainted, and
refuses a window within 64 KiB of the pthread guard. It reserves the interval
in assembly while touching it. The deepest changed word is reported to 8-byte
granularity, not an exact stack-pointer minimum. Untouched frames and holes,
coincidental writes of the marker, alternate stacks and work hidden in
unmeasured polls can all be missed. Signals can write their own frames into the
region. Do not nest probes or use the results as overflow protection. A missing
or saturated sample cannot establish a pass; a saturated reading already over
the limit still establishes an observed violation.

Stable 1.101.0, macOS ARM64, one reply/echo fixture per row (bytes; maxima
across completed instrumented polls). The pthread column includes the measured
worker stack above the probe, not only the callee. The data do not cover all
requests, Linux worker stacks, certificate chains, or user recursion.

| Input | Release below probe | Release from pthread high end | Debug from pthread high end |
| --- | ---: | ---: | ---: |
| HTTP/1.1 keep-alive GET, connection poll | 4,432 | 9,200 | 47,248 |
| HTTP/2 GET, application response handler only | 1,936 | 8,128 | 58,032 |
| TLS handshake and one echoed record | 34,912 | 37,056 | 158,688 |
| WebSocket binary echo after upgrade | 2,064 | 5,264 | 33,120 |

These turns used at least that much stack on this build. Keep the standard
worker stack (normally 2 MiB on these Rust tier-one targets); 37 KiB in this
release replay is not a safe worker setting. Measure additional protocol
branches, handshake shapes and application polls before proposing a smaller
stack. The present probe says nothing about an unbounded recursion depth.

## Heap sites on hot paths

Run `cargo +stable test --locked -p ritsu-tls --features memory-check --test
memory_cost -- --nocapture`. Add `--release` for the optimized build; set
`RITSU_HEAP_STACKS=1` to print full stacks. The checked-in
[site inventory](../perf/baseline/heap-sites.csv) gates debug sites and their
multiplicity, and the optimized run gates call counts. Release symbols can
omit inlined callers (four sites were unresolved on the local optimized
artifact). The debug gate matches semantic stack frames instead of addresses
or compiler hashes; it refuses unknown sites and does not distinguish two
calls with the same semantic frames. New code that does not run in these
fixtures is outside the gate. Stacks and heap attribution use separate HTTP/1.1
requests, after warming on the same connection.

| Executed allocation | Bytes on macOS ARM64 | Could it disappear without moving cost? |
| --- | ---: | --- |
| H1 `Incoming::reserve`, packed request fields | 40 | Not demonstrated: borrow from the read buffer or reuse an owned header buffer, trading a lifetime constraint or idle bytes. |
| H1 `request_line`, owned `/` target | 1 | Not generally: borrowing or an inline/short representation moves lifecycle or layout costs; a literal fast path is workload-specific. |
| H1 `guarded`, boxed handler future | 1,296 | Not by inlining alone: that moves the frame into its caller; measure stack, future size and cancellation together. |
| H1 `Response::text`, owned application body | 17 | A static-body path is plausible for this literal, but streaming it may trade an allocation for extra writes and owned responses still need storage. |
| H1 `Headers::append_bytes`, response content type | 49 | A fixed wire header could avoid an owned entry for this constructor; preserve response-header replacement and encoding behavior before claiming a saving. |
| Spawn `reply::pair`, shared result/cancellation cell | 80 | Not for free: fusing with the runnable changes which references keep task state and output alive. |
| Spawn `Spawner::submit`, erased `Submitted` future | 24 | Could fuse with a task allocation, but reuse, alignment and cancellation still need validating. |
| Spawn `LocalExecutor::admit`, runnable signal | 48 | Fusing with the reply/submit block might save a call; stale wakers must not keep the future or admission slot alive. |
| macOS reply and signal lazy pthread mutexes | 64 + 64 | Platform/library work per fresh mutex; pooling shifts retention and needs initialization/reset guarantees. |

The Linux inventory expects three spawn allocations; the exact same fixture
found five on macOS, attributable to those two lazy mutexes. At the meter baseline the five H1
allocations totaled 1,403 requested bytes on macOS and had no growth calls.
The [fixed Content-Type trial](http1-allocations.md) removes the
`response-fields` site; its gate expects four H1 calls. The table records the
pre-trial sites.
No task-core or protocol change is proposed by the meter itself. Keep the runtime meter and
owned site gate within the workspace; a public crate would need a stronger
stack and unwind contract, wider platform evidence, and a narrower API.
The no-std/link barriers are separate work owned by the no-allocation protocol
lane; the runtime meter does not claim either barrier.
