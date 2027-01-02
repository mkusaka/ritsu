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

Install `memory::heap::Allocator` as the integration test's global allocator.
Use `memory::assert_no_alloc!("warmed waiter", { waiter() })`,
`heap(name, Level::Deny, Limits { calls: 2, bytes: 256, live: 0, peak: 256,
..Limits::NONE }, work)`, or `memory::future(name, Level::Deny, 128, future)`.
`Allow` returns the verdict silently; `Warn` prints it; `Deny` rejects anything
but `Pass`. `NotFound` means no selected entry ran. `Inconclusive` includes a
missing allocator or unusable counter. Failure records the first allocation
that crossed the call/bytes/peak limit, or the largest still-live block.

`Scope::enter` selects a synchronous window and `Scope::poll` selects the
current thread for each poll; the same scope can be used by several workers.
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

## Which counters to use

The scoped allocator is for named work and tests run in parallel. Its fast
inactive path checks an atomic; an active scope accounts by pointer under
one mutex. The unwinder runs outside that lock with accounting muted. Trace
only the window of interest; capturing every call in a long run is deliberately
not the default. A cheap process census keeps atomic totals in dedicated
binaries; sample at a quiet point because its loads are not one atomic snapshot.
The tagged connection census also needs identity, to exclude the blocking peer
and show what stays live after a poll. These modes are diagnostics, not a way
to measure uninstrumented CPU. No shipping crate imports the allocator or
painter. Checks compares release instructions and symbols against the normal
build and checks the runtime unsafe inventory separately.

The migrated HTTP process tests both passed on macOS ARM64 (0). The replay
matched the settled live bytes/objects in all eight cases, including mixed
inputs (55,182 bytes / 489 blocks); churn totals differed slightly in queued
cases. Per-connection idle observations were 17,796 → 17,836 bytes for h1
and 44,534 → 44,576 for h2, both below the unchanged charges (226,544 and
458,752). These process samples include scheduler and first-use work; do not
claim equal process totals. `connmem` and counted `cost-work` compile (0);
no paired timing or seven-binary equality claim follows from that check.

For costgate's fixed window (`perf/cost-regressions`, `cee9aa59`), take
`counts::heap()` on both sides of `gate_window(f)` and emit the differences
of `allocations`, `reallocations` and `bytes` from those same snapshots.
Preserve the meter overlay in archived cost-map builds. Requested bytes include
the full new size of a successful realloc; do not substitute only the growth.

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
found five on macOS, attributable to those two lazy mutexes. The five H1
allocations totaled 1,403 requested bytes on macOS and had no growth calls.
No task-core or protocol change is proposed here. Keep the runtime meter and
owned site gate within the workspace; a public crate would need a stronger
stack and unwind contract, wider platform evidence, and a narrower API.
The no-std/link barriers are separate work owned by the no-allocation protocol
lane; the runtime meter does not claim either barrier.
