# How we work on Ritsu

Start with [status](status.md) to see what is open and [Contributing](../CONTRIBUTING.md)
for setup. Before taking a task, check the [roadmap's ownership table](plan.md#parallel-work-and-integration-order).

## What wins when goals conflict

1. Correctness and security.
2. p99 latency and how soon a blocked worker gets help.
3. CPU cost and throughput.
4. Number of features.

Keep the API simple at every step. Simplicity is a constraint, not a trade.

## Take one question from idea to main

1. **Idea:** the proposer adds one row to the [trial board](trials/README.md)
   at proposal time. Put public features in [feature candidates](feature-candidates.md).
2. **Trial:** before building, the owner compares [rejected rows](trials/README.md#rejected),
   says what differs, and checks for an existing tool or runtime. Start a
   [trial page](trials/TEMPLATE.md) with the cheapest refuter, fixed limits,
   baseline, validity rules and a breaking schedule. Each new attempt adds
   a dated round on the same idea page: say what changed and never overwrite
   an earlier round. Change one thing and plant a fault to verify the check can see it.
3. **Result:** the runner records the exact builds, hosts and runs. Pair rounds
   on each host, include independent same-binary duplicate starts, and keep
   negative and undecided results on the trial page.
4. **Decision:** the owner records the verdict in the [decision log](decisions.md#decision-log)
   and moves the existing board row, updating its round count and latest stage
   in the same commit. A rejected row keeps
   its numbers and reopening condition. The integrator decides what lands.
5. **Next idea:** the owner links the next board ID or says when to revisit.
   Move lasting lessons into the [performance guide](performance-guide.md)
   or [principles](principles.md); keep raw evidence on its trial page.
   Follow the [definition of done](plan.md#definition-of-done) before landing.

## People and trains

Workers use separate branches and worktrees. Agree on shared contracts before
editing them. Get a second opinion on a hard design: give the reviewer a fair
chance to try it, test an alternative or show where it breaks. A core
replacement needs an independent audit. One integrator decides what goes in,
keeps [status](status.md) current and is the only person who moves `main`.

A train combines one hot-path branch and one or two disjoint branches. Review
and run the [entry checks](ci.md#before-pushing-and-landing) on each branch,
then run full Checks on the combined candidate. Repair the whole failure
list in one batch. Move `main` only forward, to the exact commit that passed.
Check the remote head before pushing; never force-push.

Use the [quick checks before pushing](ci.md#before-pushing-and-landing); leave
heavy checks to CI. Cancel superseded runs. Do not poll CI in a loop: the API
limit is shared. Reuse the build directory and Cargo cache; do not start a
second build directory. Remove a worktree once its work has landed.

## Turn a finding into a guard

Name the guard in the evidence, or say why none fits. Use the lowest rung
that catches the fault: a type that rules it out, a lint, a test macro, a
recorded count, a release binary check, or a model or proof. Follow the
[guard review](finding-guards.md#adopt-a-guard): start at `warn`, review hits
and deny only when there are no open hits. A false alarm blocks promotion to
a gate; repair the check, not the limit. One unchanged WebSocket count rose
by 42 instructions when a clock addition carried into the next second. The
[repair pins the clock](https://github.com/mkusaka/ritsu/commit/92242e4685d74b8dec43cf652081dc344f32ce403e483294cb5519a3ff947ea5)
instead of adding a tolerance.

## Measure performance

Pick a tool for the question; the [performance guide](performance-guide.md#pick-a-tool-for-the-question)
has recipes and limits.

| Question | Tool |
| --- | --- |
| Can the compiler flag this known source defect? | [Scoped typed Clippy and source lints](finding-guards.md) after a failing historical replay and a clean control. They do not measure work. |
| What happens at a deadline, and how often is the observer told? | [Stopped clock replays](http-deadlines.md#http1-client-deadline-replay) and [`scopebudget::assert_wakes!`](scopebudget.md). An observer wake is not a worker activation. |
| Does a selected test allocate, or how much stack did it touch? | [Scopebudget](scopebudget.md) for heap counters, future layout and an optional stack watermark. A watermark is not a bound. |
| How much exact work per operation? | [Fixed-clock `costgate`](zero-cost-checks.md) with Callgrind, allocation counters and syscall traces. Use the [ARM64 executed-helper receipt](rust-version.md#scope-supported-builds-and-the-ci-receipt) before comparing outlined atomics. |
| Did a named function grow while the operation still met its limit? | [Advisory function budgets](zero-cost-checks.md#function-budgets-in-the-same-window) reuse the same `costgate` windows; they do not change the operation gate. Qualification bounded extra work at 0.056 s on x86-64 and 0.123 s on ARM64 against 20 s. Use caller and inline evidence to review a hit. |
| Which linked copies or strong-reference operations ran? | [Copy and Arc probes](copy-lints.md#diagnostic-costgate-ledger) report only what the diagnostic binary intercepted; their columns are not limits. |
| What takes the largest share of CPU time? | A sampled CPU profile with symbols. Use the [public HTTP/2 rehearsal and attribution](http2-gate.md) for that workload; its calibration is not an adoption verdict. |
| Are sampled CPU shares and caller claims supported? | [`prof-assert`](prof-assert.md) separates leaf and caller quality, event units and duplicate noise. A VM unlock sample is not proof of contention. |
| What release code came from this symbol or source range? | [ir-debug](ir-debug.md) for cost sites, surviving calls, inlining, and future layout; confirm backend changes in the linked binary. |
| Did two ARM64 revisions execute the same atomic path? | [`costgate compare`](zero-cost-checks.md#compare-revisions-without-updating-limits) pins both revisions to official Rust 1.100.0 and checks the plain and counting binaries. This does not replace the 1.101.0 ledger. |
| Who waits for whom? | Join scheduler and runtime traces by thread and operation; check the join with a planted delay. |
| Which task was running, ready or suspended before the stall? | The opt-in [runtime flight recorder and task dump](runtime-debug.md) retain bounded history and export a local Perfetto trace. Missing events are not evidence of no wake. |
| Which application span or await surrounds that task interval? | The separate [tracing bridge](runtime-debug.md#use-tracing-not-a-second-span-api) preserves poll-scoped span context. Capture no field values unless explicitly allowed. |
| Which locks cost tasks time? | [Opt-in lock recording](runtime-debug.md#lock-recording) has a separate switch from task recording. It ranks application sites by cumulative wait, not acquisitions, and reports per-worker runtime contention. An inversion is not a deadlock. |

Counts are not time. Judge CPU and latency in separate, untraced runs. Use
matching builds on both arms: the same official stable compiler, target flags
and build settings. Never loosen a limit to pass. Use paid machines only
after the free screens pass and only within approved runs. Record every
trial, adopted or rejected, with measurements and the reason for the verdict.

## Replace the core in order

Follow the [checklist run order](task-core-swap-checks.md#run-order-and-commands).

1. Challenge the model and close correctness gaps in the prototype. Pass
   the free stage 1 screens for light-load CPU, tail latency, depth and help.
2. Rehearse the public switch. Carry over tests, proofs, public contracts and
   limits, and check native platforms and rollback. Get an independent audit
   and repeat the [runtime and protocol audits](task-core-stage2.md#security-at-rehearsal).
3. On the exact public candidate, pass the [six replacement conditions](task-core.md#conditions-for-replacing-the-present-core)
   and the [blocking checklist](task-core-swap-checks.md), including paid
   8/12-worker comparisons, blocked-worker I/O, shutdown proof, long soak
   and security. A rehearsal does not qualify it; a miss or no verdict stops it.
4. Land the [single revertible switch](task-core-stage2.md#the-replacement)
   through green full Checks. Do not ship two backends.

## Ask the owner first

Ask before spending beyond approved runs, naming or publishing crates,
sending reports to other projects, making security promises, changing public
contracts or defaults at the core switch, or loosening limits. See the
[release decision list](one-zero.md#decisions-only-the-owner-can-make).
