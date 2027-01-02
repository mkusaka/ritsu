# Candidate 3 public cost readout

[Checks 53305007547](https://github.com/mkusaka/ritsu/actions/runs/53305007547)
failed the x86-64 public switch cost gate: 38 denied `ritsu` rows exceeded
limits. Nothing here raises a limit or approves the switch. The run used
`5bcd3bed`, Rust 1.101.0, one counted window of 16 operations per row.
The left numbers are the checked-in present-core 1.101.0 x86-64 references
used by the failed gate, not same-host repeats. The right numbers are the
moving public facade (`ritsu`, not `proto-lazy`) in `operation-costs/sample.json`.
Identical values are printed once; reallocations were identical across all rows.
The counts precede the fixed-clock fixture in `30b2aa37`; neither new fixed-clock
results nor live request timings can be inferred from them.

| Operation | Instructions | RMWs | Allocations | Bytes | System calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| broadcast | 12604 → 12567 | 168 → 170 | 17 | 400 | 0 |
| channel | 6724 → 6800 | 72 → 74 | 1 | 32 | 0 |
| echo-script | 5133 → 5091 | 8 → 10 | 0 | 0 | 0 |
| file-read | 29721 → 35481 | 310 → 344 | 64 | 2608 | 113 → 114 |
| h1-first-1 | 490783 → 491707 | 1048 → 1050 | 208 | 298576 → 298832 | 0 |
| h1-first-10 | 576655 → 577579 | 1048 → 1050 | 208 | 301312 → 301568 | 0 |
| h1-first-body | 531583 → 532267 | 1240 → 1242 | 208 | 299056 → 299312 | 0 |
| h1-reuse-1 | 290024 → 290534 | 678 | 82 | 150040 → 150296 | 0 |
| h1-reuse-10 | 375896 → 376406 | 678 | 82 | 152776 → 153032 | 0 |
| h1-reuse-body | 330824 → 331094 | 870 | 82 | 150520 → 150776 | 0 |
| h2-stream | 210715 → 210686 | 6 → 8 | 16 | 224 | 0 |
| join | 3369 → 3332 | 8 → 10 | 0 | 0 | 0 |
| lock | 3849 → 3700 | 72 → 74 | 0 | 0 | 0 |
| notify | 15557 → 13628 | 264 → 266 | 1 | 368 | 0 |
| select | 2105 → 2068 | 8 → 10 | 0 | 0 | 0 |
| semaphore | 4409 → 4372 | 104 → 106 | 0 | 0 | 0 |
| spawn | 23242 → 24114 | 360 → 362 | 22 | 856 | 0 |
| timeout | 5737 → 5812 | 72 → 74 | 0 | 0 | 0 |
| timer-arm | 10742 → 10836 | 118 → 120 | 3 | 1464 | 0 |
| timer-cancel | 6541 → 6477 | 64 | 0 | 0 | 0 |
| timer-fire | 10843 → 10965 | 158 → 160 | 0 | 0 | 0 |
| tls-record | 155170 → 149874 | 1286 → 1288 | 64 | 8416 | 0 |
| wake | 5001 → 5172 | 104 → 106 | 0 | 0 | 0 |
| ws-message | 320386 → 322168 | 104 → 106 | 34 | 262308 | 0 |

## Fixed-clock Checks: owner disposition

[Public Checks 53324736637](https://github.com/mkusaka/ritsu/actions/runs/53324736637)
counted `22e4bfa3` on both architectures with Rust 1.101.0. These are 16-operation
windows before the public sleep-floor port. The table compares the `ritsu` arm
with the reference and tolerance already used by the job, not with `proto-lazy`.
`allow` rows are observations, not denied rows. No reference or tolerance was changed.

| Architecture | Operation | Unit | Present | Limit | Public | Level |
| --- | --- | --- | ---: | ---: | ---: | --- |
| x86_64 | broadcast | rmw | 168 | 168 | 170 | deny |
| x86_64 | channel | instructions | 6112 | 6112 | 6116 | deny |
| x86_64 | channel | rmw | 72 | 72 | 74 | deny |
| x86_64 | echo-script | rmw | 8 | 8 | 10 | deny |
| x86_64 | file-read | instructions | 19763 | 20176 | 25233 | allow |
| x86_64 | file-read | rmw | 301 | 310 | 344 | allow |
| x86_64 | h1-first-1 | bytes | 298832 | 298832 | 299088 | deny |
| x86_64 | h1-first-1 | instructions | 168866 | 168866 | 169559 | deny |
| x86_64 | h1-first-1 | rmw | 1048 | 1048 | 1050 | deny |
| x86_64 | h1-first-10 | bytes | 301568 | 301568 | 301824 | deny |
| x86_64 | h1-first-10 | instructions | 252418 | 252418 | 253111 | deny |
| x86_64 | h1-first-10 | rmw | 1048 | 1048 | 1050 | deny |
| x86_64 | h1-first-body | bytes | 299312 | 299312 | 299568 | deny |
| x86_64 | h1-first-body | instructions | 208738 | 208738 | 209543 | deny |
| x86_64 | h1-first-body | rmw | 1240 | 1240 | 1242 | deny |
| x86_64 | h1-reuse-1 | bytes | 150040 | 150040 | 150296 | deny |
| x86_64 | h1-reuse-1 | instructions | 133510 | 133510 | 133870 | deny |
| x86_64 | h1-reuse-10 | bytes | 152776 | 152776 | 153032 | deny |
| x86_64 | h1-reuse-10 | instructions | 217062 | 217062 | 217422 | deny |
| x86_64 | h1-reuse-body | bytes | 150520 | 150520 | 150776 | deny |
| x86_64 | h1-reuse-body | instructions | 173382 | 173382 | 173854 | deny |
| x86_64 | h2-stream | rmw | 6 | 6 | 8 | deny |
| x86_64 | join | rmw | 8 | 8 | 10 | deny |
| x86_64 | lock | rmw | 72 | 72 | 74 | deny |
| x86_64 | notify | rmw | 264 | 264 | 266 | deny |
| x86_64 | select | rmw | 8 | 8 | 10 | deny |
| x86_64 | semaphore | rmw | 104 | 104 | 106 | deny |
| x86_64 | spawn | instructions | 19616 | 19616 | 19919 | deny |
| x86_64 | spawn | rmw | 360 | 360 | 362 | deny |
| x86_64 | timeout | instructions | 5170 | 5170 | 5382 | deny |
| x86_64 | timeout | rmw | 72 | 72 | 74 | deny |
| x86_64 | timer-arm | instructions | 9902 | 9902 | 10005 | deny |
| x86_64 | timer-arm | rmw | 118 | 118 | 120 | deny |
| x86_64 | timer-fire | instructions | 9708 | 9708 | 9830 | deny |
| x86_64 | timer-fire | rmw | 158 | 158 | 160 | deny |
| x86_64 | tls-record | instructions | 139633 | 139633 | 140113 | deny |
| x86_64 | tls-record | rmw | 1286 | 1286 | 1288 | deny |
| x86_64 | wake | instructions | 4434 | 4434 | 4614 | deny |
| x86_64 | wake | rmw | 104 | 104 | 106 | deny |
| x86_64 | ws-message | instructions | 49106 | 49106 | 49989 | deny |
| x86_64 | ws-message | rmw | 104 | 104 | 106 | deny |
| aarch64 | broadcast | instructions | 12750 | 12760 | 12851 | allow |
| aarch64 | broadcast | rmw | 201 | 203 | 208 | allow |
| aarch64 | channel | instructions | 7809 | 7817 | 7951 | allow |
| aarch64 | channel | rmw | 105 | 107 | 112 | allow |
| aarch64 | echo-script | instructions | 4877 | 4877 | 4986 | allow |
| aarch64 | echo-script | rmw | 13 | 13 | 20 | allow |
| aarch64 | file-read | instructions | 22929 | 22946 | 29321 | allow |
| aarch64 | file-read | rmw | 332 | 336 | 379 | allow |
| aarch64 | h1-first-1 | bytes | 298832 | 298832 | 299088 | deny |
| aarch64 | h1-first-1 | instructions | 160178 | 160204 | 160915 | allow |
| aarch64 | h1-first-1 | rmw | 1053 | 1060 | 1077 | allow |
| aarch64 | h1-first-10 | bytes | 301568 | 301568 | 301824 | deny |
| aarch64 | h1-first-10 | instructions | 237282 | 237298 | 238129 | allow |
| aarch64 | h1-first-10 | rmw | 1053 | 1057 | 1068 | allow |
| aarch64 | h1-first-body | bytes | 299312 | 299312 | 299568 | deny |
| aarch64 | h1-first-body | instructions | 200562 | 200586 | 201484 | allow |
| aarch64 | h1-first-body | rmw | 1245 | 1251 | 1260 | allow |
| aarch64 | h1-reuse-1 | bytes | 150040 | 150040 | 150296 | deny |
| aarch64 | h1-reuse-1 | instructions | 120051 | 120096 | 120305 | allow |
| aarch64 | h1-reuse-1 | rmw | 676 | 686 | 696 | allow |
| aarch64 | h1-reuse-10 | bytes | 152776 | 152776 | 153032 | deny |
| aarch64 | h1-reuse-10 | instructions | 197000 | 197027 | 197482 | allow |
| aarch64 | h1-reuse-body | bytes | 150520 | 150520 | 150776 | deny |
| aarch64 | h1-reuse-body | instructions | 160270 | 160353 | 160765 | allow |
| aarch64 | h2-stream | instructions | 61830 | 61830 | 61962 | allow |
| aarch64 | h2-stream | rmw | 11 | 11 | 18 | allow |
| aarch64 | join | instructions | 4385 | 4389 | 4488 | allow |
| aarch64 | join | rmw | 41 | 42 | 48 | allow |
| aarch64 | lock | instructions | 5297 | 5305 | 5384 | allow |
| aarch64 | lock | rmw | 105 | 107 | 112 | allow |
| aarch64 | notify | rmw | 297 | 299 | 305 | allow |
| aarch64 | select | instructions | 3137 | 3141 | 3240 | allow |
| aarch64 | select | rmw | 41 | 42 | 48 | allow |
| aarch64 | semaphore | instructions | 6241 | 6246 | 6344 | allow |
| aarch64 | semaphore | rmw | 137 | 138 | 144 | allow |
| aarch64 | spawn | instructions | 24528 | 24541 | 24839 | allow |
| aarch64 | spawn | rmw | 396 | 399 | 405 | allow |
| aarch64 | timeout | instructions | 7985 | 7994 | 8232 | allow |
| aarch64 | timeout | rmw | 105 | 107 | 112 | allow |
| aarch64 | timer-arm | instructions | 10710 | 10721 | 10833 | allow |
| aarch64 | timer-cancel | instructions | 5876 | 5879 | 5956 | allow |
| aarch64 | timer-fire | instructions | 10337 | 10343 | 10671 | allow |
| aarch64 | timer-fire | rmw | 159 | 161 | 162 | allow |
| aarch64 | tls-record | instructions | 138060 | 138108 | 139020 | allow |
| aarch64 | wake | instructions | 7073 | 7079 | 7528 | allow |
| aarch64 | wake | rmw | 137 | 139 | 144 | allow |
| aarch64 | ws-message | instructions | 50463 | 50472 | 52104 | allow |
| aarch64 | ws-message | rmw | 109 | 111 | 118 | allow |

The earlier `file-read` window was 29,721 → 35,481 instructions,
310 → 344 RMWs and 113 → 114 system calls. With the fixed-clock fixture,
x86-64 is 19,763 → 25,233 instructions, 301 → 344 RMWs, 114 → 144 calls;
ARM64 is 22,929 → 29,321 instructions, 332 → 379 RMWs, 113 → 116 calls.
The x86 per-function map attributes 32 RMWs and 1,232 instructions to
`Alarm::update` (one lock pair on each of 16 timer-free waits), and 66
RMWs / 1,341 instructions to `Queue::wait` versus 32 / 1,231 at the
present wrapper plus 30 / 735 in its condition-variable wait. These are
callee-attribution changes, not additive net deltas. The old +1 call and
fixed-clock x86 +30 calls are not a portable cost prediction.

The Linux local driver now skips the serialized timerfd alarm update
when its owner has no deadline. The local executor is the only registrar
for that queue; a foreign file completion can still ring its eventfd, and
any pending local timer still gets the regular timed wait. This cuts the
unneeded lock, not the event wait or completion notification. Expect the
alarm-lock counts to disappear, not a recovered syscall or a qualifying
file-read result without a Linux receipt. Shared runtime and fallback
queues still perform the guarded recheck.

The constant +2 RMWs come from `Poller::enter` installing a clone of
`Arc<Seat>` in `crates/ritsu/src/core/executor.rs:121` and `Restore::drop`
releasing it when it restores the previous TLS slot at line 31. Keep this
owner reference across nested runs and unwinding. `Queue::wait` itself
still has two RMWs in both same-shaped echo and H2 windows.

Fixed-clock TLS record is 139,633 → 140,113 x86-64 instructions; the
[base job](https://github.com/mkusaka/ritsu/actions/runs/53324678850) also
missed its x86 instruction ceiling, at 139,857. The older apparent TLS
saving is not a fixed-clock pass. The public Linux gross allocation count
screen also reported 5.607/5.690 per H1 request (limit 5.1) and 11.325 per
connection open (limit 10.5); those are separate from the deterministic
windows. With `bf9c9e72` in `99869c71`, the [Linux counts job](https://github.com/mkusaka/ritsu/actions/runs/53328176568/job/165152745101)
reports 2.11 calls per 1 ms sleep (limit 2.7; previously 4.096) and 3.24 per
HTTP request (limit 6.8; maximum reported 3.8; previously 7.188). The same
job still denies 5.989/5.986 allocations per request, 11.325 per connection
and 11.786 calls per accepted connection (limit 11.3). Retaining a small
single-waiter row avoids dropping its buffer on each readiness edge, and
an uncharged native accept now registers only when needed. Neither change
has a hosted count receipt here; charged accepts keep their seat registered.

The owner plans to warn above baseline instructions and deny above +2%.
For the old x86 TLS baseline of 139,633, the base's +224 instructions
are +0.16%; the public +480 are +0.34%. This does not convert the old
exact-limit failures into passes. The instruction policy was not changed
here; RMWs, allocations, bytes and system calls still require exact counts.

## Public repair count replay

[Linux Counts at `8eeaa30b`](https://github.com/mkusaka/ritsu/actions/runs/53336341553/job/165178693745)
uses the same ceilings and workloads as `99869c71`:

| Gate | Before → after | Source and remaining work |
| --- | --- | --- |
| Accepted connection calls, limit 11.3 | 11.786 → 8.24 (upper envelope 8.8) | `crates/ritsu/src/io/driver.rs:43–48` leaves uncharged accepts unregistered until WouldBlock. The `epoll_ctl` pair per connection disappeared from the listed trace; the `epoll_pwait` row fell from 3.00 to 2.01. The whole-process change is −3.55 calls, not a universal per-accept saving. |
| H1 allocations per request, limit 5.1 | 5.989 / 5.986 → 5.000 / 5.000 | `crates/ritsu/src/core/waiters.rs:302–311` keeps a small row after taking a single waiter, avoiding its next allocation. |
| H1 allocations per connection, limit 10.5 | 11.325 → 11.320 | Still +0.820. `crates/ritsu/src/core/source.rs:205` calls `Table::holding`; `crates/ritsu/src/core/waiters.rs:323` boxes the promoted table even before the first waiter. A charged accept cannot use the uncharged path: `Keep` must retain the seat after descriptor teardown and until its last owner leaves. |

For allocation attribution, compare three `counts http` invocations per
build on macOS ARM64 with stable 1.101.0: `cargo +stable build --release
--locked -j4 --manifest-path perf/baseline/Cargo.toml --bin counts`, then
run `counts http` from the resulting release directory. Measure the
unchanged fixture (2,000 requests per head width, 200 connection opens).
With just the waiter and accept cuts reversed, both request widths measured
5.931–5.973 and 5.963–5.988, and all three connection windows gave 12.325.
`8eeaa30b` gave 5.000 for all requests and 12.320–12.330 for opens. In a
disposable control changing only `Table::Many` to inline its two rows,
requests stayed at 5.000 and opens fell to 11.320–11.335: one fewer open
allocation by median, not a Linux pass. Do not inline the entire table in
production: it enlarges every ordinary readiness object. Instead permit a
held seat in the small readiness form and carry it into the promoted table
only when necessary. Check the ordinary-source bytes, both split/drop orders, failed registration, and
the exact Linux ceilings before adoption.

The follow-up stores the seat in the unused inline write-waiter slot and
transfers it on promotion. The same three macOS runs at the repaired tree
reported 10.315–10.330 allocations per connection, median 10.325 (−2.000
from 12.325). The idle read avoids both the box and its first read-row
allocation. Both request widths remained at 5.000, and the inline source
size check was unchanged. This is a local census, not a Linux gate receipt.

The memory gate's extra 13 bytes were not another submitted future. The
macOS debug trace shows `std::sys::pal::unix::stack_overflow::thread_info::set_current_info`
cloning the thread name into `Box<str>` in `Thread::new::thread_start`.
The length matches the default `ritsu-lookout` name from
`crates/ritsu/src/core/runtime.rs:2087`, not the fixture's worker or libtest
name. The [Linux x86-64 release job](https://github.com/mkusaka/ritsu/actions/runs/53336341553/job/165178364323)
observed the same one-call, 13-byte site without resolved frames; the debug
job and both ARM64 runs saw only the 80-byte submission. Record one observed
13-byte cold-thread allocation separately. The process census now reports
`runtime-start` through a worker probe and the lookout's startup receipt;
only then does it warm and measure spawn. On macOS ARM64 the startup row
reported 46–49 calls and 8,119–8,295 bytes over eight release runs. Every
spawn remained at exactly one call and 80 bytes. No startup allocation
was filtered out and no spawn limit changed.

## Rejudge the hosted receipts under the morning rule

The x86-64 apt retry **succeeded** on both previous candidate jobs; the
`libc6-dbg` 404 was on the first install, not the final failure. The
[public x86-64](https://github.com/mkusaka/ritsu/actions/runs/53343842845/job/165202390085)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53343842845/job/165202390105)
artifacts both identify `9931cb40`, stable 1.101.0, and 16 operations per
window. Apply `44b3fd8e`'s ledger and instruction rule to those samples:
warn on instruction increases through `floor(1.02 × baseline)`, then
deny; exact counters keep their existing levels. This is a rejudge, not
measurement of the morning merge. ARM64 has no denies; its atomics are
report-only, not proof that x86 RMWs pass.

**Exact counters (reference → observed):**

| Metric | Rows still denied | Attribution |
| --- | --- | --- |
| x86-64 RMWs | `broadcast` 168→170; `channel` 72→74; `echo-script` 8→10; `h1-first-1` and `h1-first-10` 1,048→1,050; `h1-first-body` 1,240→1,242; `h2-stream` 6→8; `join` 8→10; `lock` 72→74; `notify` 264→266; `select` 8→10; `semaphore` 104→106; `spawn` 360→362; `timeout` 72→74; `timer-arm` 118→120; `timer-fire` 158→160; `tls-record` 1,286→1,288; `wake` 104→106; `ws-message` 104→106. | The local-owner `Arc<Seat>` increment at `crates/ritsu/src/core/executor.rs:121` enters the TLS slot; restoring it at line 31 releases that reference. Each full window enters and leaves once. Do not charge that pair to the protocol operation or raise its limits. |
| Bytes | None on either architecture. | The older H1 +256 per window no longer denies. For `h1-first-1`, 298,832 allowed vs 298,704 measured on both architectures; the virtual/real registration share storage at `crates/ritsu/src/io/clock.rs:68–78`. |
| Allocations and reallocations | None in the deterministic deny rows. | Separate [Linux gross Counts](https://github.com/mkusaka/ritsu/actions/runs/53343842845/job/165202742821) also passed at `9931cb40`: 5.00 per H1 request and 9.34 per connection open (limits 5.1 and 10.5). Reusing the inline write slot for the seat avoids the boxed rows on the initial read (`crates/ritsu/src/core/waiters.rs`, `Table::holding`); the separate append/request gates are unchanged. |
| Syscalls | None in the deterministic deny rows. | `file-read` went from 144 to 114 x86 calls and 344 to 312 RMWs across the local alarm-lock repair. The new gross Linux Counts reported 8.28/11.3 per accepted connection, 4.43/6.8 per HTTP request and 2.12/2.7 per sleep. |

**Instructions still denied on x86-64 (reference → observed; ceiling):**

| Window | Count per 16 | Line-level attribution in the archived map |
| --- | ---: | --- |
| `spawn` | 19,600 → 20,191; 19,992 | `crates/ritsu/src/executor.rs:573` is the specialized local drive loop (+2,403 gross); `:461` submits the local job inside the fixture. The loop and fixture wrapper are the growing sites, not an extra heap call. |
| `timeout` | 5,170 → 5,382; 5,273 | `crates/ritsu/src/time/limit.rs:104` materializes the timer for a pending operation; `crates/ritsu/src/io/clock.rs:106` retires it (+352 gross). The specialized fixture wrapper also grew. |
| `timer-arm` | 9,902 → 10,326; 10,100 | `crates/ritsu/src/io/clock.rs:136`, the timer poll and registration branch (+496 gross). |
| `timer-fire` | 9,708 → 9,996; 9,902 | `crates/ritsu/src/io/clock.rs:106`, where the timer removes its registration (+672 gross). |
| `wake` | 4,434 → 4,614; 4,522 | The local drive loop at `crates/ritsu/src/executor.rs:573` (+995 gross) and the wake fixture wrapper grew. |

Gross symbol growth is not an additive net cost or evidence that changing
one line will recover the entire overage. TLS instructions are warnings:
base 139,857 and public 140,257, against 139,633 and a 142,425 ceiling.
The base's only old x86 denial becomes a warning. The public denial count
is 24 under the morning rule, not a qualification. The new full Checks
must measure the merged sources before restating any of these deltas.

## Fresh morning receipt: 22 x86-64 denies

[Checks 53349260120](https://github.com/mkusaka/ritsu/actions/runs/53349260120),
artifact `operation-costs-ubuntu-24.04`, identifies `fea9aa21`, official
Rust 1.101.0, `fixed-clock-v1`, and 16 operations per window. Main is
`44b3fd8e`'s recorded reference, not a new measurement. Instructions warn
above that value and deny above `floor(1.02 × main)`; the other counters
keep their exact limits. The job's executed-symbol map agrees with the
archived source links. These are pre-noon measurements, not the post-merge
verdict.

`Seat` below means `Poller::enter` at `crates/ritsu/src/core/executor.rs:121`
clones the local `Arc<Seat>` into TLS and `Restore::drop` at line 31 restores
the prior owner and drops the new reference. This keeps the local driver
owner live across the entered scope, including nested polling and unwind.
The pair is once per complete window, not once per operation. Removing it
would need another ownership mechanism; shortening the lifetime or moving
the boundary outside the measured window is not a repair.

| Operation and metric | Main | Candidate | Limit | Source and cause |
| --- | ---: | ---: | ---: | --- |
| `broadcast` RMW | 168 | 170 | 168 | Seat |
| `channel` RMW | 72 | 74 | 72 | Seat |
| `echo-script` RMW | 8 | 10 | 8 | Seat |
| `h1-first-1` RMW | 1,048 | 1,050 | 1,048 | Seat |
| `h1-first-10` RMW | 1,048 | 1,050 | 1,048 | Seat |
| `h1-first-body` RMW | 1,240 | 1,242 | 1,240 | Seat |
| `h2-stream` RMW | 6 | 8 | 6 | Seat |
| `join` RMW | 8 | 10 | 8 | Seat |
| `lock` RMW | 72 | 74 | 72 | Seat |
| `notify` RMW | 264 | 266 | 264 | Seat |
| `select` RMW | 8 | 10 | 8 | Seat |
| `semaphore` RMW | 104 | 106 | 104 | Seat |
| `spawn` RMW | 360 | 362 | 360 | Seat |
| `timeout` RMW | 72 | 74 | 72 | Seat |
| `timer-arm` RMW | 118 | 120 | 118 | Seat |
| `timer-fire` RMW | 158 | 160 | 158 | Seat |
| `tls-record` RMW | 1,286 | 1,288 | 1,286 | Seat |
| `wake` RMW | 104 | 106 | 104 | Seat |
| `spawn` instructions | 19,600 | 20,191 | 19,992 | Local drive loop (`crates/ritsu/src/executor.rs:573`, +2,403 gross) and submission wrapper (`:461`). |
| `timer-arm` instructions | 9,902 | 10,326 | 10,100 | Timer poll and registration (`crates/ritsu/src/io/clock.rs:136`, +496 gross). |
| `timer-fire` instructions | 9,708 | 9,996 | 9,902 | Timer registration removal (`crates/ritsu/src/io/clock.rs:106`, +672 gross). |
| `wake` instructions | 4,434 | 4,614 | 4,522 | Local drive loop (`crates/ritsu/src/executor.rs:573`, +995 gross) and wake fixture wrapper. |

No requested-byte, allocation, reallocation, or syscall deny. Unlike the
archived receipt, `timeout` instructions are a warning (5,238 vs 5,170;
limit 5,273) and `ws-message` RMWs are below the 104 ceiling (14). The four
instruction attributions identify growing paths, not the net contribution
of each line. No additional reduction was verified without changing the
ownership, clock or attendance premises. Keep all references unchanged.

## Where the counts grew

Function deltas below join the archived map against
`5bcd3bed:perf/baseline/costgate-functions.json` on operation, metric and
symbol. These are gross increases, not a sum of net changes: inlining and
moving code between symbols affect attribution. File and line are for
`5bcd3bed` unless stated otherwise.

| Operations | Growing site | Interpretation |
| --- | --- | --- |
| H1 first, including body | `Limit::timer` (`crates/ritsu/src/time/limit.rs:104`, +2,576 / +3,296 instructions); `Monotonic::new` (`crates/ritsu/src/time.rs:68`, +3,552 / +4,736 attributed) | Clock work moved among callees; not all of this is new work. Even the buffered fixture goes through timeout wrappers (`Transport::fill`, `crates/ritsu-http/src/transport.rs:179`). |
| H1 reuse, including body | Same sites, +1,130 / +1,850 at `Limit::timer`; `Timer::remove` (`crates/ritsu/src/io/time.rs:310`), +1,173 / +1,557 attributed | All six H1 cells add 256 bytes with unchanged allocation count (16 bytes per operation). The boxed handler site is `server.rs:1112` → `transport/futures.rs:23`. Its I/O futures carry timeout state. The fixed-clock build enables `ritsu/test-clock`; `22e4bfa3:crates/ritsu/src/io/clock.rs:64–75` stores a virtual `Option<Key>` alongside the system deadline. The repair shares the slot at `io/clock.rs:68–78`, with a 48-byte limit for the timer. The layout test is not a paired fixed-clock H1 byte receipt. |
| TLS record | `Sending::drop`, `Shared::{sending,poll_parts}` (`crates/ritsu-tls/src/stream.rs:158,355,456`): +2,832, +768 and +1,712 instructions | Net instructions went **down** by 5,296; the denied +2 RMWs also occur in the executor wait below. The fixture uses an in-memory transport; it does not prove a socket or crypto regression. |
| WS message | `Timer::remove` (+1,152), `Frames::load` (`crates/ritsu-ws/src/outgoing.rs:363`, +976), `Limit::timer` (+624); flush turn (`crates/ritsu-ws/src/connection.rs:268`, +80 in `flush`) | About +0.56% net instructions; no new allocation or system call. A future change to the flush bound is outside this comparison. |
| Echo, broadcast, channel, H2, join, lock, notify, select, semaphore; also first H1, TLS and WS | The new specialized `Queue::wait` (`crates/ritsu/src/executor.rs:91` in the merged rehearsal) appears as +2 RMWs in a symbol-name join | The old specialization also has two; matching the fixed-clock call sites attributes the net +2 to a different pair of owner operations, above. Do not charge it to HTTP/2 frame handling. Leave common executor accounting to the owner. |
| Spawn, wake | `LocalQueue::run_until_with_spin_budget` (`crates/ritsu/src/executor.rs:573`), +2,403 / +995; the spawn specialization also moves work into `spawn_local` | Net +872 / +171 instructions and +2 RMWs. Leave the executor path to the owner. |
| Timeout, timer arm, cancel, fire | `Limit::timer` +720 in timeout; timer `poll` (`crates/ritsu/src/io/time.rs:331`), +176 in arm; `Timer::remove` +720 in cancel and +576 in fire | Different inlining as well as changed timer attendance; cancel passes. Repeat under the fixed-clock build. |
| File read | `Queue::wait` +1,341, `Alarm::update` (`crates/ritsu/src/core/sys/alarm.rs:30`) +1,232 instructions | Only row with a system-call increase (+1); leave the asynchronous file/park path to the owner. |

For static source evidence, run `python3 scripts/ir-debug.py --manifest-path
perf/connmem/Cargo.toml --bin cost-work --no-default-features --features
cost-counts,cost-gate --toolchain stable --json` with the file and line ranges
above. The local release build resolved `Limit::timer` and `Monotonic::new`;
the TLS and WebSocket ranges also show inlined coverage. Static IR does not
supply executed Linux instruction counts, and callgrind's symbol map alone
cannot assign a change to a single source statement.

The focused public changes avoid reentering an already materialized timer
or creating one for `timeout_at(None, _)` under `test-clock`, and compute a
WebSocket output slice only when a new turn is needed. Absolute deadlines
still capture the test clock before polling the operation; output scheduling
and close deadlines are unchanged. Main `6ccab513` subsequently brought the
bounded flush, its empty-queue fast exit (`8d8d4237`), and main's independently
qualified HTTP byte and x86 spawn reference rows. No limit or reference row
was set by this rehearsal. A TLS inlining trial showed no change
in cost sites for `sending` in a paired local release IR build; `poll_parts`
had no out-of-line body in that build. The hint was dropped: the new Linux
fixture still owes the TLS count, and there is no demonstrated TLS-specific
repair for the shared +2 RMWs. The [public alarm port](candidate-3-sleep-parity.md)
is present in source; the Linux sleep and HTTP call limits still need replay.
