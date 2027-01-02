# Can CI check that an abstraction is free?

Checks keeps the [legacy limits](../perf/baseline/limits.csv) unchanged and
runs a separate [fixed-window cost suite](#fixed-window-operation-costs).

| Legacy operation, one worker | Recent instructions | Current limit | Moving core, no limit |
| --- | ---: | ---: | ---: |
| Spawn and join | 3,248 | 3,312.9 | 1,878 |
| A turn after a wake | 628 | 634.3 | 352 |
| Uncontended `Mutex` lock and release | 154 | 156.3 | 150 |
| A channel message | 299 | 302.7 | 295 |

Recent counts are rounded from the successful `counts` job in
[Checks 53268546187](https://github.com/mkusaka/ritsu/actions/runs/53268546187).
The original four limits were set at about 1% above their pinned-compiler
counts. ir-assert and machine-code equality were refused as gates.

callgrind counts what the program executes outside of the kernel. Each value is the difference between 10,000 and
20,000 operations. The spread is over [twelve counts](https://github.com/mkusaka/ritsu/actions/runs/52349752294) on four runners, two with
a Xeon 6975P-C and two with an EPYC 7763, three on each. The values of the new core are from its variant `lazy-role`.
The echo server is no use as a limit, because how often its workers sleep and look depends on time.

- **It notices a real cost:** one more clone of the waker in each uncontended lock gave [180.6 and failed](https://github.com/mkusaka/ritsu/actions/runs/52351853735).
- The suite takes about 36 s longer: 14 to install valgrind, 4 for the counts, 18 for the new core.
- **A larger limit needs its reason in the same commit**, like all limits. `tighten` lowers them.
- With a new pinned compiler all four can move. In the trial below they moved by less than 2%.
- It does not see what an atomic, a cache miss or a system call costs.
- An image of the runner with another libc can change it, because its functions count too.

## Fixed-window operation costs

[The workload](../perf/connmem/src/cost_gate.rs) checks successful completion
on one local owner. It measures first and subsequent HTTP/1.1 requests (one
and ten fields, plus a four-byte body), the HTTP/2 codec and stream state
without the asynchronous service driver, WebSocket and scripted echo
messages, TLS application records after handshake, timer arm/fire/cancel on a
virtual clock, combinators, file read, semaphore, notify, broadcast, and the
four original operation families. It does not exercise worker migration.
Native TCP echo stays report-only for instructions: the original window
varied from 3,203 to 3,298 instructions (3.0%). Scripted echo measures a
ready read/write turn, not the kernel, wait protocol or tail latency.

### Qualification rule

Pin official Rust 1.101.0. On each architecture, use four distinct standard
GitHub runner boots, three calibration launches per runner, then eight more
held-out launches per runner. Count 16 completed operations per cell and use
`32 - 16` for reused HTTP/1.1 so that connection setup cancels. The recorded
value is the minimum observed total; the ledger's tolerance column stores
max minus min across calibration launches. No enabled rule gets a nonzero
spread. At check time the instruction policy below gives qualified rows a
warning band without changing those recorded values. On ARM64 a heap or syscall counter
must be identical in every launch; instructions and RMW must both repeat
for the operation to gate either one. The recorder names fields left
report-only and checks that the ARM64 allocation and syscall controls are
denied. ARM64 records native outlined-atomic dispatch with the
[GDB receipt](rust-version.md#which-burst-runs-to-revisit) for the plain and
counted binaries; recording and checking refuse unequal modes. This native
receipt does not measure the dispatch byte inside Valgrind. Moving-core
results stay report-only. File instruction, RMW and syscall totals are
diagnostic: the helper-thread race can change which work is counted. The
file's allocator counters still cover the complete window. TLS includes
provider work and must repeat across the runner CPUs like any other path.
A negative slope is inconclusive.

Require at least 30 silent held-out runs with distinct real launch times,
using both planted clock phases, and denial of these single-change
controls: one `Arc` clone on a channel turn, one allocation on `join`, one
system call on scripted echo and one atomic RMW on `notify`. An instruction
warning on a held-out launch is still not silent. Do not widen a recorded
value to accommodate a miss. The new Checks job has a four-minute total
budget including the cold build and tool setup, independently of the
legacy Tokio/smol/Go comparison. Neither Callgrind nor RMW counts price
atomics, and RMW only includes instructions identified in the linked
executable. The [shared process meter](memory-assertions.md#which-counters-to-use)
counts successful Rust allocation and reallocation calls and requested
bytes, not RSS or every library allocation. Site checks cover different
fixtures and do not provide a second ledger for these windows.

[Gungraun 0.20.2](https://github.com/gungraun/gungraun/blob/v0.20.2/docs/src/regressions.md)
and [iai-callgrind 0.16.2](https://github.com/gungraun/gungraun/blob/v0.16.2/docs/src/regressions.md)
provide static baselines and percentage or absolute per-event limits;
[Gungraun is the renamed successor](https://github.com/gungraun/gungraun/blob/v0.20.2/docs/src/migration/iai-callgrind-to-gungraun.md).
Neither supplies this cross-runner calibration, paired syscall and linked-RMW
attribution, or the repository's acceptance rule. Keep the existing collector
and benchmark package. Levels (`allow`, `warn`, `deny`) and verdicts (`pass`,
`over`, `inconclusive`, `not found`) follow the [profile assertion trial](https://github.com/mkusaka/ritsu/blob/61ee9248daef7fdbcf12922e05480ef3254923cef5584fc637db998f5f12aeb2/docs/prof-assert.md#rules-and-levels).

### Instruction warnings and the 2% denial threshold

For a qualified instruction row, warn on any count above its recorded value;
deny only above `floor(recorded × 1.02)`. A warning does not move the value or
its function profile. Consequently repeated small increases are compared with
the same reference and can still cross the denial threshold. Missing or
inconclusive instruction measurements still fail a qualified check. RMWs,
allocations, reallocations, requested bytes and syscalls stay exact denials.
Report-only and per-function rows are unchanged. A higher recorded value,
even within 2%, still requires `record --update --reason` and a `Cost-Reason:`
trailer. An instruction denial attributed by source line to code generation alone may be recorded; a denial caused by added executed work may not. Do not confuse the warning band with calibration spread.

Replayed instruction counts per 16 operations:

| Archived case | Recorded | Observed | Growth | New verdict |
| --- | ---: | ---: | ---: | --- |
| [Afternoon spawn](https://github.com/mkusaka/ritsu/actions/runs/53308419455) | 19,600 | 19,616 | 0.08% | Warn |
| [Night broadcast](https://github.com/mkusaka/ritsu/actions/runs/53323965502) | 9,622 | 9,654 | 0.33% | Warn |
| [Night H2 stream](https://github.com/mkusaka/ritsu/actions/runs/53323965502) | 71,984 | 72,128 | 0.20% | Warn |
| [Night notify](https://github.com/mkusaka/ritsu/actions/runs/53323965502) | 14,643 | 14,903 | 1.78% | Warn |
| [Night H2 drop glue](https://github.com/mkusaka/ritsu/actions/runs/53320437683) | 71,984 | 72,446 | 0.64% | Warn |
| WebSocket clock reads (bounded-replies x86-64 job `165111829634`) | 49,106 | 52,333 | 6.57% | Deny |

Restore the four recorded values raised for code generation alone; the H2
drop-glue observation was never recorded. The four captured controls still
fail on their planted counter: channel RMW `72 → 104`, join allocations
`0 → 16`, scripted-echo syscalls `0 → 16`, and notify RMW `264 → 280`.
The captured notify instruction side effect (`14,643 → 14,723`, 0.55%) now
only warns on that axis; the other three captured instruction side effects
still deny. Separate synthetic 1% instruction-only plants on channel, join,
scripted echo and notify now only warn. They are boundary controls, not new
hosted measurements or waivers of the actual planted faults.

### Environmental inputs to instruction counts

| Input or sensitive functions | Treatment in the counted fixture |
| --- | --- |
| `Instant::{now,checked_add,duration_since,elapsed}`, `Instant::add` and comparisons; duration arithmetic, `Monotonic`, WebSocket deadlines and timer B-tree keys | Wrap Linux `clock_gettime` for the benchmark only, before constructing the executor or `TestClock`. Each process proves that `Instant` sees the planted phase just before or just after a second boundary, then uses the same fixed coordinate for all counted arithmetic. |
| Alignment and libc heap state | Report separately only the matched libc allocation (`malloc`, `calloc`, `realloc`, `free`, `_int_*`, tcache and chunk helpers), copy/fill/compare, and loader address lookup self instructions. `split_instructions` names the exact symbols; the receipt retains the names and counts. Keep Rust calling instructions, allocation events, requested bytes and syscalls in the gate. |
| Randomness and randomized hashing | TLS handshake and key setup run outside the window; record length and suite are fixed. No RNG, `RandomState`, `HashMap` or hash-table traversal was observed in the old counted profiles. The scripted HTTP fields and timer keys use fixed input and ordered storage; do not exempt new hash-table work by name alone. |
| Thread scheduling, kernel responses and ARM64 atomic retries | The ready scripts have one owner and no live peer. Keep file-read instruction, RMW and syscall totals report-only by name; its helper can race to wake the caller. ARM64 keeps both CPU counts report-only unless they repeat; native syscall counts for exact paths are still checked. |
| File-read input path length | Match the qualified runner's checkout-path length for local comparisons. The workload allocates the input path once per read: a 77-byte longer path requests 1,232 extra bytes in a 16-read window, without changing allocation calls. Keep the byte limit; match the input before treating a difference as product growth. |

### What to do when a check fails

1. Read the operation, core, unit, old and new counts, and the functions or
   syscalls that grew. A missing or inconclusive count is not a regression
   verdict; check the workload and runner first.
2. Reproduce on the reported Linux architecture with the pinned tools:
   `python3 perf/costgate.py check --operation OP --base origin/main`. Use the
   run's `operation-costs-*` artifact to compare the exact CI measurements.
3. Fix unintended work. For a repeatable improvement, run `check --update`
   without the operation filter and review the lowered rows. For a necessary
   increase, qualify again on the hosted runners, run the acceptance command
   printed by the check, and explain each raise in the ledger commit under
   `Cost-Reason:`. Do not widen tolerance to make an unchanged miss pass.

### Compare revisions without updating limits

On Linux, `python3 perf/costgate.py compare BASE HEAD --operation lock`
archives the two revisions with the same current harness and checkout path.
It reports differences per fixed window and never writes the ledger. ARM64
uses official Rust **1.100.0** for both revisions. Their plain and
allocation-counting binaries must all report the same known executed atomic
mode. This is separate from `check` and hosted `record`, which still use the
qualified Rust **1.101.0** ledger on both architectures; do not relabel those
limits under the comparison compiler.

### Reproduce and update

```sh
python3 perf/costgate.py check --base origin/main
python3 perf/costgate.py check --update  # lower improvements only
# One hosted command measures, qualifies and produces the costgate-ledger artifact:
gh workflow run cost-map.yml --ref "$(git branch --show-current)" -f qualify=true
# To reproduce CSV generation from the raw receipts:
gh run download RUN --pattern 'costgate-ubuntu-*' --dir target/costgate/receipts
python3 perf/costgate.py record target/costgate/receipts --update
```

The [ledger](../perf/baseline/costgate.csv) stores values and tolerances in
integer units per 16 operations. The [function map](../perf/baseline/costgate-functions.json)
attributes each instruction or atomic regression to changes in function self
cost; syscall diagnostics name the calls. A raise or a disabled rule requires
`record --update --reason 'explain the extra work'` and a `Cost-Reason:`
trailer in the commit that changes the ledger. `check --base` verifies the
trailer; review still judges whether the reason is sound. The informational
public API job lists unmeasured operations from the existing stable rustdoc
inventory; it cannot discover every feature-dependent re-export or trait impl.

### Hosted qualification

[Run 53278925095](https://github.com/mkusaka/ritsu/actions/runs/53278925095)
produced 576 rows from four boots per architecture (two AMD EPYC 9V74 and
two Intel Xeon 6975P-C; one Neoverse-V3 and three Neoverse-N2). Each
architecture used a byte-identical binary across its four hosts. On x86-64,
the original 141 deny counters showed zero spread in that sample, including
12 silent held-out runs. That did not establish determinism: an unchanged
[Checks run](https://github.com/mkusaka/ritsu/actions/runs/53281963150) later
counted 42 extra WebSocket instructions in `Instant::add` when the live clock
carried across a second boundary. The file's native syscall total varied by 31 per 16 operations
and is not gated. Controls failed at the following counts per 16 operations:

| Planted work | Counter | Original | Control |
| --- | --- | ---: | ---: |
| One `Arc` clone and drop per channel turn | Linked RMW | 72 | 104 |
| One `Box` per join | Allocations | 0 | 16 |
| One stat per scripted echo | Syscalls | 0 | 16 |
| One atomic addition per notify | Linked RMW | 264 | 280 |

The original whole-architecture ARM64 gate **did not qualify**: two unchanged held-out runs exceeded the HTTP/2
stream's zero-spread calibration by 4 and 9 instructions, and by 1 and 2
linked RMW. The additional work was in outlined atomic helpers. This does not
show a regression or establish the cause of the retries. The original ledger
kept ARM64 report-only; that miss does not rule out independently repeatable
counters. A new qualification is required before enabling them in CI.

The initial [full Checks](https://github.com/mkusaka/ritsu/actions/runs/53278921483)
took 122 seconds for the dedicated job, including setup and checkout (71
seconds for cold build and capture). The four x86-64 qualification jobs took
73–76 seconds each for cold build and one round. That original qualification
repeated the round six times and is not the normal CI budget.

### Fixed-clock requalification

[Run 53290798414](https://github.com/mkusaka/ritsu/actions/runs/53290798414)
re-recorded the merged train. Four hosts per architecture used identical
plain and counted binaries within their architecture. All 32 held-outs per
architecture were silent, with 16 starts per planted boundary phase. All four
x86-64 controls and both ARM64 heap/syscall controls were denied. The cold
build and first round took 60–99 seconds on x86-64 and 50–77 on ARM64,
excluding tool installation.

No x86-64 ceiling rose: 118 stayed the same and 23 instruction ceilings
fell because their measurement boundary changed, not because the product
became faster. In particular, the WebSocket window now records 49,106 gated
and 272,136 report-only instructions per 16 messages, with the same heap,
RMW and syscall counts. These are not directly comparable to the old
whole-window instruction total.

ARM64's native LSE receipt was `off` on all four hosts. It denies 72 exact
heap counters and 23 exact syscall counters. File-read syscalls are
report-only. Instructions and RMW are report-only for `spawn`, `wake`,
`lock`, `channel`, `h1-first-1`, `h1-first-10`, `h1-first-body`,
`h1-reuse-1`, `h1-reuse-10`, `h1-reuse-body`, `h2-stream`, `ws-message`,
`tls-record`, `timer-arm`, `timer-cancel`, `timer-fire`, `select`, `join`,
`timeout`, `file-read`, `semaphore`, `notify`, `broadcast`, and `echo-script`.
No enabled ARM64 rule uses a nonzero tolerance.

The [external artifact follow-up](static-cost-checks.md) can report concrete
machine-code witnesses without source annotations. It did not qualify as a
replacement for these gates: indirect edges and absent stack metadata remain
unknown, and counting code sites is not counting executed work.

## Function budgets in the same window

The [reviewed table](../perf/baseline/costgate-budgets.csv) is an advisory
experiment, not a replacement for the operation ledger. One row is one
promise: operation, core, exact linked symbol or full-match regexp, `exact`,
`each` or `sum` instances, unit, `self` or `window`, integer ceiling per
completed operation, level and reason. The generated instance roster prevents
an inlined, renamed, unexercised or disappeared instance from passing as zero.
A new matched instance needs review too. The ceiling applies to the whole
16-operation count, not the maximum of 16 individually measured turns.

`check` uses the same Callgrind, strace and native heap-meter runs that
already price the operation; it does not run another workload or build. Only
cells with a function policy retain call sites and arcs. The evaluator can say `pass`,
`over`, `inconclusive` or `not found`. `allow` reports; `warn` reports without
failing; `deny` fails on anything but `pass`. For reused HTTP/1.1, subtract the
16-request window from the 32-request window; a negative or ambiguous slope
cannot pass. Inspect the reported caller and run the printed `ir-debug`
command. The caller delta is executed call-arc **instructions**, not a
second measurement of the budget's unit. Without a recorded reference it is
labeled as an observed caller, not growth. For missing
bodies, `ir-debug` can name surviving owners and inline chains from optimized
LLVM debug locations. Rename candidates are leads, not identity proofs.

| Unit | What a verdict trusts |
| --- | --- |
| Instructions | Callgrind Ir in the linked body only. |
| RMW | Executed RMW instructions in the linked body; outlined helpers have their own bodies. |
| Heap calls | Executions of a call site whose observed targets are Rust allocator entry shims. Use instruction hits inside the window, not the arc's `calls=` counter. The sum must reconcile with the native meter's successful Rust allocations and reallocations; a mismatch is inconclusive. No byte or foreign-allocator attribution. |
| System calls | The native strace count for the entire window. The named symbol must execute, but is not identified as the syscall owner. |

Inlining into a caller changes physical ownership; a surviving out-of-line
body does not account for separately inlined copies. Optimizer debug locations
are an on-demand explanation, not part of the dynamic count. This neither
proves a source-level promise on untested paths nor prices time or contention.
For example, TLS `Sender::poll_idle` can clone a waker in its busy branch;
the table does not claim that every call to it is Arc-free.

```sh
# Linux, or download the two function-budgets-* artifacts from the run below.
python3 perf/costgate.py sample --operation wake --function-windows --out target/costgate/sample.json
python3 perf/costgate.py budget-propose target/costgate/sample.json --core ritsu > proposals.csv
# Keep only reviewed rows; --function and --cost also propose named zero-cost promises.
python3 perf/costgate.py budget-record target/costgate/sample.json --proposals proposals.csv --reason 'why this count is a promise'
python3 perf/costgate.py budget-check target/costgate/sample.json --operation wake
# Controls and ten unchanged process starts per architecture, outside normal Checks:
gh workflow run cost-map.yml --ref "$(git branch --show-current)" -f function_budgets=true
```

The qualification job requires all five rows to pass in each of ten fresh
rounds per architecture. It charges the entire instrumented Callgrind parse,
function receipt construction and policy evaluation against the 20 s extra
budget, even though Checks already pays for the original parse. The native
control warms the same allocator site before counting, then moves one
allocation per turn between two bodies without changing the operation total.

`budget-record` refuses a deny policy without ten passing hosted windows on
each architecture from the same unchanged revision. Raising or dropping a
reviewed limit requires a `Cost-Reason:` trailer, as for operation limits. The existing
copy interventions have [216 paired windows](copy-lints.md#fixed-window-trials)
with operation totals but not paired per-function event evidence; none
establishes a masked regression of a reviewed function promise. That does
not estimate its frequency. Keep these rows at warn rather than adopt a new
gate unless a real escaped regression or a demonstrated promise justifies it.

## The trial

Of 2026-12-29 in a throwaway copy, on an arm64 Mac.

Each way looked at real places, and at changes that were made worse on purpose:

| Place | ir-assert 0.1.2 | Instructions of an operation | Machine code of a pair |
| --- | --- | --- | --- |
| Read through an `OwnedMutexGuard` | Found: a branch and a panic, so not free | Not visible, too small | Found: 9 instructions and not 3 |
| `AutoResetEvent::wait` over `Notify`, free | Passes | - | Equal |
| `AutoResetEvent::set` over `Notify`, free | - | - | **False alarm**: a call and not the inlined body |
| Worse: a clone in `wait` | "No call" finds it. A limit on lines **passes**: 10 became 2, because the body moved behind a call | - | Found |
| Worse: a second `Arc` handle for each read of an `RwLock` | - | 354 to 359, found only by a limit closer than 1.5% | Not covered by a pair |
| Diagnostics on | - | A turn takes 412 to 420, 2% | Not visible in the pairs |
| A locked atomic addition, a call through a pointer | **Passes** as a plain addition, as no call | Counted, but an atomic counts as one | Visible |

**ir-assert** counts lines of LLVM IR of one function. "No call" and "no panic" are useful questions, and here
they were right. Its source was read before it was built, in a sandbox
without network and credentials, and does nothing hostile. Trusting it would mean: a
macro of a young crate with one author and 351 downloads runs in each test build, starts a second cargo
build with `RUSTC_BOOTSTRAP=1`, and brings `proc-macro-error`, which is no longer maintained. It
checks a build that is not the one we ship.

**Instructions.** `limits.csv` had limits for allocations, bytes and system calls already, and `dissect.yml`
counts instructions with callgrind, without limits. Measured with the counter of
the Mac, one thread, lowest of seven, in instructions:

| Operation | Rust 1.96 | 1.98 | 1.100.1 | 1.101 |
| --- | ---: | ---: | ---: | ---: |
| `Mutex`, lock and release | 261 | 262 | 260 | 259 |
| `RwLock`, read and release | 358 | 358 | 354 | 355 |
| Oneshot reply | 1,110 | 1,114 | 1,111 | 1,113 |
| A turn of the local executor | 412 | 411 | 412 | 409 |
| Spawn and join, local | 1,714 | 1,714 | 1,705 | 1,688 |

A new compiler moved them by less than 2%, and this counter itself varies by up to 2% on the reply, once by 6%. At seven commits
spread over the last 42 that touch these sources, one real change shows: the new `RwLock` took a read from 391 to 353.
So a limit 1% above the value of a pinned compiler should seldom raise a false alarm, mostly with a new compiler.

**Pairs.** `same-code.sh` compares two versions of one program. Comparing an abstraction with the same thing by
hand works only if both are inlined alike, and one of five pairs raised a false alarm. Code behind a `#[cfg]` that
is off needs no check, because the compiler never sees it.
