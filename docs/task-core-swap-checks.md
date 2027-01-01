# Checked beside the conditions

Keep the present core until the [six conditions](task-core.md#conditions-for-replacing-the-present-core) and the blocking rows below pass on the exact replacement. None of the rehearsals is that candidate. The replacement is authorized once all agreed conditions pass; decisions on changed contracts or defaults must still be settled as part of those conditions. Passing a smoke, a name inventory or a proof of a model does not pass an adoption row. The six conditions and their rules are unchanged.

**Comparison rules, set before running:** Use stable 1.101.0, the same workload and client, equal worker and resource limits, separate client/server CPUs, fresh processes and rotating order within each round. Screen on free Linux x64 and ARM64 runners. For the paired timing cells of the opt-in candidate the [rule of the free runners](#rule-of-the-free-runners) replaces the hosts, rounds, spread and per-host limits below. Elsewhere judge performance on at least three hosts per judged architecture, five complete rounds per host. Pair within host, report host medians and median of those medians against **both** controls. Below, “present +10%” means at most 1.10 times the same-host present median on every valid host (for throughput, at least 0.90 times); compare to Tokio in the same rounds but do not make Tokio's absolute result an extra gate here. Hard resource/correctness bounds apply to every valid repetition. For a timing verdict keep all raw results; fewer than five common valid rounds on any host, client CPU above 90% of one assigned CPU for a non-spinning client, client p99 launch lag over 100 µs where paced, or reference interquartile spread over 10% makes the cell inconclusive. The spinning paced client needs a dedicated physical core; its near-100% CPU is intentional, not proof of a bottleneck. Use the stricter validity rules of an existing experiment when applicable; record missing fields rather than treating them as zero. A missing or inconclusive blocking result keeps that row open. No timing verdict from a smoke, this Mac, a loopback client bottleneck or a different scheduler revision.

Before the switch use `ritsu` (present), `tokio` and the prototype configuration on the candidate, with identical protocol code for the two Ritsu arms. After wiring the replacement into public `ritsu`, rebuild the controls from its actual predecessor and use `fixed, tokio, ritsu` (see [rollback](#rollback)). A prototype-only run can reject an idea; it cannot pass the public replacement. Non-performance rows instead compare the candidate to the fixed revision and the documented public contract; Tokio is not an oracle for Ritsu behavior.

| # | Area and evidence already available | Smallest remaining check and how to run it | Criterion and effect |
| --- | --- | --- | --- |
| 1 | Protocols. [Second rehearsal](task-core-stage2.md#what-the-trial-showed) compiled and ran HTTP, TLS, WebSocket and compat; [`h1cost`](../perf/h1cost.py) has HTTP/1, TLS and WS cost cells; [HTTP/2 pilot](http2-measure.md) and [connmem](connection-memory.md) are not matched moving-core service measurements. | **Harness ready; matched results still open.** Run `python3 perf/protocells.py --candidate "$SHA"` on Actions with the [protocol recipe](#protocol-cells). It checks HTTP/1.1, HTTPS, WS, WSS and Hyper HTTP/2 through compat (cleartext and TLS); the private native driver is a separate report-only comparison. In both closed and paced modes, run 64 bytes each way, 16 KiB each way, 1 MiB upload and 1 MiB download on persistent connections, plus one 64-byte exchange per new connection. Run `python3 perf/h2.py --smoke --native` for the existing H2 path and `cargo +stable test --locked -p ritsu-http -p ritsu-tls -p ritsu-ws` for protocol regressions on Actions. | **Block** on any lost, wrong, truncated or unaccounted reply, or CPU, p99, goodput or connection rate outside present +10% for shipped protocols. The unshipped native H2 cells are **report-only**, without waiving the separate HTTP/2 release gate. |
| 2 | Tail. [Baseline](baseline.md#uneven-load-64-connections-and-5000-requestss-unless-stated) measures busy and blocked polls and one-worker accept; [`dissect`](../perf/baseline.py) and [multicore](multicore.md) already record p99.9 and max. | **Gap: paired candidate rounds and first burst after idle.** Run `python3 perf/baseline.py any --only 'tail-.*' --runtimes "$ARMS" --window 10000` on Actions at 20,000/s (≥100,000 successful samples), with a rare long poll, one computing task, one blocking poll and all connections accepted on worker 0. The paced client's histogram gives max to within 1%; `dissect` can diagnose a miss with shorter windows and exact sampled maxima. In `one` mode fixed Ritsu pins the accept loop and children there (adverse control). The other arms each use one accept task, not a guaranteed single accepting worker after migration; record this distinction rather than claim affinity was proved. `swap` adds 100 bursts of eight already-connected clients after 100 ms of silence, recording first and last reply of each burst. | **Block** if sustained p99.9 or burst-last p99 exceeds present +10%, or any issued request is lost or expires. The paced client checks reply identity and bounds its drain; compare offered goodput separately, since it can stop scheduling more work at the window boundary. **Report** max for every arm and burst-first p99; a single observed maximum is not a bound. For the burst, require p99 send span below 1 ms so it represents one burst. |
| 3 | CPU shortage. [Multicore](multicore.md#what-a-second-worker-costs) has two workers on one logical CPU and separate-core controls, not CFS bandwidth limits. | **Gap: container quota and help.** Dispatch `gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=["quota"]' -f runtimes="$ARMS,ritsu@again" -f window=10000` (the repeat of the present core is required for a verdict): two workers restricted to one CPU, then the same CPU placement with a cgroup-v2 server quota of 0.5 CPU (50 ms/100 ms), client on another physical core outside the cgroup. A third cell, `quota-two-cpus`, runs four workers on both server CPUs with the same load and no bandwidth quota. Its limit, set before any run: p99 at most 1.10× present on both architectures, with the host and round rules of the one-CPU cell. Its p99.9, CPU and goodput are only reported. Require a nonzero throttled-period delta in the quota arm. Collect `cpu.stat` deltas plus CPU/reply, p99/p99.9 and goodput, paced at 20k/s with a computing poll; record voluntary switches and whether throttling actually occurred. Separately queue a short runnable behind a 50 ms block beside sustained CPU work and record ready-to-first-poll p99/max on both placements: the cells `help-one-cpu` and `help-half-cpu`, with [their own limits](#depth-reviews-and-small-loads). | **Block** on lost progress, or p99, CPU or goodput outside present +10% in either confirmed cell. **Report** throttled time, wake/run counts and helper delay (distinguish a helper without CPU from a runnable left waiting while a CPU is available); the original ~1 ms promise in its applicable conditions still holds. |
| 4 | Cross-worker primitives. [Baseline](baseline.md#tasks-and-channels) and [multicore](multicore.md#what-more-workers-gain) have spawn/join, ping-pong and 8-to-8 channels. [Audit rehearsal](audit-rehearsal.md#resource-bounds-and-shutdown) has file/job, timer, waiter and cancellation cases. | Run `python3 perf/baseline.py micro --only 'spawn-.*|ping-pong-.*|channel-.*' --runtimes "$ARMS"` and `cargo +stable test --locked -p ritsu-core-proto --test threads --test process` on Actions. **Gap: matched contention/lifecycle cost** for mutex and semaphore (eight contenders, capacity one; include cancellation), 10,000 coexisting timers, abort+join of 10,000 already pending tasks, bounded batches of 64 file jobs and eight concurrently reaped short child processes. Extend `perf/baseline/src/bin/bench.rs` for unmatched timing cells, reusing the existing primitive and process tests as workload checks. Verify cross-thread polling/wakes separately, not by pinning candidate jobs. | **Block** on lost values/permits/tasks, early timers, lost file results or unreaped children. **Report** ns/op, throughput and p99; flag a repeatable >10% cost against present. |
| 5 | Memory. Baseline has live heap and RSS per task; [connmem](connection-memory.md) splits cold/warm protocol allocations across three arms; [overload](overload.md) records warm/peak/final RSS. | Run `python3 perf/baseline.py prototype-counts --runtimes "$ARMS"` with Linux strace, `python3 perf/connmem/check.py` after the build in C, and the `swap`/overload commands in rows 6–7. **Harness ready; public-candidate results open.** Run [connection census](#connection-census-and-overload) `memory` jobs for empty, 1,000 and 5,000 held idle and warmed connections, at 2 and 8 workers. Attach paired RSS and requested heap slopes. Repeat the burst and sample two seconds after complete cleanup, not while jobs still own charges. | **Block** if a trivial idle task exceeds 256 requested heap bytes, native object counts fail to return, or the bounded overload case fails its live-heap or sustained-RSS drain rule. **Report** remaining slopes, peaks and any >10% memory cost versus present. |
| 6 | Idle. [Idle protocol](task-core-idle.md#which-source-was-measured) counts empty prototype waits; `prototype-counts` and `watching` don't pair a quiet socket/timer workload. | Run `python3 perf/baseline.py swap --runtimes "$ARMS" --only 'idle-.*' --window 10000 --workers 2` on Actions; repeat with `--workers 8`. Measure after settling, empty and with 64 idle TCP sockets each with a registered far timer. Report server CPU ms/s, scheduling activations/s and voluntary switches/s from Linux process threads. Activations include preemption and are a conservative wake proxy, not exact wake tracepoints. | **Block** if CPU exceeds max(present +10%, 1 ms/s) or activations exceed max(present +10%, 2/s). **Report** the wake proxy and, if it moves, trace the excess; no periodic spin on quiet sockets/far timers. |
| 7 | Overload. [Paired overload](overload.md) has >capacity arrivals, full task admission, cancellation and recovery; [duplex](../.github/workflows/duplex.yml) and [demo](../.github/workflows/demo.yml) exercise backpressure and real restarts. | Run `python3 perf/baseline.py overload --rounds 1 --workers 1` on x64 (2 workers on ARM64) for 1.2/2/10× offered load and the storm; E replays application/TLS progress. **Harness ready; public-candidate results open.** Run [connection census](#connection-census-and-overload) `overload` to combine slow readers, refusals and healthy replies in the same admitted cohort. Replay `cargo +stable test --locked -p ritsu-http --test duplex blocked_writes_time_out_but_a_slow_source_does_not` for the native write deadline, and the [handoff test](#websocket-handoff-limit) for detached upgrades. | **Block** on unbounded growth, missing refusal/deadline, incorrect accounting, counts not returning, or no healthy progress after load drops. Require documented recovery (two qualifying one-second windows) within 20 s; report time and accepted/refused counts against both controls. |
| 8 | Lifecycle. [LocalExecutor](local-executor-new-core.md) has native counts and handoff cases, [audit](audit-rehearsal.md#resource-bounds-and-shutdown) has partial start failure and shutdown with live work; demo restarts exercise the app. | A: `cargo +stable test --locked -p ritsu-core-proto --test runtime a_nested_block_on_keeps_the_tasks_going` for nested runtime behavior; replay on the public candidate. Run `python3 perf/baseline.py swap --only lifecycle --runtimes "$ARMS"` on Actions: 100 short runtimes in the same process, starting through first poll and separately shutting down with a pending task. For caller-owned local work beside a runtime also rerun `--test local_executor --test local_compat` and `--test task_cost local_wait_costs`; Tokio uses a current-thread local executor as a cost reference, not a promise to support nested `block_on`. | **Block** on missing cleanup, failed/timed-out shutdown, a shutdown p99 above [1 ms](#rule-of-the-free-runners), or lost documented local/foreign/nested behavior. **Report** start and shutdown p99/max, flag >10% vs present; leave timing of coexistence open until measured. |
| 9 | [Platforms](platforms.md), [files](files.md#before-core-replacement), the [two rehearsals](task-core-stage2.md#what-the-trial-showed). Prototype has native Linux (x64/ARM64) and macOS arm64 sockets; Windows x64 has async-io TCP/UDP and plain waits, coarser timers/help, no Unix sockets/process/signals (neither does fixed Ritsu). Linux ring is an independent owner, not a replacement reactor. | Run `RITSU_REQUIRE_URING=1 bash scripts/check.sh uring` on Linux x64 and ARM64 (require a real ring) plus the blocking-file fallback suite; `bash scripts/check.sh macos` for kqueue and `bash scripts/check.sh windows` for native fallback. **Gap:** full native replay on candidate, including macOS promotion, Windows timer latency and strict ARM ring. Review lost `inline-readiness`/driver choice, fixed idle-reactor teardown and Windows timer regressions explicitly. | **Block** on missing supported operation, silent ring fallback or unapproved support loss; Windows timer cost is **reported** at native tick granularity, never claimed to meet the Linux help time. |
| 10 | Coverage. [Audit rehearsal](audit-rehearsal.md) maps original tests; the [coverage ledger](#coverage-to-carry-over) maps removed proofs/models and controls. | Run `python3 scripts/audit-tests.py`, `bash scripts/check.sh models`, `bash scripts/check.sh miri` and the remaining proof, Loom/Shuttle, fuzz and control commands under A and the coverage ledger, against moved production text, not an old shell copy. Review `docs/proof-gaps.txt` and both security audits. | **Block** on a missing affected disposition, unsound/inapplicable replacement evidence presented as a pass, surviving required control, new safety finding or unproved obligation required by the six conditions. Name every other proof gap and its assumption. |
| 11 | User contract. Both rehearsals and the [API comparison](ci.md#public-api) find names, trait impls and feature/identity changes but cannot detect behavior from signatures. | A: run `RUSTUP_TOOLCHAIN=1.101.0 python3 scripts/api-diff.py "$BASE"` against the exact predecessor (six crates, both TLS providers), then review the [contract ledger](#contract-to-carry-over), each rustdoc/feature delta and all replay failures. `cargo +stable test --locked -p ritsu --test spawn panicking_observers_cannot_strand_the_next_waiter` must match and pass, not disappear. On the prototype, `cargo +stable test --locked -p ritsu-core-proto --lib retry_tests` runs the ported cases; it does not replace the public test. | **Block** on an unexplained break, retry or shutdown-progress failure, missing migration notes or unapproved changed public behavior. Semver tool success alone is not a pass. |
| 12 | Rollback. [Stage 2](task-core-stage2.md#old-against-new-afterwards) built two package versions from separate trees; the same version conflicts and the Cargo Git dependency cannot read this repository format. | Run `git revert --no-commit "$BASE..$SWAP"` on a disposable **integrator** checkout using [the rollback recipe](#rollback), then verify the reverted tree equals the predecessor. Build both cores against the same client with `BASELINE_FIXED="$BASE" python3 perf/baseline.py micro --runtimes fixed,tokio,ritsu --only spawn-outside-1 --rounds 1` after porting the paired build from the rehearsal. | **Block** unless a single contiguous non-merge range reverts, the restored core builds/tests, and both references build side by side. No dual backend in the public runtime; one week without changes that depend on the swap. |

## Later screen and fixture evidence

With two workers sharing one CPU, the archived ARM64 screen measured
`proto-lazy` p99 of 846–862 µs against 190–210 µs for present Ritsu
([run 52845587334](https://github.com/mkusaka/ritsu/actions/runs/52845587334)).
A follow-up review across three hosts found that two exceed the 10% reference
noise limit; the qualified host still missed at 4.10× present. The half-CPU
quota cell is separate. In the later [matched screen](https://github.com/mkusaka/ritsu/actions/runs/52852746557)
only one host qualified: yielding cut p99 from roughly 838 to 288 µs but
raised p99.9 from 977 to 2,236 µs. Both still missed the 1.10× limit against
present Ritsu. Adaptive did not help and shards worsened both percentiles.
Keep the default and leave the CPU-shortage row open.

In three recovered [request-linked traces](https://github.com/mkusaka/ritsu/actions/runs/52852759536),
88–91% of time in the lazy arm's client p99–p99.5 band was time the event
worker was runnable but off CPU before calling the read waker. These are
same-request diagnostic splits, not standalone percentiles or a validated
adoption run; the failed reducer job lost its adjacent untraced comparisons.
Repeat with the repaired trace harness at `3a7a2ba8`. Test whether an already
scheduled worker can serve the event and start the read without losing queue
ownership, idle waiting or blocked-worker rescue. Do not advance the yield
trial.

The three-core protocol harness (`bb059242`) checked 960 replies across 80
combinations and three arms against each of two rehearsal setups. It checks
reply identity, complete bodies and server counts. This was a smoke, not a
latency or CPU result. Once the harness is integrated, run its `prototype.yml`
`protocol_candidate` jobs first on free Linux x64, then ARM64, with three
hosts and five rounds per host on the exact public candidate. Keep native
HTTP/2 report-only and compare each shipped protocol to both controls.

A follow-up census (`fc0c9219`) exercised idle, warm and drained phases in four
protocols, and a shared Hyper HTTP/1 overload fixture with stopped readers,
charged bodies, refusals and recovery. The smoke checked fixture accounting;
it did not establish that the exact replacement passes rows 5 or 7, nor that
native HTTP or the other transports have matched overload coverage. Retained
requested heap, RSS, descriptors and fixture byte charges are separate; the
last of these excludes kernel send buffers.

In the later [overload screen](https://github.com/mkusaka/ritsu/actions/runs/52845601863),
all three ARM64 present/H1 servers returned to 27,496 live Rust heap bytes
and zero tasks, timers and charged bodies, while post-drain RSS rose about
16 MiB. A threaded glibc allocation/free control reproduced the step without
live growth; the fixed mmap threshold removed it in that control. This is
allocator retention in this fixture, not proof that smaller or later leaks
are absent. Keep RSS reported separately, use the retained-heap and resource
checks in `83e72165`, and repeat overload before judging adoption. Do not
change the production allocator. The later [protocol screen](https://github.com/mkusaka/ritsu/actions/runs/52845570354)
had a native HTTP/2 server-completion count mismatch despite checked
client replies, and many shipped-protocol samples exceeded the client CPU
or launch-lag limits. The mismatch came from handlers aborted
[after their reply was flushed](http2-output-proof.md#shutdown-and-control-selection)
and is repaired with the reconciliation check unchanged; repeat the screen.
The limits remain open.

## Opt-in candidate

The single `ritsu-core-proto/replacement-candidate` feature builds both
layouts. `Builder::replacement_candidate(false)` selects the shared event
queue (`proto-candidate`); `true` selects per-worker queues
(`proto-candidate-owned`). Both use the repaired adaptive lookout (100 fast
looks after a confirmed find). On Linux with more workers than
available CPUs, a busy worker [enters the kernel after a missed event role](one-cpu-tail.md#cause-and-a-system-call-that-repairs-it).
Owned queues have no such repair. The unchanged public `ritsu` and Tokio remain the
controls. Shared is the layout under investigation. The measured revision
[did not qualify](#candidate-2-dispatch-record). Owned is a separate alternative for
8 or more workers, not the low-worker default. Small owned jobs are
correctness checks and calibration, not a recommendation to use it there.
The [prior joined screen](screen-reading.md) missed x64 busy p99, mixed CPU
and series help. The [queue-only replay](own-busy.md) shows the series miss
also affects shared adaptive. Both layouts now use [funded earlier confirmation](lookout-confirmation.md#integrated-candidate-comparison);
judge each against its exact pre-merge layout and the fixed worker patrol.
Do not book the paid run on either historical result.

On an immutable published opt-in ref, `python3 perf/replacement_dispatch.py
"$REF" "$SHA"` prints the run order. Use `--stage correctness` first, inspect
actual checkout SHAs and results, then `smoke`, `stage1` and `stage2`. It never submits a
run. `diagnostics` is for a qualified miss; do not run `paid` after a cheap
blocking failure. `endurance` includes the candidate core soak and labels the
public-path replays that still exercise the present runtime on this branch.

Download each run into its own directory and pass them to
`python3 perf/replacement_judge.py --revision "$SHA" artifacts/*`. The first
six rows implement the owner conditions; the next twelve are the companion
screens, followed by earlier-confirmation and pre-paid calibration rows. Each row shows a verdict
per layout. Do not mix passing rows from
different layouts. Free jobs rotate the
shared layout with both controls; paid spread runs a separate matched set per layout. The judge rejects smokes, old revisions,
wrong-layout evidence, mismatched controls, trace timings and invalid pairs.
For the overload census it applies the [rules of the harness](#connection-census-and-overload)
to the raw rows of all six cycles, needs the rejection of both planted leaks, and prints
the free allocator pages of each arm without judging them.
It exits 0 only if one layout passes every row, 1 if the shared layout has a miss,
and 2 otherwise. A pass here is not public replacement approval. Keep raw
artifacts and runner logs.

### Candidate 2 dispatch record

**Attempt 1 did not qualify.** `a7e91fa6` is not the replacement. The branch
is no longer frozen; the recorded revision and its verdicts are unchanged.
A pilot can choose a design, not pass a gate. If a design is chosen, put
it in one commit, run `affected` and full correctness, then repeat every
stage 1 cell on that exact revision as attempt 2. The limits do not move.

The order and verdict rules below were recorded on 2027-01-01 before
reading results. The first revision,
`ddf9a0960897a559313be3c2070a13bb703748260828504ec76a3cf2b4b86a60`,
failed the Windows toolchain setup. The first retry,
`da52281d569410fc99f70dfcbe76d6e6774b9cef54d325772ffa0c739e649fd8`,
passed the prototype checks but failed the Herd source extraction in full
Checks. The next revision,
`c586145a51a4d00b6b3f7f4ee082fa3fe27b5361301f25424375ecd09e7a7946`,
failed the x86-64 protocol smoke when the Tokio reference did not finish
HTTP/2 teardown. None of those revisions qualifies. The restarted
`exp/replacement-candidate-2` branch was frozen for attempt 1 at
`a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c`.
Only workflow setup, checker or measurement fixtures, tests and records
changed after the [Linux instruction screen](core-park-proof.md#extracting-the-nap-decision),
which found no increase in the core. Compiled Herd inputs stayed identical
and `atomic-cuts` passed. The dispatcher-only control failed, the repaired
local protocol smoke passed, and `affected` passed on the restarted revision.
The same verdict rules apply; evidence from earlier revisions is not reused.

1. Dispatch the [full Checks run](https://github.com/mkusaka/ritsu/actions/runs/53146411939)
   with audit enabled, macOS, Linux x86-64 and arm64 candidate correctness,
   system models, the 60-second fuzz pass and all seven deep-check parts.
   Do not replace an older pending fuzz run.
2. Dispatch the smokes without waiting for correctness to finish: swap and
   quota, then the shared protocol smoke on each architecture, the multicore
   rehearsal, and the 60-second core smoke soak. Smoke is a plumbing gate,
   not a performance result. Only green required jobs on the exact checkout
   count. A missing, skipped, failed or wrong-revision required job does not
   qualify; a product failure requires a new commit and a fresh set of runs.
3. After full Checks, the non-deep correctness checks and the smokes pass,
   dispatch free stage 1 for shared queues only, with at most six free jobs
   running at once. Keep the same revision for every cell.
   Use 10 hosts and 10 rounds per cell and architecture. A host needs eight
   valid rounds and a cell needs nine qualifying hosts. Compare the median
   of within-host median ratios separately with present Ritsu and Tokio.
   In each light-load cell CPU per reply must be at most 1.03× both controls;
   the two single-arrival p99s must also be at most 1.10× present Ritsu. At
   depth, CPU and p99 must be at most 1.03× and throughput at least 0.98× both
   controls. Run the ARM64 power check before reading its verdict. Report a
   miss or an inconclusive cell as such; neither is a pass. Do not start
   stage 2, paid or endurance work from this dispatch.

Before seeing any timing from `a7e91fa6`, the integrator changed only the
order: deep checks no longer block free stage 1. They remain required for
replacement and for any paid cells. A stage 1 verdict carries over only
when the product code is identical. If investigation of the stall or a
survivor leads to a product-code change, repeat stage 1 on the new hash and
keep the earlier result as an observation only. No acceptance limit changed.

Full Checks and all six smokes passed, and 11 artifact checkout receipts
matched the frozen revision. All seven deep-check parts have failed jobs,
with at least 49 new mutation survivors across completed failing jobs, 38
of them new-core swaps. Those failures remain open and the mutation review
is separate from stage 1.

The stalls job uses `lazy-role,ritsu-core-shuttle/lazy-role`, two workers,
a shared event queue and the default 1 ms watch interval. With no adaptive
lookout in that Shuttle build, a sleeping worker can be the timed watcher.
Under seed `20819000142`, the failed execution ran all ten naps and read its
assertion before the parent published the child. Every attempted steal before
the assertion found no work. This measures a delay in publishing the task,
not a failure to rescue queued work.

The measured shared candidate also has lazy role handoff, but its default
1 ms watch delegates timed watching to a separate adaptive lookout. A custom
non-default `Some` interval can select the old timed-worker path; `None`
intentionally disables help by watching. With the same seed, the candidate
explored a different order: the child was already queued during the first
nap, and the helper stole it on its second eligible observation. That seed
pass is not evidence about delayed publication. Separate Shuttle controls
waited for publication before counting naps, or held publication until all
ten naps had passed and let only the watcher or lookout find the child. Both
models passed those controls, including late publication with a custom 2 ms
watch; disabling watching rejected the late-publication control. No product
change was made.

The 10-host free stage 1 runs for the frozen revision are:

| Screen | x86-64 | ARM64 |
| --- | --- | --- |
| Light load | [53153147703](https://github.com/mkusaka/ritsu/actions/runs/53153147703) | [53153153164](https://github.com/mkusaka/ritsu/actions/runs/53153153164) |
| Depth | [53164310313](https://github.com/mkusaka/ritsu/actions/runs/53164310313) | [53164316585](https://github.com/mkusaka/ritsu/actions/runs/53164316585) |

The depth runs were dispatched when the light-load workflows ended, so no
more than six matrix jobs could measure at once. The workflow conclusion is
not the statistical verdict; a late client round does not count, but a host
with at least eight valid rounds still can. All 40 measurement artifacts had
receipts for the frozen revision. The ARM64 power check ran before the judge:
with equal arms, its six light-load checks would pass 97.2–100% of the time;
it could not estimate depth power because too few rounds qualified. The local
judge exited 1. Ratios below are the candidate divided by the named control.

Each value is the median of the qualifying host ratios, with the full host
range in parentheses. Valid hosts are shown as present/Tokio out of 10; `—`
means no qualifying host. Judge p99 for single arrivals against present
only. CPU/reply and depth p99 are limited to 1.03; depth rate must be at
least 0.98. The single-arrival p99 limit is 1.10.

| Architecture | Cell | Metric | Present | Tokio | Hosts | Verdict |
| --- | --- | --- | ---: | ---: | ---: | --- |
| x86-64 | `burst-5000` | CPU/reply | 0.945 (0.875–1.012) | 0.993 (0.905–1.006) | 10/10 | Pass |
| x86-64 | `burst-5000-64` | CPU/reply | 0.984 (0.914–1.040) | 1.003 (0.989–1.037) | 10/10 | Pass |
| x86-64 | `single-5000` | CPU/reply | 0.958 (0.883–0.969) | 1.011 (0.983–1.038) | 10/10 | Pass |
| x86-64 | `single-5000-64` | CPU/reply | 0.973 (0.914–1.035) | 1.008 (0.987–1.077) | 10/10 | Pass |
| ARM64 | `burst-5000` | CPU/reply | 1.102 (1.032–1.142) | 1.074 (1.029–1.133) | 10/10 | Miss |
| ARM64 | `burst-5000-64` | CPU/reply | 1.126 (1.095–1.177) | 1.093 (1.052–1.150) | 10/10 | Miss |
| ARM64 | `single-5000` | CPU/reply | 0.956 (0.921–1.010) | 1.017 (0.975–1.233) | 10/10 | Pass |
| ARM64 | `single-5000-64` | CPU/reply | 0.963 (0.933–1.014) | 1.014 (0.986–1.165) | 10/10 | Pass |
| x86-64 | `single-5000` | p99 | 0.999 (0.382–1.150) | 1.051 (0.915–5.622) | 10/10 | Pass |
| x86-64 | `single-5000-64` | p99 | 1.283 (0.906–5.238) | 1.242 (0.873–4.584) | 10/10 | Miss |
| ARM64 | `single-5000` | p99 | 0.973 (0.952–0.997) | 1.010 (0.966–1.043) | 10/10 | Pass |
| ARM64 | `single-5000-64` | p99 | 0.962 (0.929–0.973) | 1.009 (0.986–1.014) | 10/10 | Pass |
| x86-64 | `closed-83-64` | CPU/reply | 0.918 (0.908–0.932) | 0.995 (0.969–1.051) | 10/10 | Pass |
| x86-64 | `closed-83-64` | p99 | 0.930 (0.909–0.976) | 0.988 (0.942–1.061) | 10/10 | Pass |
| x86-64 | `closed-83-64` | Rate | 1.089 (1.073–1.102) | 1.005 (0.952–1.032) | 10/10 | Pass |
| x86-64 | `closed-125-64` | CPU/reply | 0.923 (0.903–0.933) | 1.001 (0.962–1.041) | 10/10 | Pass |
| x86-64 | `closed-125-64` | p99 | 0.938 (0.914–1.007) | 1.002 (0.952–1.092) | 10/10 | Pass |
| x86-64 | `closed-125-64` | Rate | 1.083 (1.072–1.107) | 0.999 (0.961–1.039) | 10/10 | Pass |
| ARM64 | `closed-166-64` | CPU/reply | 0.959 | — | 1/0 | No verdict |
| ARM64 | `closed-166-64` | p99 | 1.598 | — | 1/0 | No verdict |
| ARM64 | `closed-166-64` | Rate | 1.044 | — | 1/0 | No verdict |
| ARM64 | `closed-250-64` | CPU/reply | 0.961 | — | 1/0 | No verdict |
| ARM64 | `closed-250-64` | p99 | 1.609 | — | 1/0 | No verdict |
| ARM64 | `closed-250-64` | Rate | 1.040 | — | 1/0 | No verdict |

ARM64 depth placement was disjoint and the two workers were busy in all
rounds. Client saturation disqualified 97 and 99 of 100 Tokio rounds at the
two depths, respectively, and 70 and 88 of 100 candidate rounds. Do not use
those results as a depth comparison. Stage 1 did not pass; no stage 2 or
paid runs were started.

### Counts and immediate-wake pilot after attempt 1

The untraced timing artifacts explain where to look, not why. On ARM64 `burst-5000-64`,
all ten host CPU medians and 96 of 100 matched rounds exceeded 1.03× present.
Each arm completed 50,000 replies per round; the near-arrival share stayed
about 0.80 and the client was no later in the slower arm. On x86-64
`single-5000-64`, five of ten host p99 medians and 59 of 100 matched rounds
exceeded 1.10× present. All four Xeon 6975P-C hosts and one of the two EPYC
9V45 hosts missed; host-median p50 stayed within 2% on those five hosts.
The same 64-connection cell on ARM64 was 0.962× (one of 100 individual rounds
above 1.10); 0.973× was the one-connection median. These artifacts have no
scheduler or kernel event counts. Do not infer a syscall mechanism from CPU
or a CPU model mechanism from the host correlation.

**Count comparison, recorded before the new runs.** Reproduce both cells
with checked replies on Linux x86-64 and ARM64, on the same hosts and
placement for present and unchanged `a7e91fa6` product code. Compare
unprofiled scheduler counts with separate strace and perf stat processes;
never use traced latency. Count scheduler calls, moves, worker sleeps,
lookout wakes/rests, context switches, and syscalls by name per reply.
For the fixed core, there is no comparable instrumented move or lookout
counter. The public [count gate](https://github.com/mkusaka/ritsu/blob/exp/core-switch/docs/task-core-step1.md#public-count-gate)
reported 4.102 vs a 2.7 budget for a 1 ms sleep and 7.200 vs 6.8 for HTTP.
Those are different workloads and budgets, not matched controls or a
breakdown of the extra calls. A related wait mechanism needs a matching
increase in wait/wake calls, not merely equal totals.

**Only pilot design: immediate delivery calls.** Reverse the production
runtime part of `0ccb8410` back to the behavior of `1fc174c3`, preserving
all other product code, watch settings and the post-nap repair. On each
of three hosts per architecture, rotate present, Tokio, unchanged and
immediate arms through both cells; use five untraced 10 s rounds, and at
least four valid common rounds per host. Report on all three qualified
hosts. For ARM64 bursts the earlier cut report predicts about **+0.10
calls and +0.10 event-queue writes per reply** when reversed. For x86-64
singles, predict **at least +0.01 call per reply** if delayed spare-work
wakes plausibly explain the affected hosts, and at least a **10% p99
reduction** against unchanged on a host that reproduces the tail. If the
host mix does not reproduce the original tail, leave that comparison open.
The wake goes out during delivery rather than at the next turn, so a later
blocking callback cannot defer that already-offered work to the lookout's
roughly 20 ms help window. A lone unoffered task still needs the same
post-nap patrol or lookout. Predict no more than a 10% help p99 increase
in the report-only first and series blocked-worker probes. The wake order
is not a wall-clock promise. The pilot can select a design only; it cannot
pass a gate.

**Counts result.** [Six Linux jobs](https://github.com/mkusaka/ritsu/actions/runs/53178130677)
checked 50,000 replies per sample. Medians below are per reply; no result
came from traced timing. The fixed core has no equivalent internal
move or sample counters. Kernel counts cover the server process including
startup and shutdown, with warmup omitted; scheduler counts cover the
steady window in separate instrumented builds.

| Architecture and cell | Syscalls, present → measured prototype | Futex calls | Context switches | Prototype calls / moves / sleeps | Prototype lookout wakes / rests |
| --- | ---: | ---: | ---: | ---: | ---: |
| ARM64 burst | 5.440 → 4.305 | <0.001 → 0.541 | 0.431 → 0.429 | 0.206 / 0.396 / 0.616 | 0.0199 / 0 |
| ARM64 singles | 6.040 → 5.052 | <0.001 → 0.047 | 1.022 → 1.026 | 0.0011 / 0.0002 / 1.001 | 0.0199 / 0 |
| x86-64 burst | 5.441 → 4.428 | <0.001 → 0.775 | 0.424 → 0.427 | 0.201 / 0.397 / 0.620 | 0.0203 / 0 |
| x86-64 singles | 6.039 → 4.585 | <0.001 → 0.050 | 1.022 → 1.024 | 0.0015 / 0.0006 / 1.001 | 0.0199 / 0 |

The ARM64 burst shares work: about one spare-worker call per burst of five,
roughly two moved tasks, and an extra futex path. The cost is consistent
with worker handoff and queue contention, not extra total calls or lookout
rest/wake churn. The same count pattern on x86-64 without a burst CPU miss
means these counts do not isolate the ARM64-specific cost. On x86-64
singles there is virtually no task transfer and no excess context switches;
a bulk syscall or steal explanation does not fit the p99 outliers. None of
the count jobs ran on a Xeon 6975P-C. Rare scheduling delays can disappear
in these aggregates.

The [public moving-core count log](https://github.com/mkusaka/ritsu/actions/runs/53172017865/job/164656406434)
shows 2.10 futex calls per 1 ms sleep and 2.21 per HTTP request; the
[fixed-core log](https://github.com/mkusaka/ritsu/actions/runs/53146411939/job/164575964334)
has no material futex component in either operation. The sleep still uses
about one `timerfd_settime` and one `epoll_pwait`. The burst shares a
futex-wait signature, but deletes more receives and epoll waits than it
adds futex calls. Neither miss is the public *net syscall-count* regression;
the logs alone cannot establish an identical wake site or cause.

**Local alarm attendance is a separate repair.** In both 64-connection
cells the server uses `plain` mode: accept, read and echo, without an
application alarm. There were zero `timerfd_settime` calls in all 24
50,000-reply server traces, and there is no timer enrollment in that
server path: zero first-local-alarm rings per reply. The public trial at
`ea294dd9` removes a real futex wait/wake pair on timer workloads. It is
not an arm for these echo misses. Prepare a deadline-safe version for the
next candidate; do not copy the unqualified no-ring rule.

If a queue waiter already holds the role, an earlier alarm must still
rearm or wake it via `hasten`. If the owner parks or completes bounded
poll turns, the visible `used` mark lets it or an active peer look for due
events (the busy check uses 50 µs or 64 turns, with overrun from the current
turn). If the owner blocks in a poll with no queue waiter and the only
peer already waits on its private bell, the lookout's next mixed sample
calls `attend(None)`. That request can wait up to the remaining 10 ms
nominal slow interval, then needs a scheduled peer. With all workers
blocked and no sleeper, the first sample can be a baseline; collection
needs a later unchanged-turn sample, nominally up to two 10 ms waits.
Leaving indefinite rest signals the lookout, but does not itself service
the timer. These are observation bounds under the clock and scheduling
premises, not wall-clock guarantees. The [nap and patrol proofs](core-park-proof.md#one-task-behind-a-blocked-turn)
cover a due look for movable tasks, not timer publication or park-role
acquisition; the [timer cut](core-timers-proof.md#coverage-through-a-wait)
protects an already-waiting queue.

The [lookout model](../crates/ritsu-core-proto/tests/lookout_park.rs)
executes the production cadence and gate at demotion. Register a 1 ms
alarm 1 µs after the slow wait begins. The immediate-ring control meets
the deadline with ideal handoff; suppressing it fails the deadline check
by 8,999 µs even with ideal scheduling. This refutes using the current
lookout as the only replacement for the ring under a 3 ms held-wait
requirement. Keep the ring or prove an earlier service path; a deadline
notification must shorten the timed wait, not merely signal a loop that
waits out its original interval. Recheck the existing held p99 ≤3 ms
separately. The model is not a measurement of that p99.

**Immediate delivery pilot.** The [first run](https://github.com/mkusaka/ritsu/actions/runs/53182263562)
returned all five valid timing rounds on each of six hosts. The help
probes passed a pair of CPU lists instead of the server list to `taskset`
and did not start; one traced write sample also missed a reply and was
excluded. The timing arms completed before these failures, and remain
report-only. Repeat just the missing help probes with corrected placement,
including the existing one-CPU held-wait probe as a 3 ms report-only
check. Neither run clears an adoption gate.

| Cell | Architecture | Unchanged vs present / Tokio | Immediate vs present / Tokio | Immediate vs unchanged, host range |
| --- | --- | ---: | ---: | ---: |
| Burst CPU/reply | ARM64 | 1.130 / 1.055 | 1.124 / 1.049 | 0.994 (0.979–1.010) |
| Burst CPU/reply | x86-64 | 0.989 / 0.998 | 1.004 / 1.002 | 0.998 (0.984–1.015) |
| Single p99 | x86-64 | 1.098 / 1.084 | 0.993 / 1.015 | 0.899 (0.525–1.050) |
| Single p99 | ARM64 | 0.957 / 0.971 | 0.991 / 0.990 | 1.036 (0.990–1.046) |

On the one Xeon 6975P-C host that reproduced the x86-64 tail, p99 dropped
from 1.929× present to 1.012×. This supports the wake-order explanation on
that host but does not isolate the delayed path. Calls rose by only 0.0014
per reply on that host (prediction: at least 0.01). ARM64 burst calls rose
by a median 0.0037 per reply and eventfd writes were effectively unchanged
(prediction: +0.10 each). Removing the cut did not fix ARM64 burst CPU.
Do not select a replacement on these results.

The [help-only retry](https://github.com/mkusaka/ritsu/actions/runs/53184685204)
passed all six jobs. Median first-help p99 was 11.120 → 11.103 ms on x86-64
and 11.600 → 11.973 ms on ARM64 (unchanged → immediate). Series p99 was
1.076 → 1.073 ms and 1.117 → 1.122 ms. The highest per-host one-CPU held p99
was 1.997 ms with immediate calls, below 3 ms; all 200 short tasks per arm
and host ran. This covers neither the half-CPU gate nor the local-alarm
trial. The latter still needs a deadline-safe design and its own replay.

No product code or proof changed. Making the immediate arm a candidate
would require relinking the delivery source guards and removing the
now-unused held attendance proof step without dropping its replacement
coverage. The park, queue ownership and post-nap patrol invariants do not
need a new rule from this pilot. The [one-worker ARM64 depth
calibration](#depth-reviews-and-small-loads) is integrated for the next
attempt; attempt 1 keeps its original verdict.

### Deadline-aware alarm attendance for the attempt 2 base

Before measuring: preserve the present queue waiter's rearm and outside
registration paths. For a local timer whose store minimum changed with
no queue waiter, defer only while the adaptive shared lookout has a
published wait. Record the earliest deferred deadline under the same
mutex as the wait. Shorten and signal only for a deadline earlier than
that published wait. Without a published wait, keep the existing
attendance path: in particular do not rely on a lookout running foreign
code. Like a kernel timer driver that shortens its park when a new
minimum is registered, the decision and the transition into sleep must
serialize with enrollment. Unlike the kernel, there is no scheduling
latency guarantee, and the mutex cannot span callbacks.

A requested look must service **due alarms** even in mixed worker states;
counting a look that only samples turns cannot establish a deadline.
Under the same clock, visibility and scheduler premises, the deferred
path must not add time after the alarm is due, and the existing path
must not be removed when the program has no such request. This is a
service-deadline claim, not a claim that an already-ready peer could not
have discovered a future timer earlier. Do not carry a pending request
across shutdown as a callback obligation.

Keep the old arm and compare wake counts, both echo cells, serial 1 ms
sleep and real HTTP/1.1 requests on three free hosts per architecture.
The count goal is no more syscalls per sleep or HTTP request than present;
never read timing from strace. The HTTP probe uses a separate public
moving-core rehearsal at `43cf6c08`, with only the new alarm path ported
into the after arm and the same shipped HTTP/1.1 fixture on both sides.
The prototype is not the public runtime, so this is alarm-path evidence,
not a replacement count receipt. The separate untraced B screen uses the
same workload and controls as the pilot, and the held p99 limit stays
3 ms on one CPU and with a half-CPU quota. An inconclusive or missed
pilot does not remove a gate or freeze attempt 2.

**Base pilot.** [Six jobs on `e1ce9ea8`](https://github.com/mkusaka/ritsu/actions/runs/53197879529)
completed the count, timing and one-CPU parts. The half-CPU processes could
not traverse the root-owned fixture directory to read `cpu.stat`. The
[half-CPU-only retry](https://github.com/mkusaka/ritsu/actions/runs/53201236378)
used identical product code; all six jobs observed throttling and zero
lost tasks. The table gives medians
over three hosts. Counts are per reply, sleep or request as noted;
parentheses are the unchanged present core, not an acceptance threshold.

| Cell | x86-64, before → after (present) | ARM64, before → after (present) |
| --- | ---: | ---: |
| `burst-5000-64`, syscalls/reply | 4.254 → 4.259 (5.436) | 4.273 → 4.254 (5.441) |
| `single-5000-64`, syscalls/reply | 4.370 → 4.354 (6.037) | 5.048 → 5.050 (6.040) |
| 1 ms sleep, syscalls | 4.162 → 6.350 (2.104) | 4.110 → 5.328 (2.102) |
| HTTP/1.1, syscalls/request | 7.200 → 5.244 (6.216) | 7.196 → 5.220 (6.214) |
| Single-arrival p99 ratio to present | 1.044 → 1.042 | 0.976 → 0.977 |
| One-CPU held p99, ms | 1.980 → 1.969 | 1.987 → 1.989 |
| Half-CPU held p99, ms | 1.847 → 1.827 | 1.515 → 1.516 |

The highest after-arm held p99 was 1.991 ms on one CPU and 1.958 ms with
half a CPU. Neither pilot changed the existing 3 ms limit.

The deadline-aware path meets the count goal in the HTTP rehearsal but
fails the sleep goal on both architectures. Futex calls per sleep went
from 2.106 to 4.038 on x86-64 and 2.106 to 3.180 on ARM64. The extra
short-wait path is paid on top of the kernel timer; the 8.999 ms
counterexample means simply omitting its signal is not a repair. The
x86-64 Xeon 6975P-C still had a tail on the new base (5.090× → 4.613×
present); the other two hosts were at 0.895× and 1.042× after. Do not use
the three-host median to close B. No attempt 2 freeze follows from these
results.

### Private-bell timer handoff review

**Stop before a scheduler change.** The [thread traces](https://github.com/mkusaka/ritsu/actions/runs/53204253550)
used the same product source as the 6.350 / 5.328 syscall sleep miss.
Subtract the 500-sleep trace from the 1,000-sleep trace on one host per
architecture. Use thread names, futex addresses and the timerfd's epoll
return to distinguish the roles. Because full tracing changes the race,
these totals are an attribution replay, not new medians or time results.

| Calls per sleep in the trace | x86-64 | ARM64 |
| --- | ---: | ---: |
| Worker `timerfd_settime` + blocking epoll wait | 2.000 | 2.000 |
| Worker nonblocking epoll look | 0.472 | 0.404 |
| Timed private worker bell wait | 0 | 0 |
| Worker futex calls | 1.490 | 1.452 |
| Lookout futex calls | 3.048 | 2.988 |
| Total syscalls | 7.012 | 6.844 |

The workers alternate: the worker holding the event role programs the
timerfd and gets the expiry; the peer sleeps on its private bell. At a
role transition the lookout can call the peer on an outstanding use
mark; the trace has 0.542 / 0.520 of these bell wakes per sleep. Workers
made 0.472 / 0.464 wake calls per sleep on the lookout condition variable.
That address is also used when leaving rest, so the totals do not label
each call site. In the recurring short-alarm sequence the racing timed
wait returned `EAGAIN`, the wake syscall returned zero, and the lookout
retried under the gate. The capture shows that
wake and gate contention followed by a worker arming the same deadline
in the shared queue. Once the queue owns the same deadline, the extra
lookout wait is redundant. That does not make it safe to omit the
notification **before** any queue or worker has committed to cover it.

**Cover rule for the proposed private deadline.** A timer would need a
committed event-queue deadline, a committed timed private park of its
registrar, or a posted lookout request no later than its due time. A
role bit alone does not show that the event waiter has sampled the
store. Publish and recheck that cover under the wait handshake; keep
the previous cover until the successor is committed. An event waiter
leaving its role must transfer to a committed private or lookout wait
before any callback. The registrar woken for unrelated work must
transfer its private deadline *before* its next poll or callback, which
can block. Cancellation may leave an earlier duplicate wait; the
ordered store still controls exactly-once expiry.

[The handoff model](../scripts/models/local_alarm_cover.py) starts from
a 1 ms alarm registered 1 µs into a 10 ms lookout wait. With instantaneous
service, overlapping covers preserve the deadline in every reachable
model state. Waiting to see if the registrar parks, discarding the event
cover when its holder leaves, or discarding the private cover on an
unrelated wake each permits 8,999 µs of lateness. The executable
[Loom controls](../crates/ritsu-core-proto/tests/lookout_park.rs) still
reject both an unnotified earlier deadline and a split wait publication.
The handoff model describes obligations, not an implementation proof.

If the newly registered timer is live and the event role is still free
when the registrar parks, `Duty::park` takes that role. Adding a timeout
to the private branch
therefore does not change the traced cost. Using that branch would mean
routing around the existing role while preserving coverage for other
stores and sources, and adding a peer-role epoch or equivalent committed
cover plus two new cross-worker handoffs. Worse, parking happens only
after the current poll returns; it is indistinguishable from a poll that
registers and then blocks when the first notification is decided. This
is more mechanism than the existing wait, not a smaller sleep repair.
Do not run a product count pilot for it. A narrower next trial is to
keep the queue waiter's existing rearm, keep defer-to-lookout for
already covered deadlines, and prefer the old direct attendance path
for earlier uncovered alarms when a peer can take it. That avoids a
second wake path in that case but is not yet a claim that sleep reaches
the present core's count. No Xeon or ARM64 burst work is included here.

### Rule of the free runners

Set on 2027-01-01 before any run of the second candidate, for condition 2, depth, tail, burst after
rest, quota and the protocol cells. The free x64 hosts differ up to twofold in CPU per reply.

1. **Ratio.** On each host take the median over the rounds for each arm, then candidate divided by
   the control. The median of these ratios over the hosts decides.
2. **Controls.** For condition 2 and depth, present and Tokio are two comparisons and both have to
   hold. The better control of each host is not used: which one is better is partly noise, so that
   reference is too good. The other cells keep present as their gate and report Tokio.
3. **Limits** are unchanged: 1.03 for CPU in condition 2, 1.03 for CPU and p99 and 0.98 for the rate in depth, and
   present ±10% elsewhere.
4. **Size.** Ten rounds. 10 hosts for stage 1 (condition 2 and depth), 15 for stage 2, 25 for `tail-busy`.
   A host counts with 8 valid rounds, and 90% of the hosts have to count. Less gives no verdict. A spread of a
   reference no longer excludes a host.
5. **One host** over a limit is reported and is no miss. With "any host over the limit is a miss" an
   unchanged core passed the four cells of condition 2 in 13% of simulated screens with 3 hosts and in almost none with 10.
6. **Builds.** One build for each arm and host. The checkout path has the number of the host, so
   the median over the hosts covers the layout too.
7. **Order.** Stage 1 first. Stage 2 only after stage 1 has passed.
8. **p99 of `single-5000` and `single-5000-64`,** added on 2027-01-01, before stage 1 ran. It judges both on both architectures from the
   samples of condition 2: at most 1.10 of present, Tokio reported. The container could not exclude a loss for the
   [single call after a delivery](task-core-prototype.md#the-look-before-a-sleep), decision 0437. A miss does not end the candidate
   at once: that change is taken out (the tree before it is `1fc174c3`) and the cell is repeated.
9. **Shutdown p99 in `lifecycle`:** at most 1 ms, an absolute limit, on both architectures with 2 and with 8 workers. The
   judge takes the median over the rounds of a host and then over the hosts. **Set on 2027-01-01, after the smoke values were known:** 0.14 ms
   against 0.04 ms of present on x64 and 0.22 against 0.12 on ARM64, one round with 2 workers. Fifteen earlier x64 rounds of `74337928` with 8 workers
   had a median of 0.26 against 0.21. Such a difference matters to nobody; a jump to milliseconds would. ARM64 with 8 workers is not measured.

What it can see, from [recorded x64 rounds](../perf/replacement-rounds.csv) of `74337928` that are drawn again without the level of
each arm ([script](../perf/replacement_power.py), 1,000 to 3,000 screens, one build, build offsets from the HTTP screens):

| Cells | Equal arms pass | Loss found in 90% |
| --- | ---: | --- |
| Condition 2, four cells | 99.8% or more each | CPU 4.0% |
| p99 of `single-5000`, limit 1.10 | 100% | p99 12% |
| p99 of `single-5000-64`, limit 1.10 | 98% | p99 17% |
| Depth, two cells | 97% and 99.9% | CPU 3.4%, p99 3.6%, rate 2.4% |
| Protocols, paced and uploads | 97% or more each | CPU 12%, p99 13 to 19% |
| `tail-busy`, 25 hosts | 99% | p99.9 21% |

The number stays at ten hosts. They are enough for the p99 of single arrivals not to fail an equal arm. A true loss between the limit and the value in the
table is often missed. For `single-5000-64` 30 hosts would find 14.5% and 60 hosts 13%; for `single-5000` 40 hosts would find 10%.
That cell was 4.8 times present on one of the three recorded x64 hosts, in all five rounds and before the
change of decision 0437. A median over hosts hides such a host, so read the range that the judge prints.

Three hosts sample the CPU model as well as noise: `burst-5000` of the candidate against present was 0.87, 0.98 and
1.01 on three x64 CPUs. If the better control of each host is the reference, 30 paced protocol cells of an unchanged
core pass 88% of the screens with 15 hosts, against 99% with each control by itself. A second build for each host
gained at most 1.1 points with 10 hosts, so one is enough on x64. With the old 3 hosts and 5 rounds an unchanged
core passed each of the four small-load cells in 47 to 71% of the screens and each depth metric in 40 to 85%. The cost
by estimate, from the job times of `74337928`: about 18 runner hours for stage 1 on both architectures, and 70 for
stage 2, or about a third less without own queues.

Only three hosts were recorded, for some bulk cells one. ARM64 has no such rounds yet, so run
`python3 perf/replacement_power.py --revision "$SHA" artifacts/*` on its own rounds before reading
its verdict. The verdict on `74337928` stays a miss under the rule that it was run with. The paid runs of
conditions 1 and 3 keep the reference in [the conditions](task-core.md#conditions-for-replacing-the-present-core).
Idle, memory, overload and the earlier-confirmation rows keep three hosts and their own rules.

**Own queues** take part in the paid cells at 8 and 12 workers only. Free smokes and screens run
with shared queues. Only if own queues win there do they get free screens of their own, after a repair of their
[missing help](#depth-reviews-and-small-loads).

### Depth, reviews and small loads

**Help while the CPU is short,** set on 2027-01-01 before any run of this probe. The judged cells `help-one-cpu` and
`help-half-cpu` of the quota group have the placement of `quota-one-cpu` and `quota-half-cpu`, without a client.

- **Workload,** the same in every arm: two workers. One task computes for 100 µs and yields, all the time. Another one waits
  0 to 6 ms on a timer, spawns a short task from its own turn and then blocks its thread for 50 ms. One sample has 200
  blocks. A timer of an hour stays armed, as the timers and sockets of a server do. Where the runtime puts the short task is part of what is measured.
- **Time.** The program reads the clock of the standard library just before the spawn and in the first poll. It uses no counter
  and no timer of the runtime. At both points it also reads `throttled_usec` of the cgroup and the
  number of finished computing turns.
- **Three parts of a wait.** Throttled: nobody had a CPU. Computing: the helper had it and did not look, 100 µs for
  each turn. The rest is *free*: a task waited although the CPU had nothing else to do, or the host took the CPU away. The *held* wait is the wait
  without the throttled time.
- **Valid sample:** both CPU sets on separate cores, 200 short tasks counted, at least one computing turn, throttling in `help-half-cpu`, and the
  plant found in the same round.
- **Plant.** The candidate runs 40 blocks with its mutual looks switched off (`@0`). The short task then has no
  helper. The probe finds this if the median held wait is at least 25 ms, half of the block. Otherwise the round counts for nobody.
- **Limits of the candidate.** Compared with the present core: p99 of the wait and CPU per computing turn at most 1.10×,
  computing turns per second at least 0.90×. The present core leaves a task beside a blocked one where it is, so this comparison alone would accept a
  candidate that lost its help. Therefore also its own limit: p99 of the held wait at most 3 ms. The
  [model](task-core.md#scheduler-first-version) has about 2 ms and one turn if all others are busy and a socket or timer is in use. 3 ms leaves room for one more look.
- **Lost progress:** one short task that has not run 2 s after the last block is a miss, on any host.
- **Reported only:** maximum, median, p99 of the free part, throttled time, and Tokio.

**The workload was changed after a first local run.** The limits were fixed for a runtime with a timer or socket in use, as in a server, and the
first program had none during a block. The armed timer was then added for every arm, and the limits stayed.
The first program stays as a third cell, `help-one-cpu-bare`. It is reported and decides nothing:

- The candidate had a p99 of 6.7–7.4 ms there on a loaded machine, with a maximum of 12.2 ms.
- Without a timer or socket a worker reads the clock only every 32 turns, and it helps when it finds the other one in
  the same turn at two looks. With turns of 100 µs that is 2 × 3.2 ms and one turn, so about 6.5 ms. Longer turns stretch it in proportion.
  Time that other processes take from the CPU comes on top.
- It is not repaired. The present core leaves about half of these tasks waiting until the block ends.

Local check of the probe, not a verdict: ARM64 container on a loaded machine, two samples in each cell, in µs.

| Cell, arm | Wait p50 | Wait p99 | Held p99 | Computing turns/s |
| --- | ---: | ---: | ---: | ---: |
| One CPU, present | 213–214 | 100,100 | 100,100 | 9,970 |
| One CPU, Tokio | 50,060 | 50,070–50,120 | same | 9,860–9,870 |
| One CPU, candidate | 1,395–1,415 | 1,981–1,996 | same | 9,934–9,950 |
| Half a CPU, present | 242–248 | 194,500–196,700 | 94,040–94,060 | 4,762–4,853 |
| Half a CPU, Tokio | 95,410–95,440 | 107,700–111,100 | 50,500–54,260 | 4,330–4,666 |
| Half a CPU, candidate | 1,113–1,212 | 1,953–1,964 | 1,953–1,964 | 4,623–4,789 |

**What the half-CPU cell cannot see:** help that comes late because the helper has no CPU. The block is as long as the throttled half of the period, so the blocking task mostly spawns
early in the running half. A core that helps within 2 ms then seldom meets a throttle, and its wait resembles
the one-CPU cell. The case of a helper without a CPU is mainly sampled in arms without help.

The plant had a median held wait of 46–50 ms, so the probe finds a loss of help. In earlier trials, while other work ran on the same CPUs, the held p99
of the candidate under half a CPU also reached 4.0 and 5.3 ms. The median of the
present core is lower than that of the candidate, because in about half of the blocks its other worker gets the task at once.
**Worker-owned event queues give no help here:** their median was 50 ms on one CPU and the largest of 60 waits 100 ms on two. A computing worker whose own
queue has no socket and no timer never reads the clock (`used` in `Shared::work`, from reading the code). It is not repaired. Whatever the paid
cells show, own queues cannot be chosen before this is repaired and measured in the help cells.

**Which arms can void a comparison,** set on 2027-01-01 before any run of the final candidate. A round and a host qualify for the
comparison with the present core by the present core, its repeat and the candidate only. A bad round of
Tokio voids only the comparison with Tokio. In the quota group the repeat is a second run of the same file, `ritsu@again`. If the median
over the hosts of the repeat against the present core is itself outside a limit, in either direction, that cell has no verdict.
The limits do not change, and earlier runs get no new verdict. The quota group belongs to the second stage: 15 hosts
and 10 rounds. That number is taken from its class, because the resampling had no quota cell.

**Pre-paid depth calibration.** Use one server worker on one logical CPU
on both architectures, with two client threads off the server's physical core
(on two other cores on ARM64). Use 83 and 125 closed 64-byte connections for
the 1,000/12 and 1,000/8 depths. The ARM64 rule was set on 2027-01-02,
after the old two-worker screen gave no verdict and before any candidate
run with the new shape. Do not read an old two-worker run under the new rule.

The stored `baseline-any-*/any.csv` artifacts at `a7e91fa6` show which side
ran out of headroom. Here `client_busiest` is the busiest client thread's CPU
share; `busy_workers` is the server CPU share summed across workers.

| Run and depths | Ritsu client ≥90%, per 100 | Tokio client ≥90%, per 100 | Candidate / `@h32` client ≥90%, per 100 | Server below 0.90 CPUs per worker |
| --- | --- | --- | --- | --- |
| [ARM64, 166 / 250](https://github.com/mkusaka/ritsu/actions/runs/53164316585) | 36 / 44 | 97 / 99 | 70 / 88 and 78 / 86 | 0 in each arm and cell |
| [x86-64, 83 / 125](https://github.com/mkusaka/ritsu/actions/runs/53164310313) | 0 / 0 | 0 / 0 | 0 / 0 in both arms | 0 in each arm and cell |

On ARM64 the median server use was 1.994–1.997 CPUs across the eight
arm/cell combinations. On x86-64 every round was valid and median busiest
client use was 56.7–61.5%. That is a reason to try the one-worker x86-64
placement, not a prediction of ARM64 latency: retain the workload per
worker, take one server CPU away, and leave the same two client threads.
Keeping two workers would need more client headroom than the free placement
provided; lowering the connection count per worker would change the depth.

Before running the ARM64 candidate, qualify both depths with present, its
same-binary repeat, and Tokio only. Require at least eight common valid
rounds out of ten on each of three free GitHub-hosted ARM64 machines. A valid
round has progress on every connection, <90% busiest-client use, at least
0.90 server CPUs per worker, and the existing steal/drift checks. Dispatch
on the immutable calibration ref and download its three raw artifacts:

```sh
gh workflow run prototype.yml --ref "$REF" -f checks=false -f runner=github-arm64 \
  -f 'groups=["any"]' -f 'hosts=[1,2,3]' -f rounds=10 -f workers=1 -f window=10000 \
  -f runtimes=ritsu,tokio,ritsu@again -f 'only=closed-(83|125)-64'
python3 perf/replacement_power.py --depth-controls --revision "$SHA" artifacts
```

The power check centers each arm's own valid rounds, draws simulated ten-host
screens from the three calibration hosts, and uses the existing build
spread assumption. The present repeat stands in for the candidate in that
simulation only. It estimates sensitivity at CPU and p99 ceilings of 1.03
and a rate floor of 0.98; it is not an adoption verdict or a measurement of
between-build variation on those three hosts.

The candidate screen still uses both controls, the unchanged `@h32`
duplicate and the [rule of the free runners](#rule-of-the-free-runners).
Retain the 3% duplicate check over the hosts and the same CPU, p99 and rate
limits. A saturated client or unstable repeat gives no verdict. A single
worker preserves connections per worker but cannot measure cross-worker
handoffs or certify the 8/12-worker projection. It is a prerequisite, not
a substitute for the paid whole-core measurements.

The prototype protocol and census jobs run exact same-revision fixed and
prototype builds with common protocol code. Both Ritsu TLS arms use the socket's
owned halves; the prototype uses its own Hyper spawn adapter and Linux I/O.
The native HTTP/2 smoke is a regression of the unshipped stack, not a candidate
measurement. The draft public compatibility contracts
and the unmatched primitive timings listed above still require reviews
or their named follow-up workloads. Do not substitute the request trace for
comparative help under throttling. Keep the [one-CPU replay](one-cpu-handoff.md)
and the [two-CPU ARM tail diagnosis](busy-worker-arm.md#what-would-distinguish-the-causes)
separate. The next ARM step is the same-revision untraced screen, followed by
request attribution on a qualified miss. The historical traces and the replay
do not qualify this scheduler or establish a cause for its ARM tail.

For gates that cannot be read from numbers, add a reviewed
`replacement-review.json` in each layout's artifact directory. Use the full
`revision`, `layout` (`shared` or `owned`), and a `gates` object whose entries
contain `status` (`pass` or `miss`) and an `evidence` reference to the exact
job, proof or reviewed ledger.
Omit unresolved gates. The keys are `shutdown-proof`, `public-endurance`,
`runtime-audit`, `protocol-audit`, `security-replay`, `miri`, `protocol-replay`,
`primitive-correctness`, `overload-replay`, `local-replay`,
`platforms`, `coverage`, `public-contract`, `public-rollback` and
`confirmation-counts` (separate counter passes for looks, false calls and idle). This records
manual dispositions, not overrides of raw timing or resource checks. For
example, a green opt-in soak does not close `shutdown-proof` or
`public-endurance`. The playbook below is still required on the eventual public
replacement.

For owner condition 2, the exact small-load screen uses the same spinning
client for `burst-5000(-64)?` (five scheduled together per millisecond) and
`single-5000(-64)?`. Both must offer a comparable load: 4,950–5,050 completed
replies/s, launch p99 at most 100 µs, with at least 75% close sends for bursts
and at most 5% for singles. Keep the legacy `even-paced` and `busy-worker`
workloads as diagnostics. Their client-clock quantization does not give a
measured launch-lag verdict.

## Run order and commands

Integrator only, on Actions. Set `REF` to the published, unchanged candidate ref and `SHA` to its full hash, `BASE` to its reviewed fixed predecessor; verify actual checkout SHAs in every artifact. The commands below use `ARMS=ritsu,tokio,proto` for the selectable prototype screen. Re-run with the three correct public-candidate arms and port the named harnesses before claiming adoption; keep client source identical. Stop at the first blocking failure, not just at a red workflow exit. No paid runs if a cheaper prerequisite fails.

**A. Free: contracts, proofs and platforms first.** Start with the API job, admission/shutdown tests and rollback dry run. Inspect run and API step summaries even though API compare is informational in Checks. Then finish both audits and the native/longer correctness checks. On Linux ARM run the ring and all-worker timed I/O tests in an Actions job with a working ring; a cross-build or a native test skip is not evidence.

```sh
gh workflow run ci.yml --ref "$REF" -f full=true -f audit=true
gh workflow run macos.yml --ref "$REF"
gh workflow run prototype.yml --ref "$REF" -f 'groups=[]' -f checks=true
gh workflow run fuzz.yml --ref "$REF" -f seconds=60
for part in 0 1 2 3 4 5 6; do gh workflow run deep-checks.yml --ref "$REF" -f part="$part"; done
# Commands for candidate Actions jobs, not dispatch inputs:
RITSU_REQUIRE_URING=1 bash scripts/check.sh uring
cargo +stable test --locked -p ritsu --test spawn panicking_observers_cannot_strand_the_next_waiter
cargo +stable test --locked -p ritsu-core-proto --test lookout --test shutdown_compat
```

**B. Free: short paired screens.** Run the first line as a plumbing check on Actions, with no verdict. Check `quota-half-cpu` actually put the server into the throttled group before judging any quota result. The quota runner first checks real cgroup membership, readable counters and an echo burst before taking samples. For an untimed local smoke with prebuilt baseline `probe`/`server` binaries, run `python3 perf/baseline.py swap --smoke perf/baseline/target/debug` and `python3 perf/baseline.py quota --smoke perf/baseline/target/debug`. The portable quota smoke exercises launch, PID handoff, counter parsing and replies with file fixtures; only the Linux Actions run can validate throttling. Use raw CSV artifacts, not only the workflow's aggregate table.

```sh
ARMS=ritsu,tokio,proto
gh workflow run prototype.yml --ref "$REF" -f checks=false -f runtimes="$ARMS" -f 'groups=["swap","quota"]' -f 'hosts=[1]' -f rounds=1 -f window=1000
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref "$REF" -f checks=false -f runner="$runner" -f runtimes="$ARMS" -f 'groups=["swap","quota"]' -f window=10000
  gh workflow run prototype.yml --ref "$REF" -f checks=false -f runner="$runner" -f runtimes="$ARMS" -f workers=8 -f 'groups=["swap"]' -f 'only=idle-.*|lifecycle' -f window=10000
  gh workflow run prototype.yml --ref "$REF" -f checks=false -f runner="$runner" -f runtimes="$ARMS" -f 'groups=["micro","any"]' -f 'only=memory-.*|spawn-.*|ping-pong-.*|channel-.*|single-.*|paced-.*|tail-.*' -f window=10000
done
# Diagnostic after a tail miss; the 2 s traced windows cannot pass the tail gate.
gh workflow run dissect.yml --ref "$REF" -f runtimes="$ARMS" -f 'only=one-long-in-200|busy-worker|blocked-worker|one-worker-paced|one-worker-closed' -f rounds=5
gh workflow run multicore.yml --ref "$REF" -f work=rehearse -f commit="$SHA"
```

**C. Free: short overload, protocol and memory screens.** Use the matched protocol recipe below alongside the existing pilot and allocation census. The `--smoke` H2 run does not measure time; the census counts allocations, not latency. Repeat the audits after changing the candidate. Don't substitute `h1cost` historical revisions for the candidate.

```sh
gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=["overload"]' -f 'hosts=[1]' -f rounds=1 -f workers=1 -f runner=ubuntu-24.04
gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=["overload"]' -f 'hosts=[1]' -f rounds=1 -f workers=2 -f runner=ubuntu-24.04-arm
# In a candidate Actions job:
cargo +stable build --release --locked --manifest-path perf/connmem/Cargo.toml
python3 perf/connmem/check.py
python3 perf/h2.py --smoke --native
```

### Protocol cells

From the reviewed **present/predecessor** tree that contains the harness, set `REF`
to its published ref and `SHA` to a reviewed, published replacement commit that
is reachable in the workflow checkout. The second and third rehearsals can
exercise the harness but cannot pass row 1. After correctness checks, dispatch
one architecture at a time on free Linux runners:

```sh
gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=[]' -f runner=ubuntu-24.04 -f 'hosts=[1,2,3]' -f rounds=5 -f protocol_candidate="$SHA"
gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=[]' -f runner=ubuntu-24.04-arm -f 'hosts=[1,2,3]' -f rounds=5 -f protocol_candidate="$SHA"
```

For an untimed Actions plumbing check use `protocol_work=smoke`, `hosts=[1]`,
`checks=false` and `groups=[]` with the same full candidate commit ID. The ARM
plumbing job can use the configured `ARM_RUNNER`; the measurement jobs still
use only the named free runners. Run the smoke on GitHub x64 as well as ARM
before dispatching measurements. For a local debug replay use
`python3 perf/protocells.py --candidate /path/to/clean/checkout --smoke`, or give
a Git revision instead. The
harness archives the replacement's runtime and its support crates as path
packages. Both Ritsu builds keep the present protocol and adapter sources; all
builds use the same peer sources and lockfile. If the candidate's public API
cannot build them unchanged, resolve the incompatibility before using the cell
for adoption. If the candidate also changes protocol code, this isolates the
core; separately verify the exact shipping stack. Old APIs incompatible with
the frozen protocol sources are not silently patched.

Each sample uses fresh processes and 16 client lanes. A closed lane waits for
its reply before submitting again. A paced lane uses deadlines assigned by a
sleeping client pacer at 2,000/s for small exchanges, 500/s for 16 KiB and fresh
connections, and 100/s for 1 MiB. It records launch lag and includes delay past
the deadline in paced latency. Fresh cells include TCP and the full applicable
TLS/WS handshake in reply latency and close the connection before the next
request. TLS uses the same rustls settings, ALPN and certificate algorithm, with
resumption disabled. Every payload and request identity is checked. Per-host
CSV files record CPU per checked request, p99/p99.9, goodput, and accepted and
replied connection rates for the fresh cells. A bulk cell has only 200 replies
per round; its p99.9 is the maximum and is diagnostic. A failed or incomplete
reply invalidates the run, not just that request. The report keeps per-host
medians and displays comparisons against both controls; inspect the raw rows
and the validity rules before deciding anything.

Five rounds took 19 minutes per host on x64, so ten need about 35 (55-minute job
timeout). The server occupies up to two
physical cores, the client another, with the same placement for all three arms.
In the first x64 screen the client used more than 90% of its CPU in the 24 closed
cells other than uploads, so these had no valid round. The client has two threads and a second CPU
there: a free core, or the other thread of its own core. Its use is the higher
of its busiest thread and the mean of both CPUs, and still has to stay at 90% or less.
A host with fewer than two physical cores is refused. Free runners are a
screen, not a guarantee of exclusive physical cores or a valid load.

### Connection census and overload

Use the same `REF` and `SHA` as for protocol cells. Dispatch each workload
separately, screening x64 first, then ARM64:

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  for work in memory overload; do
    gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=[]' -f runner="$runner" -f 'hosts=[1,2,3]' -f rounds=5 -f protocol_candidate="$SHA" -f protocol_work="$work"
  done
done
```

For an untimed debug replay use `python3 perf/gatecensus.py memory --candidate "$SHA" --smoke --out results/memory` and the same command with `overload` and `results/overload`. These exercise the same server/client barriers and case accounting, but with 0 and 8 held connections and without OS sampling. The Actions jobs run stable 1.101.0, use fresh processes per arm and round, and keep the same separate physical server and client CPU sets. The 8-worker memory case is deliberately oversubscribed on a free runner: it tests memory and cleanup, not 8-core throughput. Memory jobs split the worker counts to leave time for building. Estimate per host/worker count: 180 samples, roughly 16 minutes in settle/drain sleeps, with a budget of 22 minutes for startup/handshakes/replies and 14 minutes for setup/build. Overload: 45 samples, roughly 32 minutes in timeout/recovery/drain windows, plus about 1.5 minutes for the two leak controls and the same setup budget. Each job has a 55-minute ceiling; these are budgets, not observed runtimes. A sample with six drains takes about 42 seconds, so expect about 32 minutes for the 45 samples.

- **Memory:** HTTP/1.1, HTTPS, WebSocket and cleartext HTTP/2 via compat. An eight-connection preflight exercises the protocol before the warmed empty sample. The idle cohort sends no application request before the first hold (TLS and WebSocket finish their handshakes; HTTP/2 waits for the peer's initial SETTINGS). Warmed peers each check a 64-byte exchange. Then close all peer sockets, reconcile task/socket counts and sample after two seconds; repeat in the same processes. The census-only allocator measures outstanding Rust-requested bytes, not allocator arena size or foreign allocations. RSS has no such exclusion. Raw rows record heap, RSS, descriptors, sockets and task counts. `host-summary.json` reports median slopes over the paired endpoints for 0→1,000 and 1,000→5,000, both cycles, against both controls. Keep the per-host medians and take the median across hosts separately for each width; check both endpoints and both drains, not only the slopes.
- **Overload:** Offer 12, 20 or 100 simultaneous loopback connections against 10 admission slots (1.2×, 2× and 10× concurrent capacity; the existing `baseline.py overload` still covers paced arrival-rate multiples). Keep two admitted readers stopped after the heads of 8 MiB responses. The other eight admitted clients check a healthy reply while excess sockets get closed at admission. With no reads from either slow client, require two armed write-stall timers, 16 MiB of charged response bodies, and two deadline closes. Verify each partial body after the server closes, then require ten fresh checked replies in each of two one-second windows within 20 seconds, followed by a two-second quiet drain. Run six cycles in the same processes. In the server and the client, reject more than 8 KiB of additional live Rust-requested bytes at any quiet cycle end compared with cycle one. For server RSS, subtract the [free pages of the allocator](#allocator-pages-in-the-overload-check) and reject if both final drains exceed the first by more than 1 MiB; report the free pages separately. The client has no large buffers, so the same budget applies to its whole RSS. Keep comparing socket and descriptor counts. The separate `overload-leak-control.jsonl` must show two rejections: by the live-byte rule when the present server retains 16 KiB after the first full drain, and by the RSS rule when it retains one 8 MiB block outside the Rust allocator at the fourth. Do not include these samples in recovery results. The raw workload rows report both processes' live Rust heap and RSS separately. The common Hyper HTTP/1 fixture on Tokio and on both Ritsu cores through compat has the same 3-second stalled-write deadline, measured using each runtime's timer. The fixture looks at the deadline before it writes. Runs up to 52874219376 did it the other way round and show a recovery of 8 instead of 5 seconds on both Ritsu cores: a poll of a Ritsu stream always tries the socket, so at the deadline it wrote bytes for which the kernel had made room by itself, and the fixture restarted the 3 seconds. Tokio does not try before an event. Do not compare those recovery times. The native HTTP, TLS, WebSocket and HTTP/2 overload stacks do not have matched admission/write-deadline policy in this fixture and are excluded from this comparison; do not infer their overload behavior from it. The timer and charge counts refer to the fixture's write waits and retained response bodies, not all internal timers or kernel buffers. Compare refusal, reply, deadline and recovery counts with both controls; review the raw per-phase records even when the job is green.

In [the first ARM64 overload run](https://github.com/mkusaka/ritsu/actions/runs/52845601863), the present server's first two complete drains each held 27,496 requested bytes, zero tasks, timers and body charges, and 12 descriptors. In contrast, RSS gained 16,789,504–16,793,600 bytes on the second drain, about the size of the two freed response bodies. The old one-step RSS check rejected all three hosts. Warm with the real large responses, not only the preflight replies, and keep RSS and outstanding allocations separate: allocator retention is not growth in live heap. A bounded screen cannot exclude smaller or later leaks.

### Allocator pages in the overload check

[The first x64 run](https://github.com/mkusaka/ritsu/actions/runs/52874169765) gave no verdict. RSS rose in steps of 8 MiB until the third or fourth drain, on the candidate and on Tokio, and the rule of [0398](decisions.md) stopped every host.

**Cause.** The steps are freed response bodies in glibc's arenas. The first 8 MiB body of a process is mapped by itself. Its release raises the `mmap` threshold above 8 MiB and the trim threshold to twice that ([glibc 2.39](https://github.com/bminor/glibc/blob/glibc-2.39/malloc/malloc.c#L3384)). Later bodies come from the arena of the worker that builds them, and the arena gives pages back only when about 16 MiB at its end are free. A step comes whenever an arena has to grow for one more body, which depends on where the slow connections land. A C program with two threads and a chosen placement gives the same steps of 16, 8 and 8 MiB with glibc 2.39 and 2.41, and none with a fixed `mmap` threshold.

**Not an x64 effect.** The [first ARM64 run with six drains](https://github.com/mkusaka/ritsu/actions/runs/52874219376) stopped on two of its hosts with the same steps, once at drain 3 and once at drain 5 of the third round (the third host was still running when this was written). In a native ARM64 container (glibc 2.41, 12 offered connections) the same release fixture shows the steps, with the server on one CPU and on two. Every mapping with more than 4 MiB resident after a drain is an anonymous one on a 64 MiB boundary, as glibc places arena heaps; none is a thread stack. The x64 runners do differ in another way: with two physical cores, both workers share one CPU, while they have two on ARM64. Read the recovery times with that in mind.

| Check | Limit | Reason |
| --- | --- | --- |
| Live Rust heap, each drain against the first | 8 KiB | Unchanged; half the planted 16 KiB leak |
| RSS without free allocator pages, both of the last two drains against the first | 1 MiB | Unchanged budget. The first drain follows a full load, and with the free pages gone nothing else needs warming up. Two drains, so one odd reading does not decide |
| Peak of the free pages, median and maximum per arm | Reported | Compare with Tokio on the same host. More than one body (8 MiB) above Tokio's median is a finding about retention, not a leak |

The first two limits were fixed and committed before any series with allocator readings existed. That version also stopped a sample above 33 MiB of free pages, on the argument that an arena keeps at most two bodies. No sample reached the limit, but one Tokio arena held three, so the argument was wrong and the limit would sooner or later stop the control again. It is now a report.

`mallinfo2` supplies the free bytes. The controller asks for them only at the quiet end of a cycle, so the load, the deadlines and the recovery windows do not change. It counts foreign C allocations as used, which the live Rust heap does not see.

**Container check.** Six samples per arm passed. RSS without free pages rose by at most 153 KiB over the first drain. The rule of 0398 would have stopped 7 of the 18: four of six on Tokio, three on the candidate, none on the present core. A leak of 8 MiB outside the Rust allocator, planted at the fourth drain, was rejected, and so was the 16 KiB leak. These are observations on one machine, not a proof. The x64 series passes only with free bytes inferred from its steps, so x64 still needs a run.

**What users see.** Freed bodies stay resident after an overload, within the observed range:

| Peak of free pages, MiB | Range | Median |
| --- | --- | --- |
| Present | 16.5 | 16.5 |
| Candidate | 0.6–24.7 | 20.6 |
| Tokio | 16.5–32.4 | 28.4 |

This is glibc's default for buffers up to 32 MiB, not a cost of Ritsu. A service that needs the memory back can fix `M_MMAP_THRESHOLD` or use another allocator.

**Limits.** Six drains reject a held step of 8 MiB that recurs every four drains or more often, whatever the retention does meanwhile. A first step at the last drain looks like a single odd reading and passes. Free pages that were never touched count as free but not as resident and could hide a leak of the same size. Whether the free pages would keep growing over many more drains is open.

**Recovery times.** Up to `e8989026` both Ritsu cores needed about 8.0 s in nearly every cycle and Tokio 5.0 s. The 3 s
were one write deadline of the fixture. A Ritsu stream tries the socket on every poll, so at the deadline it still
wrote bytes that the kernel had moved to a peer that read nothing, and the fixture started its timer again. Tokio waits for
an event first. Since `bc7f3851` the fixture looks at the deadline before the socket, and all three arms needed 5.0 s in 36 cycles
in a container with one and two CPUs. Do not compare recovery times across that commit. A timer around each write
in an application [has the same effect](../crates/ritsu-compat/README.md#limits-for-untrusted-clients).

A missing sample or failed assertion keeps its row open. Neither a local smoke nor these rehearsal builds qualifies the exact public replacement.

**D. Paid, only if A–C give a credible route to passing.** Paid whole-core runners for the busy 8/12-worker verdicts and single-arrival CPU; x64 stops at 8 for lack of isolated client cores. `spread` is the 8/12 measurement; `set` alone does not exercise 12. `second` is historical (hard-coded arms) and must not be taken for candidate single-arrival evidence. Confirm the selected candidate setup and sample validity before paying for the full set. The full overload command needs a 32-core host; the short recovery gate is on free runners.

```sh
gh workflow run multicore.yml --ref "$REF" -f work=spread -f machines=arm64 -f commit="$SHA"
gh workflow run multicore.yml --ref "$REF" -f work=set -f machines=both -f commit="$SHA"
# Optional full overload needs a multicore workflow job running this command on the 32-core Actions host:
python3 perf/multicore/overload.py --workers 8 --full --out overload.jsonl
```

**E. Free but longest: final candidate endurance.** Shorten first to check the public path picks the right core. Restart the sequence if scheduling or driver code changes; old results do not carry over. `core-soak` currently builds the prototype example: wire it to the shipping public core before counting it. The `spread=` arms are useful regressions, not substitutes for the final configuration.

```sh
gh workflow run core-soak.yml --ref "$REF" -f seconds=60
gh workflow run duplex.yml --ref "$REF" -f seconds=360
gh workflow run demo.yml --ref "$REF" -f seconds=300 -f clients=4 -f restarts=10
gh workflow run core-soak.yml --ref "$REF" -f seconds=9000
gh workflow run native-soak.yml --ref "$REF"
gh workflow run recovery-soak.yml --ref "$REF"
```

### WebSocket handoff limit

`cargo +stable test --locked -p ritsu-ws --test http handed_out_websockets_outlive_the_http_admission_seat -- --nocapture`
checks the present behavior: with `max_connections = 2`, five upgrades remain
open and carry frames after the handlers return, while the HTTP monitor counts
zero current HTTP connections. Five is a demonstrated lower bound, not a
limit on the number of handed-out sockets. Handlers that keep running instead
of handing off a socket still occupy their HTTP seats.

Proposed application limit (no public contract change): acquire a separate
bounded WebSocket permit before sending 101, decline the upgrade (for example,
with 503) if no permit is available, and move the permit with the socket to
its new owner. Release it on drop and leave file-descriptor headroom for both
limits. If the owner wants one combined HTTP-plus-upgrades limit, review a
transferable admission permit at the handoff boundary separately; the current
HTTP shutdown and reporting behavior must not change implicitly.

## Coverage to carry over

Use `git diff --name-status "$BASE..$SHA" -- 'crates/*/proofs/*' 'crates/*/temporal/*' 'crates/*/irc11/*' '*loom*' 'fuzz/*' 'scripts/*'` and the changes to `scripts/check.sh`, `scripts/ci-select.py`, `docs/proof-gaps.txt` and `docs/mutation-gaps.txt` as the file inventory. Compare with the same command for the historical rehearsals (`421b9879^..c67a2972` and `bfcf662a..08e05a30`). A removed mechanism may retire its implementation-specific proof; the invariant it enforced still needs a disposition. Review mixed roots per claim, not per file.

| Fixed evidence that changes or disappears | Moved-core evidence to run and named residual gap |
| --- | --- |
| Verus fixed queue/steal/vacancy/retirement: `ritsu/proofs/{steal_dispatch,vacancy,return_handshake,returns,support/drive}`, `verus-async/proofs/{stealing,shared/vacancy}`, `verus-async/temporal/vacancy`. | `queue`, `place`, `watch`, `token`, `room`, `task_rights`, `task_state`, `term`; `queue-proof.py`, `place-proof.py`, `duty-proof.py`, `token-proof.py`, `room-proof.py`, `rights-proof.py`; Loom `runtime_loom`, `call_loom`, `room_loom`, `task_loom`; whole-scheduler `runtime_shuttle` and `offer_shuttle`. **Gap:** arbitrary-history service across transfer, queue locks and deferred publication. The [room proof](core-park-proof.md#retry-admission) now covers first-in, first-out retry tickets with refunds, not the public adapter, callbacks or a wake that panics after the poll has returned. No temporal successor for the full vacancy service claim. |
| Verus fixed driver and event paths: `ritsu/proofs/{clock_owner,edge,edge_budget,native_subscription,readiness,registry,registry_delivery,support/driver_token}`, `verus-async/temporal/{driver,edge}`. Loom `ritsu/loom/tests/{deadline,io_driver,readiness,remote,wait_map}` and mixed `verus-memory/loom/tests/detached_event`. | `readiness`, `slab`, `timers`, `watch`, `lookout_park`; `readiness-proof.py`, `timer-control.sh`, `lookout-control.sh`; `timers_loom`, `alarm_loom`, `readiness_check`, `local_park`, native `lookout`, readiness, socket and local handoff tests. Preserve any driver-independent buffer/append/notification projections. **Gaps:** actual readiness lookup and socket ownership through migration, callback unwind/delivery, native event arrival and timers across all pollers; no end-to-end successor for the old temporal-driver obligations. |
| `ritsu/proofs/shutdown`, fixed reply/cleanup and `verus-memory/proofs/support/join_arena`; fixed suites `shutdown-proof.py`, `drive-proof.py`, `dispatch-cuts.py`, `vacancy-proof.py`, `driver-token.py`, `subscription.py`, `edge-control.sh`, removed sections in `e2e.sh`, `memory.sh`, `temporal.sh`, `slot-control.sh`, `buffer-control.sh`, `channel-control.sh`, `sync-control.sh`. | `closing` + `task_rights`, `closing-proof.py`, shutdown/link and hostile runtime regressions; `future-cuts.py`/`observer-cuts.py` on the remaining shared ready-set and observer code. **Gaps:** retirement token for the actual slot, pinned exit, callbacks/rings and final worker join; an arena `Member`/`Slot` model is not a proof of the actual new join result. Preserve still-live buffer, permit and pool controls. Replant each applicable lost wake, duplicate poll/retirement, stale key and stranded retry fault against the candidate; require failure at the intended assertion. |
| Fixed iRC11 `verus-memory/irc11/{driver_occupancy,driver_stop,driver_token,interrupt,vacancy_hint,worker_credits,worker_returns}`. | Retired representations no longer need proofs in isolation. Check new SC task/seat projections and use `runtime_loom`, `call_loom`, `room_loom`, `local_park` for bounded races. **Gap:** no equivalent weak-memory proof of the moving queue/stock/visibility chain, pinned hints, local interrupt and shutdown/JoinSet composition. Re-run retained weak-memory roots with iRC11 enabled; a skipped root is not green evidence. |
| Miri `miri-tasks`: fixed cases in `spawn`, `remote_task`, `stealing`, `worker_cleanup`, `poll_cleanup` and teardown. `miri-io`: fixed `inline-readiness` edge/observer/attempt selections and `clock_shutdown`; `miri-sync`, `miri-memory` and the unaffected H2/file/ring paths stay, but refresh links. | `miri-proto` tests task histories, migration, local executor, alignment, cancellation/drop and pin lifetimes under both borrow models. Replay portable fixed-task obligations against public `ritsu` as well; port attempt/observer/edge coverage to source and waiters and timer cleanup to the live timer store. **Gaps:** kernel delivery and threaded OS behavior cannot be inferred from Miri; no substitution with an old fixed backend in the model crate. |
| Fuzz: `fuzz/Cargo.toml` has no fixed scheduler-only target; parser and scripted connection/session/acceptance targets stay (`http_*`, `h2_*`, `h3_*`, `hpack`, `qpack`, `tls_accept`, `ws_*`). Rehearsal changed resolution, not the targets. | Run all current targets using `fuzz.yml` on the candidate; check transport/session targets that bypass scheduling still do so. **Gap:** fuzzing those paths does not exercise migration/park/cancel races; seeded scheduler histories, Loom/Shuttle and native regressions cover those separately. |

In the candidate job run `bash scripts/check.sh affected`, `bash scripts/check.sh models`, `bash scripts/check.sh miri`, `bash scripts/check.sh temporal`, `python3 scripts/audit-tests.py`, and `python3 scripts/proof-coverage.py --check` (use the updated suite list after moves). Also run `cargo +stable test --locked -p ritsu-core-proto --test runtime_loom --test call_loom --test room_loom --test timers_loom --test alarm_loom --test runtime_shuttle --test local_park` or the moved selectors; verify that each named target and surviving negative control executes. Review every removed control against its live assertion, even if the old source no longer compiles. The audit's 31 original cases and resource bounds are not replaced by this inventory.

## Contract to carry over

Classify every source/API delta as preserve, approved change with migration, or unresolved. These are rehearsal observations, not approvals. Generate the candidate list with the API command in row 11 plus `git diff "$BASE..$SHA" -- crates/ritsu/src crates/ritsu-compat/src crates/*/Cargo.toml`; compare against the six package results and rustls identity from the API job. A tool error is unresolved, not a clean API diff.

| Surface | What callers need to know |
| --- | --- |
| Admission, placement and sizing | `Runtime::{new,builder,with_work_stealing}` and `RuntimeBuilder::{capacity,workers,work_stealing,io_driver,build}`: runtime-wide `workers × capacity` instead of per-worker seats; cap default at 64, reject counts outside `1..=64` and overflow at build. Work can move after first poll, with no same-thread cleanup/order promise; use `spawn_local` for owner-affine work. `Spawner::{spawn_on,spawn_preferred,spawn_on_wait,spawn_preferred_wait}` and `HyperExecutor::on_worker` validate a worker but don't place work in the first rehearsal; retire together only as approved, with ordinary submission as migration. `outstanding_tasks`/`outstanding_on` describe listed work, not where the task runs. Keep `SpawnError::{kind,into_inner}` and the `SpawnErrorKind::{Full,Closed,InvalidWorker}` dispositions until approved otherwise. Preserve retry forwarding after callback panic and rejection before cancellation; the first two trials did not establish that contract. The [first-in, first-out handoff](progress.md#capacity-handoff-during-waker-replacement) passes ports of the ten failed cases, and the [third rehearsal](progress.md#2026-12-31--third-public-core-rehearsal) passed the public failed-waker regression. That is not an exact-candidate pass. It can return `Full` for a last seat that is assigned to a waiter, which the [owner has to decide](task-core-stage2.md#owner-decision-capacity-handoff). Later handle-returning `spawn`, fallible `try_spawn` and public scopes are separate decisions. |
| Driving and I/O | `LocalExecutor::new` uses a lazy caller-owned driver; `LocalExecutor::with_io_driver`/`RuntimeBuilder::io_driver` no longer select one (`IoDriver::{ReactorThread,Worker}` compatibility spellings). Check `LocalExecutor::polls_io`, `Runtime::polling_workers`, `LocalExecutor` type/auto traits, `tick` and `run_until_with_spin_budget`. `Runtime::block_on`, `Spawner::current` and `NoRuntime` must preserve documented caller context, borrowing root and same-runtime worker refusal; do not confuse nested local polls with nested Tokio `block_on`. Cross-owner socket waits transfer a watch, not the existing waiter; timer/source ordering follows observed events, not fixed-owner priority. Explicit `EMFILE` during setup may replace fallback; test retry and partial cleanup. Audit `inline-readiness` feature removal and, even though unstable, removal of `internal::shutdown_idle_reactor`, `internal::shutdown_idle_timer` and signature changes to internal `local_executor`/`LocalPoller`/`LocalQueue`. |
| Handles, shutdown and protocol defaults | `RemoteTask` changes from alias to wrapper; recheck `AbortHandle`, `DetachOnDrop`, `JoinSet` keys, auto traits and result/error propagation. `RemoteTask::compact_abort_handle` and `JoinSet::compact_abort_handle` have no special relay advantage; use `abort_handle` if eventually removed. Keep drop-cancels vs detach, pin identity, panic reporting, and exactly-once result/disposal. `Runtime::{shutdown,shutdown_timeout,shutdown_background,shutdown_graceful}` and `ShutdownTimeout::workers` / `RunningWorker::{index,task_name}` must report actual stuck workers and preserve documented diagnostics (one trial lost names), not a selected index. Document worker-initiated self-exclusion and close-before-cancel without promising preemption. `serve`, `serve_with`, `serve_requests`: default connection scope, limits and cancellation of detached work including upgrades would change lifetime; decide and document explicitly, with compat, TLS, WS and HTTP tests. Unrelated API changes in the comparison log (including rustls identity) must not slip into the swap range. |

## Rollback

Keep the swap in one non-merge range `BASE..SWAP` on an otherwise green tree. Tag `fixed-core` at `BASE` immediately before the integrator publishes the range. On a **disposable candidate checkout**, before shipping, verify:

```sh
test "$(git rev-parse HEAD)" = "$SWAP"
test -z "$(git status --porcelain)"
git merge-base --is-ancestor "$BASE" "$SWAP"
test -z "$(git rev-list --merges "$BASE..$SWAP")"
git revert --no-commit "$BASE..$SWAP"
git diff --cached --exit-code "$BASE" --
git diff --exit-code --
cargo +stable test --locked -p ritsu --test spawn --test shutdown
```

After adoption the integrator can commit that revert as one change. Hold dependent API changes for one week; after that there is no claim that later commits revert without adaptation. No public feature switch or dual-backend release. Keep the tagged fixed source available as a benchmark control for as long as these comparisons are maintained; build it in the same job from `git archive` as a path dependency, with fixed 0.1.0 and moved 0.2.0. The first rehearsal's `BASELINE_FIXED="$BASE" python3 perf/baseline.py micro --runtimes fixed,tokio,ritsu --only spawn-outside-1 --rounds 1` builds paired bench/server binaries; port that path to the swap probe and other harnesses before using those rows to approve the candidate. Check source revision and dependencies in the artifact. The last full test of the fixed runtime is at its tag; side-by-side benchmarking is not support for two production cores.
