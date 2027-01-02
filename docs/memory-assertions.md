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
(101); the paired test warms it outside the measured window.
