# What pays for a shared sleep?

## Rules fixed before the five-host pilot

The [first trial](sleep-floor.md#six-host-results) beat Tokio at one
outstanding timer but missed concurrent CPU, lateness and echo. Do not
adopt it. Keep all replacement limits against present and Tokio unchanged.
This screen only compares parts against the moving base. No freeze.

Run `prototype.yml` with `replacement_pilot=sleep-parts`, `groups=[]`,
`checks=false` on five free Ubuntu 24.04 hosts each of x86-64 and ARM64,
Rust 1.101.0, two workers on two logical CPUs with separate physical CPUs
for load generation. [The harness](../perf/sleep_parts.py) builds each arm
at the same path. All use the merge at `63f28e54` including the new public
join key; the following substitutions affect only disposable builds.

| Arm | What changes | Contrast |
| --- | --- | --- |
| `base` | Shared scheduler at `8e048a96` | Control |
| `mark` | Record the current task waker as at `4dccfc00` | Poll bookkeeping alone |
| `offer` | Mark plus the old singleton offer inside a poll | Offer alone vs base; incremental vs mark |
| `wait` | Mark plus deferral to checked park, timerfd | Self wait alone vs base; incremental vs mark |
| `pair` | Both, timerfd | Interaction; compare to wait and offer |
| `api` | Pair but require `epoll_pwait2`, still arm timerfd | Change the syscall even for echo |
| `old` | Original combination at `4dccfc00` | Fold short deadline into timeout vs api |
| `trial` | Repaired protocol below, timerfd | Portable candidate |
| `direct` | Repaired protocol, short timeout as in old | Clock choice on the same protocol |
| `rescan`, `relock` | Trial restoring unconditional later-registration cover or locked cancellation respectively | Cost of each local repair at 100 and 10,000 |

**Echo.** At 5,000/s, single and burst with 64 and 1,000 connections, run
all arms through `direct` twice each in reverse orders, 10 s per process,
500 ms warm-up for timing, `small_load_ok`. Separate strace runs, 50,000
checked replies. Retry an invalid echo window once, record every rejection;
never rerun a valid window. Missing pairs mean no verdict. For each metric
(calls, CPU, p99) divide the two-run trial mean by the two-run base mean on
each host, then take the median across five. Compute the high/low duplicate
ratio on each host for each arm. **Worse** means strictly above the largest
of 1.01 and the two arms' median duplicate ratios. Do not pool spreads across
cells, architectures or metrics. Report all ratios, not just misses. A small
excess not distinguishable from duplicate spread does not identify a cause.
Predict the old waker clone costs CPU even on polls without timers; the
choice of timeout itself should not add a call to timer-free echo.

**Sleep.** Three rounds, host medians first. Repeat the first pilot's untraced
CPU slopes (500→3,000 serial, 50→500 and 10→60 per concurrent task) and
p99 and worst lateness (1,000 serial observations; long concurrent series).
The CPU includes the population harness in concurrent cells. Compare serial
CPU to Tokio and counts to 2.7. Compare p99 to the base and 100 µs, reporting
maxima even if p99 passes. Prefer timerfd if it restores latency within the
serial CPU and count limits. An unsupported syscall cannot be the only path.
Repeat the separate 500→1,000 strace slopes for serial sleep and the
`43cf6c08` HTTP/1.1 adapter rehearsal (≤6.8 calls/request).

**Steady counts.** No difference of whole processes. In a separate process
have all tasks complete at least five sleeps, then count syscall entries
between two stdout marker writes over two seconds. Exclude both markers and
resumed halves, include the coordinator's sleep. Divide by the change in
per-task completion counters across the markers. Require every task to
advance. This counts traced work, not an estimate of native CPU. Per-task
snapshot reads and write interception can skew the edges; retain the totals
and smallest per-task delta. Never replace a failed window with zero.

**Attribution.** In separate builds with line tables, link the [PC sampler](../perf/sleep_profile.c)
into the moving probes. Sample `sleep-10000` for 200 turns per task, three
times. Use the innermost identifiable inline frame to separate tree work
(add, detach, cancel), deadline scans and attendance, scheduling queues,
wake/dispatch and other or unresolved PCs. Compare the two one-change
reversals against the plain trial, not against sampled timing. Expect scans
and cancelling already detached entries to cost more when stores are busy.
A sampled PC is not an elapsed-time charge: the histogram excludes shared
libraries, has finite resolution and can lose racing increments. No inference
about kernel stacks, and no change to the timer structure on this evidence.

## Who owes help

The [schedule model](../scripts/models/self_wait.py) precedes the repair.
A clock read every 32 turns can miss even the first 3 ms at 100 µs per
turn. Read each shared candidate turn, including with no source. For two
workers, if a computing peer just missed the publication, the first patrol
records the turn, the next steals on the unchanged turn. At most two
1 ms intervals plus two 100 µs boundaries leave 800 µs for dispatch,
visibility, queueing and other overhead. A sleeping peer must see the offer
on recheck or be called; a search in progress owes completion. A worker must
offer any remaining movable work *before* polling something that may block.
There is no finite wall bound with arbitrary OS starvation, blocking locks,
a backlog of arbitrary polls or no eligible worker. A free worker here has
the CPU and bounded turns to service the offer, not just a thread ID.

A foreign callback can wake just one task and then wait for it. Offer even
one movable publication, including a local spawn outside a poll. The only
exception for local delivery is a sole callback with the same vtable as an
actual runtime task waker and the same data address as the runnable it
scheduled. The cache is a hint: a different vtable forces an offer. A
multi-callback batch cannot use this exception. Compare addresses only;
the poll owns its waker, and no pointer is dereferenced. As with `will_wake`,
self deferral requires both identities during an active poll. A guard clears
poll state on unwind. The tests for a bare clock budget and one forwarded
wake without the lookout both failed on the previous code (exit 101).

An outside registrar cannot wait on its next turn. For a new minimum it
requests an event worker even if the lookout already has an early enough
clock, then records independent coverage. The existing two-task blocking
callback test twice caught delivery on the lookout without this rule.

Only the registering worker can defer a minimum of its own store. A later
foreign registration there still needs cover in that turn; outside it the
previous turn already transferred cover. Renewal still covers independently.
Skip locking to cancel only when the published minimum is **strictly later**
than the key: that key cannot be live. Equal or saturated times still use
the locked path. This assumes the existing store publication order, not a
new proof of its memory model. Test equal deadlines and the last use credit.

Test 200 blocks per shape on two CPUs, one CPU and half quota (50/100 ms on
one CPU, require actual throttling). In addition to the original child,
socket and timer fixtures, remove the far timer for a bare child and time
resumption after a callback forwards one wake then blocks for 50 ms. Require
zero loss and **every** held p99 ≤3 ms after subtracting only observed
throttling. Keep unadjusted values. Tests and a bounded model are not proofs.

## Pilot log

The first [dispatch](https://github.com/mkusaka/ritsu/actions/runs/53259751497)
at `35311290` could not link the ARM64 profile probe. The sampler object came
after libc, so the link missed the stack guard. Repeat the libc linker script
after that object without disabling stack protection. Retry only ARM64 with
`runner=github-arm64`; do not rerun valid x86-64 measurements. No change to
any timed executable or the count method.

**Overlap with the burst lane:** `runtime.rs` (poll, offer and patrol),
`task.rs` (waker identity only), `driver.rs` (delivery and timers), the
prototype feature list and two pilot workflow files may need coordination.
At `aa3abd89` the direct overlap is `Shared::schedule` (its new borrowed
`current` versus our singleton test), plus both workflow files and the
ledger. No change here to task transitions, queue internals, readiness,
lock types or atomic orderings. The local timer optimization is in `timers.rs`.
