# Checked beside the conditions

Keep the present core until the [six conditions](task-core.md#conditions-for-replacing-the-present-core) and the blocking rows below pass on the exact replacement. None of the rehearsals is that candidate. The replacement is authorized once all agreed conditions pass; decisions on changed contracts or defaults must still be settled as part of those conditions. Passing a smoke, a name inventory or a proof of a model does not pass an adoption row. The six conditions and their rules are unchanged.

**Comparison rules, set before running:** Use the compiler rules below, the same workload and client, equal worker and resource limits, separate client/server CPUs, fresh processes and rotating order within each round. Screen on free Linux x64 and ARM64 runners; judge performance on at least three hosts per judged architecture, five complete rounds per host. Pair within host, report host medians and median of those medians against **both** controls. Below, “present +10%” means at most 1.10 times the same-host present median on every valid host (for throughput, at least 0.90 times); compare to Tokio in the same rounds but do not make Tokio's absolute result an extra gate here. Hard resource/correctness bounds apply to every valid repetition. For a timing verdict keep all raw results; fewer than five common valid rounds on any host, client CPU above 90% of one assigned CPU for a non-spinning client, client p99 launch lag over 100 µs where paced, or reference interquartile spread over 10% makes the cell inconclusive. The spinning paced client needs a dedicated physical core; its near-100% CPU is intentional, not proof of a bottleneck. Use the stricter validity rules of an existing experiment when applicable; record missing fields rather than treating them as zero. A missing or inconclusive blocking result keeps that row open. No timing verdict from a smoke, this Mac, a loopback client bottleneck or a different scheduler revision.

**Compiler rule:** Keep the existing x64 stable pin (1.101.0). For ARM64
qualification, build the exact candidate and each control with official
Rust **1.100.0**, portable GNU targeting, and the same linker and flags.
Require equal executed atomic modes; an unknown receipt is not a match.
Repeat once with both arms on the then-current official stable and report
that run beside the pinned result, including its executed modes. The
confirmation does not replace the pinned verdict or change any limit.
Symmetric `+lse` remains diagnostic. See the [native matrix](rust-version.md#native-matrix-results).
The ARM64 comparison harness records `replacement-atomics.json`: checkout,
compiler, measured binary hashes, and the GDB-observed add/CAS/swap path in
each binary. This verifies the probe path, not the number of timed atomics.
`arm_stable_confirmation=true` takes the separate current-stable baseline
receipt. The full candidate judge and dispatch plan stay with the opt-in
core, its queue layouts and the candidate-specific fixtures; the protocol
control judge does not import those features.

Before the switch use `ritsu` (present), `tokio` and the prototype configuration on the candidate, with identical protocol code for the two Ritsu arms. After wiring the replacement into public `ritsu`, rebuild the controls from its actual predecessor and use `fixed, tokio, ritsu` (see [rollback](#rollback)). A prototype-only run can reject an idea; it cannot pass the public replacement. Non-performance rows instead compare the candidate to the fixed revision and the documented public contract; Tokio is not an oracle for Ritsu behavior.

| # | Area and evidence already available | Smallest remaining check and how to run it | Criterion and effect |
| --- | --- | --- | --- |
| 1 | Protocols. [Second rehearsal](task-core-stage2.md#what-the-trial-showed) compiled and ran HTTP, TLS, WebSocket and compat; [`h1cost`](../perf/h1cost.py) has HTTP/1, TLS and WS cost cells; [HTTP/2 pilot](http2-measure.md) and [connmem](connection-memory.md) are not matched moving-core service measurements. | **Wire harness ready; split candidate timings still open.** For correctness run `python3 perf/protocells.py --candidate "$SHA"` on Actions with the [protocol recipe](#protocol-cells). It checks HTTP/1.1, HTTPS, WS, WSS and Hyper HTTP/2 through compat (cleartext and TLS); the private native driver is a separate report-only comparison. In both closed and paced modes, run 64 bytes each way, 16 KiB each way, 1 MiB upload and 1 MiB download on persistent connections, plus one 64-byte exchange per new connection. Run `python3 perf/h2.py --smoke --native` for the existing H2 path and `cargo +stable test --locked -p ritsu-http -p ritsu-tls -p ritsu-ws` for protocol regressions on Actions. | **Block** on any lost, wrong, truncated or unaccounted reply across the full matrix. For timing use the [split protocol decision](#split-protocol-decision): CPU and p99 at fixed load, goodput and connection rates at capacity, unchanged present +10%. Missing calibration or candidate evidence blocks. The unshipped native H2 cells are **report-only**, without waiving the separate HTTP/2 release gate. |
| 2 | Tail. [Baseline](baseline.md#uneven-load-64-connections-and-5000-requestss-unless-stated) measures busy and blocked polls and one-worker accept; [`dissect`](../perf/baseline.py) and [multicore](multicore.md) already record p99.9 and max. | **Gap: paired candidate rounds and first burst after idle.** Run `python3 perf/baseline.py any --only 'tail-.*' --runtimes "$ARMS" --window 10000` on Actions at 20,000/s (≥100,000 successful samples), with a rare long poll, one computing task, one blocking poll and all connections accepted on worker 0. The paced client's histogram gives max to within 1%; `dissect` can diagnose a miss with shorter windows and exact sampled maxima. In `one` mode fixed Ritsu pins the accept loop and children there (adverse control). The other arms each use one accept task, not a guaranteed single accepting worker after migration; record this distinction rather than claim affinity was proved. `swap` adds 100 bursts of eight already-connected clients after 100 ms of silence, recording first and last reply of each burst. | **Block** if sustained p99.9 or burst-last p99 exceeds present +10%, or any issued request is lost or expires. The paced client checks reply identity and bounds its drain; compare offered goodput separately, since it can stop scheduling more work at the window boundary. **Report** max for every arm and burst-first p99; a single observed maximum is not a bound. For the burst, require p99 send span below 1 ms so it represents one burst. |
| 3 | CPU shortage. [Multicore](multicore.md#what-a-second-worker-costs) has two workers on one logical CPU and separate-core controls, not CFS bandwidth limits. | **Gap: container quota and help.** Dispatch `gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=["quota"]' -f runtimes="$ARMS" -f window=10000`: two workers restricted to one CPU, then the same CPU placement with a cgroup-v2 server quota of 0.5 CPU (50 ms/100 ms), client on another physical core outside the cgroup. Require a nonzero throttled-period delta in the quota arm. Collect `cpu.stat` deltas plus CPU/reply, p99/p99.9 and goodput, paced at 20k/s with a computing poll; record voluntary switches and whether throttling actually occurred. Separately queue a short runnable behind a 50 ms block (same placement and independent timestamp as `probe proto rescue`) beside sustained CPU work and record ready-to-first-poll p99/max on both placements. The existing `perf/baseline/target/release/probe proto rescue 1000` (Actions only) is prototype-only and cannot qualify a throttled comparative help result yet. | **Block** on lost progress, or p99, CPU or goodput outside present +10% in either confirmed cell. **Report** throttled time, wake/run counts and helper delay (distinguish a helper without CPU from a runnable left waiting while a CPU is available); the original ~1 ms promise in its applicable conditions still holds. |
| 4 | Cross-worker primitives. [Baseline](baseline.md#tasks-and-channels) and [multicore](multicore.md#what-more-workers-gain) have spawn/join, ping-pong and 8-to-8 channels. [Audit rehearsal](audit-rehearsal.md#resource-bounds-and-shutdown) has file/job, timer, waiter and cancellation cases. | Run `python3 perf/baseline.py micro --only 'spawn-.*|ping-pong-.*|channel-.*' --runtimes "$ARMS"` and `cargo +stable test --locked -p ritsu-core-proto --test threads --test process` on Actions. **Gap: matched contention/lifecycle cost** for mutex and semaphore (eight contenders, capacity one; include cancellation), 10,000 coexisting timers, abort+join of 10,000 already pending tasks, bounded batches of 64 file jobs and eight concurrently reaped short child processes. Extend `perf/baseline/src/bin/bench.rs` for unmatched timing cells, reusing the existing primitive and process tests as workload checks. Verify cross-thread polling/wakes separately, not by pinning candidate jobs. | **Block** on lost values/permits/tasks, early timers, lost file results or unreaped children. **Report** ns/op, throughput and p99; flag a repeatable >10% cost against present. |
| 5 | Memory. Baseline has live heap and RSS per task; [connmem](connection-memory.md) splits cold/warm protocol allocations across three arms; [overload](overload.md) records warm/peak/final RSS. | Run `python3 perf/baseline.py prototype-counts --runtimes "$ARMS"` with Linux strace, `python3 perf/connmem/check.py` after the build in C, and the `swap`/overload commands in rows 6–7. **Harness ready; public-candidate results open.** Run [connection census](#connection-census-and-overload) `memory` jobs for empty, 1,000 and 5,000 held idle and warmed connections, at 2 and 8 workers. Attach paired RSS and requested heap slopes. Repeat the burst and sample two seconds after complete cleanup, not while jobs still own charges. | **Block** if a trivial idle task exceeds 256 requested heap bytes, native object counts fail to return, or the bounded overload case fails its live-heap or sustained-RSS drain rule. **Report** remaining slopes, peaks and any >10% memory cost versus present. |
| 6 | Idle. [Idle protocol](task-core-idle.md#which-source-was-measured) counts empty prototype waits; `prototype-counts` and `watching` don't pair a quiet socket/timer workload. | Run `python3 perf/baseline.py swap --runtimes "$ARMS" --only 'idle-.*' --window 10000 --workers 2` on Actions; repeat with `--workers 8`. Measure after settling, empty and with 64 idle TCP sockets each with a registered far timer. Report server CPU ms/s, scheduling activations/s and voluntary switches/s from Linux process threads. Activations include preemption and are a conservative wake proxy, not exact wake tracepoints. | **Block** if CPU exceeds max(present +10%, 1 ms/s) or activations exceed max(present +10%, 2/s). **Report** the wake proxy and, if it moves, trace the excess; no periodic spin on quiet sockets/far timers. |
| 7 | Overload. [Paired overload](overload.md) has >capacity arrivals, full task admission, cancellation and recovery; [duplex](../.github/workflows/duplex.yml) and [demo](../.github/workflows/demo.yml) exercise backpressure and real restarts. | Run `python3 perf/baseline.py overload --rounds 1 --workers 1` on x64 (2 workers on ARM64) for 1.2/2/10× offered load and the storm; E replays application/TLS progress. **Harness ready; public-candidate results open.** Run [connection census](#connection-census-and-overload) `overload` to combine slow readers, refusals and healthy replies in the same admitted cohort. Replay `cargo +stable test --locked -p ritsu-http --test duplex blocked_writes_time_out_but_a_slow_source_does_not` for the native write deadline, and the [handoff test](#websocket-handoff-limit) for detached upgrades. | **Block** on unbounded growth, missing refusal/deadline, incorrect accounting, counts not returning, or no healthy progress after load drops. Require documented recovery (two qualifying one-second windows) within 20 s; report time and accepted/refused counts against both controls. |
| 8 | Lifecycle. [LocalExecutor](local-executor-new-core.md) has native counts and handoff cases, [audit](audit-rehearsal.md#resource-bounds-and-shutdown) has partial start failure and shutdown with live work; demo restarts exercise the app. | A: `cargo +stable test --locked -p ritsu-core-proto --test runtime a_nested_block_on_keeps_the_tasks_going` for nested runtime behavior; replay on the public candidate. Run `python3 perf/baseline.py swap --only lifecycle --runtimes "$ARMS"` on Actions: 100 short runtimes in the same process, starting through first poll and separately shutting down with a pending task. For caller-owned local work beside a runtime also rerun `--test local_executor --test local_compat` and `--test task_cost local_wait_costs`; Tokio uses a current-thread local executor as a cost reference, not a promise to support nested `block_on`. | **Block** on missing cleanup, failed/timed-out shutdown, or lost documented local/foreign/nested behavior. **Report** start and shutdown p99/max, flag >10% vs present; leave timing of coexistence open until measured. |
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

#### Controls-only protocol calibration

The [headroom trial](trials/protocol-control-headroom.md) registers the 39
outstanding cells and acceptance rule. It does not build a candidate: the
three arms are present, a new process of the same executable, and Tokio.
Eight free jobs cover three hosts per architecture at the original worker
widths, plus one extra paced host per architecture. A smaller closed client
placement is a scout, not a pass for the wider placement. The
[8/12-worker ARM64 gate](multicore.md#paid-replacement-qualification)
is separate and remains open.

#### Stage 2 checklist: the calibrated protocol slice

**Superseded by [0677](#split-protocol-decision).** The following budget and
command describe Round 1 only. Its two-worker paced placement cannot vote
for either one-worker measurement. Do not dispatch this as the split gate.

- After Stage 1 and Deep pass on the reviewed exact candidate, review the
  focused controls replay. It must reproduce the usable ARM64 paced
  `ws-tls/download` placement. Keep the other 38 cells open; do not schedule
  them on the same free topology. The first calibration could not establish
  90% unconditional detection on the 15-host plan, so check that risk before
  paying for a full candidate screen.
- Budget **15 free ARM64 measurement jobs + 1 free report job**, zero x64
  jobs for these 39 cells, ten two-second rounds per host. At three jobs in
  parallel, five waves at a budgeted 4–6 minutes per job are **20–30 minutes
  plus queue and report**. The controls-only ARM job measured 2m51s of runner
  steps; the budget includes a cold candidate archive build. The unchanged
  nonprotocol Stage 2 planner adds **190 free measurement jobs** and **20
  report jobs** (the reports follow ordinary runner policy). Thus the
  eligible measurement budget is **205 jobs**. At the six-slot cap, a
  provisional mean of 14–24 job-minutes gives **8–14 hours plus queue and
  report time** for those measurements, not an observed end-to-end bound.
- Dispatch only on the checked predecessor ref with this harness and a
  published exact `SHA`. Keep the two server cores, separate I/O and pacer
  cores, 175 µs lead, 16 lanes, compiler and atomic receipts. Retain at least
  eight common valid rounds on at least 14 of the 15 hosts. Use the candidate
  acceptance rules and raw replies, not the report job's success or the
  calibration comparison against Tokio.

```sh
gh workflow run prototype.yml --ref "$REF" -f checks=false -f 'groups=[]' \
  -f protocol_work=protocol-stage2 -f runner=github-arm64 -f rounds=10 \
  -f 'hosts=[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15]' -f protocol_candidate="$SHA"
```

#### Split protocol decision

| Decision | Status | Conditions |
| --- | --- | --- |
| [0677](decisions.md#decisions), 2027-01-04 | Accepted by the integrator, conditional | Only a calibrated placement votes. All 16 timings (four workloads × two loads × two architectures) remain required. The other combinations have assigned follow-up below. No 10% limit changes. |
| [0685](decisions.md#decisions), 2027-01-05 | Final routing after the [single repair](trials/protocol-control-headroom.md#round-3-2027-01-04) | Seven free, six larger capacity, three larger fixed loads pending separate approval. No further free calibration. |

| Representative | x64 fixed | x64 capacity | ARM64 fixed | ARM64 capacity |
| --- | --- | --- | --- | --- |
| `h2/64` | Larger, new | Larger | Larger, new | Free |
| `h1/upload` | Larger, new | Larger | Free | Larger |
| `ws-tls/download` | Free | Larger | Free | Free (Round 2) |
| `h1-tls/fresh` | Free | Larger | Free | Larger |

- [ ] Match the passing controls profile, compiler, topology and window for
  **each** free vote: eight seconds fixed, 256,000 closed H2 requests or
  4,096 closed WSS requests (the original [Round 2](trials/protocol-control-headroom.md#round-2-2027-01-04)
  profile). The other nine cells require new on-host calibration. Never
  replace these timings with the median of the usable hosts in a failed cell.
- [ ] After Stage 1 and Deep, qualify the exact public replacement against
  its predecessor and Tokio. Port the split profiles to the candidate judge
  before dispatch. Neither a control-only run nor an old verdict counts.
- [ ] Retain full wire checks and count gates before the swap. Track all
  displaced timings by the assignments below; none is recorded as passed.

| Old | New (conditionally accepted) | Reason and cost in coverage |
| --- | --- | --- |
| 6 shipped stacks × 5 payloads × 2 loads × 2 architectures; 39 calibration gaps | Per architecture time `h2/64`, `h1/upload`, `ws-tls/download`, `h1-tls/fresh`, each at fixed load and for capacity. Keep the full wire correctness matrix, independent native H2 gate and all existing count limits. | Four distinct paths: persistent small, receive, send and new connection. No timing veto for the other combinations, including 16 KiB thresholds, H2 bulk/credit and TLS, plain WS, cleartext accept or TLS upload. Counts cannot restore those vetoes. |
| CPU, p99 and rates all block in both loads | At the same offered load judge server CPU/checked reply and deadline-to-checked-reply p99 only; both ≤1.10× present. At saturation judge checked replies/s and both byte rates, plus accepts and replied connections/s when fresh, each ≥0.90× present. Report the other columns. | A metronome sets moderate goodput. A closed loop changes the offered load when service slows. Lose busy-load CPU and tail vetoes; do not infer capacity from CPU/reply. |
| 1 x64 / 2 ARM64 workers, 16 lanes; two physical paced client cores | One worker on a separate physical core, four paced lanes. x64 I/O and pacer on siblings of **one other** core (sum CPU ≤90%); ARM64 on separate cores (each ≤90%). Same 175 µs lead, p99 launch lag ≤100 µs; achieved rate within 1% of plan. | Check delivery directly. Does not cover ARM64 worker handoff or 16-lane paced queueing. SMT time is not exclusive capacity. |
| Closed: four x64 / eight ARM64 client cores, short fixed counts | One server core, 16 lanes split over three physical client cores on free ARM64 or four on a larger host. Require ≥1 s, server CPU ≥95% of a core and busiest client ≤90% in each arm. No x64 free capacity vote. | Demand a busy server and spare clients together. Measures sustained checked closed throughput at this concurrency, not a maximum open-loop rate or SLO. |
| 15 hosted jobs per calibrated candidate slice, ≥14 usable; original wider placements unavailable | Calibration: four free hosts per architecture, all required. Candidate: retain 14/15 free; on a separately approved larger venue require all three independent hosts, ten rotations with a fourth arm (present repeat) and ≥8 common rounds on each. Never pool placements. | Share the [approved paid reservations](multicore.md#paid-replacement-qualification) with 8/12 checks after the free gates; three hosts offer less fleet coverage. |
| Per-valid-host present bounds; Tokio reported; earlier controls judge checks the fleet median for duplicates and plants | Keep the per-host candidate bounds and matched Tokio report. Also require the duplicate within 0.90–1.10 and each single-metric plant rejected **on each calibration host**. | One noisy host must not disappear in a fleet median. |

Keep the compiler/atomic receipts, exact counts and bytes, zero errors,
reference IQR ≤10% and missing-evidence stop. A bad reply blocks; a client
stall, unsaturated server in the capacity test or escaped plant cannot
establish a server regression or a pass. An inconclusive required metric
keeps the switch open. Decision 0678 permits only the bounded paid plan below,
after the free screens; it does not pass an unresolved calibration or change a limit.

#### Paid qualification after the free stages

1. Finish correctness (including all Deep parts), Stage 1 and all free
   Stage 2 measurements on the **exact public candidate**. Inspect the
   free judges, calibration and audit evidence: a green Actions run can
   still have an unfit cell. No pilot, predecessor-only run, skipped
   required job or controls-only calibration can certify a candidate.
2. Record the reviewed passing inventory in `.github/qualification-free.json`
   on the published workflow ref. Use the shape `{"candidate": "FULL_SHA",
   "present": "FULL_PREDECESSOR_SHA", "passing_runs": {"correctness": [IDS],
   "stage1": [IDS], "stage2": [IDS]}}`, with distinct integer IDs and all
   required runs, including all Deep parts. The review certifies completeness
   and the measurement verdicts; it is not a dispatch input or a substitute
   for those judgments. The free plan job separately checks the current
   Actions run/job conclusions, workflow, exact candidate head SHA and
   GitHub-hosted placement; unrelated skipped jobs do not count as receipts.
3. Use `python3 perf/replacement_judge.py paid-plan` to print the six jobs,
   minutes and price. Only the explicit `paid-qualifying` mode with
   `work=qualify`, `machines=both`, the exact reviewed SHA/present and the
   matching `free_runs` JSON can allocate them. The workflow ref must carry
   the exact predecessor product sources and the approved harness. The
   fixed caps are six jobs and 255 machine-minutes including setup. The
   [updated plan](multicore.md#paid-replacement-qualification) estimates
   249 minutes ($4.67 standard, $5.63 ceiling). No automatic or workflow rerun.
   **Hold dispatch:** fixed H2 on both architectures and fixed x64 H1 upload
   add 90 minutes ($1.69 standard, $2.36 with premium x64) outside this
   authorization. Obtain explicit approval and add the fixed-load collector
   and judge before scheduling the combined run. Keep all fixed-load cuts.
4. Each ARM64 reservation runs the 8/12-worker spread and set, then H1 upload
   and fresh HTTPS capacity. Each x64 reservation runs all four capacity cells.
   Calibrate each capacity cell on that host before reading candidate rates;
   use one server and four disjoint client cores, checked replies, the
   unchanged CPU and rate limits, and a fourth arm that reruns the present
   binary. Keep all three hosts per architecture and use the same compiler
   and atomic receipts. A refused or partial reservation leaves the gate open.
   Download the six `qualification-*` artifacts and use
   `python3 perf/multicore/qualified_run.py report --out ARTIFACTS` for the
   spread and capacity checks; review the paired set and all adoption gates
   separately. These are not extra pilot votes.

#### Timing follow-up by owner

Each item below is **measured after the swap** by the role shown, on x64
and ARM64 against the frozen predecessor and Tokio. The first six rows
cover 26 combinations × two loads × two architectures = 104 displaced
timing cells. Run both closed and paced, retaining all original metrics.
`64` and `16k` are symmetric; upload and download use 1 MiB. The last row
keeps the formerly blocking secondary metrics on the four representatives.
No representative is known to be unmeasurable on larger machines. None
has moved to **measured after the swap, no timing veto**. If a larger
calibration also fails, keep the gate open for explicit review. Preserve
[`costgate`](../perf/costgate.py) instruction/RMW windows for H1, H2, WS,
TLS and wake/spawn, plus [counts](../perf/baseline/limits.csv) for HTTP,
accept and wake syscalls and request, connection and WS allocations/bytes.
These check work, not latency, capacity or the complete Hyper path; they
cannot silently replace a veto.

| Stack | Payload or lifetime | Owner | Timing |
| --- | --- | --- | --- |
| `h1` | 64, 16k, download, fresh | HTTP/1 maintainer | measured after the swap |
| `h1-tls` | 64, 16k, upload, download | HTTPS adapter maintainer | measured after the swap |
| `h2` | 16k, upload, download, fresh | Hyper compatibility maintainer | measured after the swap |
| `h2-tls` | 64, 16k, upload, download, fresh | Hyper compatibility maintainer | measured after the swap |
| `ws` | 64, 16k, upload, download, fresh | WebSocket maintainer | measured after the swap |
| `ws-tls` | 64, 16k, upload, fresh | WebSocket maintainer | measured after the swap |
| `h2/64`, `h1/upload`, `ws-tls/download`, `h1-tls/fresh` | Original 16-lane paced rates and closed CPU/p99, including the two-worker ARM64 placement | Protocol benchmark maintainer | measured after the swap |

The general protocol workflow below is useful for plumbing and diagnosis.
It is not a substitute for the calibrated split placements.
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

Estimate per host: 20 minutes paced, up to about 18 minutes closed/teardown and
up to about 14 minutes for toolchain, builds and setup, about 52 minutes total
(55-minute job timeout; estimate, not measured). The server occupies up to two
physical cores, the client another, with the same placement for all three arms.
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

**D. Many-core evidence.** Paid ARM64 runs may look for an effect, but cannot establish an 8/12-worker or stage verdict. The hosted rehearsal cannot provide that placement, so qualification needs an eligible hosted machine. `spread` exercises 8/12 workers; `set` does not exercise 12. `second` is historical (hard-coded arms) and is not candidate single-arrival evidence. The full overload command needs a 32-core host; the short recovery gate is on free runners.

```sh
gh workflow run multicore.yml --ref "$REF" -f work=spread -f arm_mode=pilot -f commit="$SHA"
gh workflow run multicore.yml --ref "$REF" -f work=set -f machines=x64 -f commit="$SHA"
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

`cargo +stable test --locked -p ritsu-ws --test http a_handed_out_websocket_holds_its_place_until_it_is_dropped`
checks that a socket handed on by its handler keeps its place in
`max_connections`, and of its address, until it is dropped, split or not. The
place [moves with the socket](fair-admission.md#a-limit-for-each-address). HTTP
shutdown and `ServeReport` still cover connection tasks only. The stream of the
new core has no `accept_held` yet. The swap has to add it to its listener: run a
release once, after the accepted stream (wherever it moved) and the `Keep` of
its task are both gone, without an allocation for each connection, and keep this
test passing.

## Public switch counts and coverage

The public shared-core rehearsal at `912316a0` is not on `main`. Its
[step 1 ledger (same text at `1e475e3f`)](https://github.com/mkusaka/ritsu/blob/1e475e3f5984ea52eb65454a56724ad03cf7c575289efed8f6fd9da80b461130/docs/task-core-step1.md)
compares contracts and call sites; a shared scheduler loop does not imply
identical public costs. `spawn_on`, `spawn_preferred` and Hyper `on_worker`
validate the index, then submit like `spawn`; a valid index does not place
the task. An invalid index still rejects (and Hyper counts it). Admission
reserves FIFO seats and returns the original unpolled future on refusal.
The outside cursor now chooses the listing home once, not twice. Explicit
shutdown joins the worker after cleanup; `Drop` need not wait for a thread
outside the runtime. These changes are not shipped contracts.

Full Checks at `3ae9feab` exceeded seven unchanged count limits. Compact
wrappers at `42a83aa0` recovered all five size cells in the ARM64 replica.
The paired syscall attribution used fixed `e27fb6f3` and moving `43cf6c08`;
replica observations are not CI receipts.

| Count | CI observed / limit | Repair or finding |
| --- | ---: | --- |
| Sleep future, bytes | 88 / 80 | 72 after using the deadline in the registered alarm key |
| 1 KiB timeout, bytes | 1,088 / 1,080 | 1,072 with the same timer repair |
| 1 KiB `spawn_wait`, bytes | 1,160 / 1,096 | 1,096 after retaining the room ticket instead of a nested coroutine |
| 1 KiB shield, bytes | 1,168 / 1,104 | 1,104 from the same admission repair |
| Local sleeping task, live bytes | 319.452 / 314 | 303.452 from the 16-byte timer saving |
| Syscalls per HTTP request | 7.200 / 6.8 | First-local-alarm attendance adds a worker futex path; the separate no-ring trial `ea294dd9` lowered 6.692 → 5.352 on the replica, without qualifying delivery |
| Syscalls per 1 ms sleep | 4.102 / 2.7 | Same bell wait/wake pair; `ea294dd9` lowered 4.594 → 2.208, but the no-ring rule has the counterexample above |

`912316a0` also removes the single-stock-part retirement allocation (8,192
allocations over 4,096 refused submissions → zero in the probe). Its Miri
adapter sets nonblocking mode via `fcntl` instead of the unsupported ioctl
shim, and its idle-peer test checks cancellation and one destructor without
requiring a particular worker to drop the future. Public Checks at
`1e475e3f` were still red. The count and native replay gates need receipts on
the final public hash.

The [step 2 deletion ledger](https://github.com/mkusaka/ritsu/blob/1e475e3f5984ea52eb65454a56724ad03cf7c575289efed8f6fd9da80b461130/docs/task-core-step2-deletion.md)
counts 21,532 proposed whole-file lines across 88 files at `42a83aa0`;
mixed-file review envelopes are not deletion credit. Keep the fixed inputs
until live successors cover their obligations or the old contract is
explicitly retired. The branch checks locked seat refunds (assuming seats
return), collects reports and due timers before callbacks (assuming fair
visits and callback return), and projects a single submit-to-join chain
with GenMC. None proves native delivery, the new alarm path, or universal
shutdown. Keep native migrated-callback and sealed-roll shutdown tests,
platform and protocol coverage, the fixed benchmark control and the
contiguous-range rollback check. No deletion or rollback was authorized.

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
| Admission, placement and sizing | `Runtime::{new,builder,with_work_stealing}` and `RuntimeBuilder::{capacity,workers,work_stealing,io_driver,build}`: runtime-wide `workers × capacity` instead of per-worker seats; cap default at 64, reject counts outside `1..=64` and overflow at build. Work can move after first poll, with no same-thread cleanup/order promise; use `spawn_local` for owner-affine work. `Spawner::{spawn_on,spawn_preferred,spawn_on_wait,spawn_preferred_wait}` and `HyperExecutor::on_worker` validate a worker but don't place work in the first rehearsal; retire together only as approved, with ordinary submission as migration. `outstanding_tasks`/`outstanding_on` describe listed work, not where the task runs. Keep `SpawnError::{kind,into_inner}` and the `SpawnErrorKind::{Full,Closed,InvalidWorker}` dispositions until approved otherwise. Preserve retry forwarding after callback panic and rejection before cancellation; the first two trials did not establish that contract. The [first-in, first-out handoff](progress.md#capacity-handoff-during-waker-replacement) passes ports of the ten failed cases, and the [third rehearsal](progress.md#2026-12-31--third-public-core-rehearsal) passed the public failed-waker regression. That is not an exact-candidate pass. At the switch, [immediate submission must report `Full`](task-core-stage2.md#owner-decision-capacity-handoff) when all free seats are reserved for waiters; verify that an unpolled waiter holds only its own seat and that dropping it releases or forwards the seat. This contract does not require renaming `spawn` in the swap; later API changes and public scopes are separate decisions. |
| Driving and I/O | `LocalExecutor::new` uses a lazy caller-owned driver; `LocalExecutor::with_io_driver`/`RuntimeBuilder::io_driver` no longer select one (`IoDriver::{ReactorThread,Worker}` compatibility spellings). Check `LocalExecutor::polls_io`, `Runtime::polling_workers`, `LocalExecutor` type/auto traits, `tick` and `run_until_with_spin_budget`. `Runtime::block_on`, `Spawner::current` and `NoRuntime` must preserve documented caller context, borrowing root and same-runtime worker refusal; do not confuse nested local polls with nested Tokio `block_on`. Cross-owner socket waits transfer a watch, not the existing waiter; timer/source ordering follows observed events, not fixed-owner priority. Explicit `EMFILE` during setup may replace fallback; test retry and partial cleanup. Audit `inline-readiness` feature removal and, even though unstable, removal of `internal::shutdown_idle_reactor`, `internal::shutdown_idle_timer` and signature changes to internal `local_executor`/`LocalPoller`/`LocalQueue`. |
| Handles, shutdown and protocol defaults | `RemoteTask` changes from alias to wrapper; recheck `AbortHandle`, `DetachOnDrop`, `JoinSet` keys, auto traits and result/error propagation. `RemoteTask::compact_abort_handle` and `JoinSet::compact_abort_handle` have no special relay advantage; use `abort_handle` if eventually removed. Keep drop-cancels vs detach, pin identity, panic reporting, and exactly-once result/disposal. `Runtime::{shutdown,shutdown_timeout,shutdown_background,shutdown_graceful}` and `ShutdownTimeout::workers` / `RunningWorker::{index,task_name}` must report actual stuck workers and preserve documented diagnostics (one trial lost names), not a selected index. Document worker-initiated self-exclusion and close-before-cancel without promising preemption. `serve`, `serve_with`, `serve_requests`: preserve shipped limits and independent detached work; do not add a default connection scope or hard age cutoff in the switch. Check HTTP/1.1 retirement and upgrade lifetimes with compat, TLS, WS and HTTP tests. Native HTTP/2's [age-based drain](http2-api.md#limits-that-applications-meet) gates public exposure separately. Unrelated API changes in the comparison log (including rustls identity) must not slip into the swap range. |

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

<a id="candidate-2-dispatch-record"></a>

## Stage 1 attempt 1: no replacement

Attempt 1 tested the shared prototype at `a7e91fa6`, not on `main`. Full
Checks and six plumbing smokes passed, but the stage 1 judge exited 1 and
all seven Deep checks parts had failing jobs. The earlier checkouts
`ddf9a096`, `da52281d` and `c586145a` stopped at Windows toolchain setup,
Herd extraction and Tokio HTTP/2 teardown, respectively; none supplied an
acceptance receipt. No paid screen or stage 2 acceptance run followed.

For this screen, the predeclared rule superseded the generic short-screen
rule above: ten rounds on ten hosts per cell and architecture; at least
8 valid rounds per host and 9 valid hosts per comparison. Take the median
of within-host medians of paired ratios. CPU/reply and depth p99 must be at
most 1.03× each control; depth rate must be at least 0.98× each; single p99
must be at most 1.10× present Ritsu only. Cells without enough data do not
pass. See the raw artifacts: light load [x86-64](https://github.com/mkusaka/ritsu/actions/runs/53153147703)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53153153164), depth
[x86-64](https://github.com/mkusaka/ritsu/actions/runs/53164310313) and
[ARM64](https://github.com/mkusaka/ritsu/actions/runs/53164316585).

Each pair is **prototype / present Ritsu; prototype / Tokio**. All judged rows had 10/10
hosts for both controls except ARM64 depth (1/0 qualifying hosts per cell).
The ARM64 light-load power check estimated 97.2–100% pass rates for equal
arms; it could not estimate depth power.

| Cell | Metric | x86-64: present / Tokio | ARM64: present / Tokio |
| --- | --- | --- | --- |
| `burst-5000` | CPU/reply | 0.945 / 0.993 pass | **1.102 / 1.074 miss** |
| `burst-5000-64` | CPU/reply | 0.984 / 1.003 pass | **1.126 / 1.093 miss** |
| `single-5000` | CPU/reply | 0.958 / 1.011 pass | 0.956 / 1.017 pass |
| `single-5000-64` | CPU/reply | 0.973 / 1.008 pass | 0.963 / 1.014 pass |
| `single-5000` | p99 | 0.999 / 1.051 pass | 0.973 / 1.010 pass |
| `single-5000-64` | p99 | **1.283 / 1.242 miss** | 0.962 / 1.009 pass |
| `closed-83-64` / `closed-166-64` | CPU/reply; p99; rate | 0.918 / 0.995; 0.930 / 0.988; 1.089 / 1.005 pass | 0.959 / —; 1.598 / —; 1.044 / —; **no verdict** |
| `closed-125-64` / `closed-250-64` | CPU/reply; p99; rate | 0.923 / 1.001; 0.938 / 1.002; 1.083 / 0.999 pass | 0.961 / —; 1.609 / —; 1.040 / —; **no verdict** |

### ARM64 depth calibration

At `a7e91fa6`, busiest-client use reached 90% in 97/99 of 100 Tokio rounds
and 70/88 of 100 prototype rounds at 166/250 connections; every two-worker
server round met its CPU floor. The x86-64 single-worker run lost none to
client saturation. For ARM64, `0e77171c` tested only present, its same-binary
repeat and Tokio, with one server worker at 83/125 closed connections and
client threads on two other cores. Both cells qualified 10/10 common rounds
on each of three hosts ([artifacts](https://github.com/mkusaka/ritsu/actions/runs/53176872384)).
`perf/replacement_power.py --depth-controls --revision "$SHA" artifacts`
centered each arm and resampled ten-host screens with assumed build spread:

| Connections | Equal arms pass | Loss detected 90% of the time: CPU / p99 / rate |
| --- | ---: | --- |
| 83 | 96.9% | 3.9% / 4.2% / 2.9% |
| 125 | 82.9% | 3.7% / 4.1% / 2.8% |

This calibrates placement, not the prototype. Keep the same limits and
`@h32` duplicate, positive progress on every connection, <90% busiest-client
use and ≥0.90 server CPUs per worker. A single worker cannot exercise
handoff or qualify the paid 8/12-worker screen. Do not rejudge attempt 1.

### Why the light-load cells missed

Later diagnostics locate the [Xeon wake delay](single-tail.md), reject
[returning bursts to their last worker](task-core-sticky.md), and measure
the [cost of regular help](help-cost.md). They do not rejudge attempt 1.

The [matched counts](https://github.com/mkusaka/ritsu/actions/runs/53178130677)
at `f5b44045` used unchanged `a7e91fa6` product code. ARM64 burst CPU
missed on all ten host medians and 96/100 rounds, despite matched replies
and arrival shape. It cost 1.339 µs/reply more than present; parity with
1.03× requires saving 1.016 µs/reply. ARM64 had fewer total syscalls
(5.440 → 4.305), similar context switches (0.431 → 0.429), 0.541 added
futex calls and 0.396 queue moves per reply. x86-64 had more futex calls
(0.775/reply) and comparable moves without the CPU miss. ARM64 had more
changed poll workers (0.504 vs 0.408/reply) and sampled queue contention
(0.0184 vs 0.0039/reply); neither assigns CPU time to a cause.

At `cc605db1`, the ARM64 cause is still unproved. Handoff, allocation under
the victim lock, cache transfers and the private bell are hypotheses. The
first collector omitted the paced client and qualified no samples. The
[retry at `f31b6baf`](https://github.com/mkusaka/ritsu/actions/runs/53192406584)
reproduced ARM64 burst CPU at 1.076–1.179× present and 1.028–1.073× Tokio
(three hosts, three matched rounds). Separate ARM64 PMU rounds against
present counted 1,346–2,371 more userspace cycles and 701–2,263 more kernel
cycles per reply despite fewer instructions in both; these totals do not
attribute a path and the thread tick split was inconsistent. Two x86-64
Callgrind captures lacked the prototype instruction total. Reusing a steal
buffer and taking one task on a shallow ordinary steal are trials, not
established savings. A descriptor
bell is a proposal, not a result. The echo cells did not arm local timers
(zero `timerfd_settime` calls across 24 traces); the public
[alarm-count regression](#public-switch-counts-and-coverage) is separate.

For x86-64 singles, five of ten host medians missed (all four sampled Xeon
6975P-C hosts and one EPYC 9V45); p50 was within 2% on those five. The count
hosts had almost no moves or extra switches and did not include that Xeon.
The [immediate-wake pilot](https://github.com/mkusaka/ritsu/actions/runs/53182263562)
at `191d0009` moved p99 from 1.929× to 1.012× present on the one host that
reproduced the tail; it did not isolate the cause. Added calls there were
0.0014/reply (predicted ≥0.01). ARM64 burst CPU stayed outside the limit
(1.130× → 1.124× present); calls rose only 0.0037/reply and eventfd writes
were flat (predicted +0.10 each). The first help probes had invalid CPU
placement; the [corrected retry](https://github.com/mkusaka/ritsu/actions/runs/53184685204)
at `5a0120bd` ran all tasks and held p99 to at most 1.997 ms on one CPU,
not a half-CPU or local-alarm result. `24c3defc` restores the immediate
calls and relinks the guards on the experiment branch, not on `main`.

### Local alarm attendance in the next trial

At `5a0120bd`, the production-cadence model enrolled a 1 ms alarm 1 µs
after the lookout entered its slow wait. Immediate ringing met the deadline
with ideal handoff; suppressing the ring missed it by **8.999 ms**, even
with ideal scheduling. Retain immediate attendance unless a published
lookout wait can record and shorten for an earlier deadline. `e07db46b`
serializes that decision with the wait, keeps the existing queue waiter's
rearm, and collects due alarms before callbacks. Models reject the no-ring
and split-wait orders; the production-to-model link is open (`2eb1628d`).
These are model results. The [subsequent base pilot](https://github.com/mkusaka/ritsu/blob/8e048a96/docs/task-core-swap-checks.md#deadline-aware-alarm-attendance-for-the-attempt-2-base) retained held p99 below 3 ms but missed the 2.7 calls/sleep limit on both architectures. The later [one-clock pilot](#one-active-clock-results) also did not qualify.

### One active clock pilot

**Rejected.** The [results](#one-active-clock-results) rule out a permanent
1 ms active period. The criteria below were written before dispatch.
Test the [shared wait](task-core-idle.md#one-active-clock-trial)
against `971ccad2`'s deadline-aware overlay, present and Tokio 1.55.0.
Expect about two calls per 1 ms sleep: A's timed epoll plus L's existing
condition wait, not a timerfd arm and not a handover. Two wakeups may still
cost more CPU than Tokio. The 1 ms active clock can also hurt burst CPU;
sampling an unchanged turn instead of every role gap may lower single p99.
Reject those predictions separately from the limits below. No timing from
strace. No extrapolation from one CPU model.

Run `prototype.yml` with `replacement_pilot=alarm-screen`, `groups=[]`,
`checks=false` on the tested branch. `perf/attempt2_base.py` uses three free
Linux hosts per architecture, two workers, stable 1.101.0, disjoint physical
client and server CPUs. Retain `samples.csv`, environment, placement and raw
logs. Pair medians on each host before reporting architecture medians and
ranges. Missing arms, invalid arrival shapes or unobserved quota throttling
leave a comparison open. Use the same three rotated count and CPU slopes as
above (also 500/3,000 requests for HTTP CPU with the client outside the
server process). HTTP ports only the wait policy to the pinned public
`43cf6c08` rehearsal, not an integrated replacement. Keep the registration
arm for sleep and HTTP counts. Report late resumes separately.

- ≤2.7 calls/sleep, CPU/sleep ≤ Tokio, ≤6.8 calls/HTTP request. No increase
  versus deadline-aware for HTTP CPU, echo calls or CPU, both single p99s,
  burst CPU or idle activations. Report repeat spread, not a new tolerance.
- Five rotated untraced 10 s rounds, 500 ms warmup: `single-5000` and
  `burst-5000` with 1,000 and 64 connections. Three count samples for the
  moving pair. After 500 ms settling, measure two idle seconds empty and
  with 64 sockets and far timers. Linux scheduling activations/s include
  preemption; they are a wake proxy, not kernel wake tracepoints.
- Every held p99 ≤3 ms, zero lost: the existing 200 short tasks and separate
  200 socket and 200 timer foreign wakes during 50 ms blocks, one other
  worker computing in 100 µs turns. Repeat on one CPU and at half quota.
  Use the existing subtraction of throttled time. New rows timestamp the
  waker, not task completion, from immediately before loopback connect or
  from the requested 1 ms expiry. A missing wake while held fails the probe.

### One active clock results

**Keep deadline-aware attendance as the comparison, not this policy.** The
trial removes a timer arm and most handoffs, but still runs two clocks.
Every host missed 6.8 calls/HTTP request. Echo CPU rose in all four paired
medians on both architectures. Faster sleep counts alone do not pay for
waking the lookout through sustained I/O.

[Free pilot, attempt 3](https://github.com/mkusaka/ritsu/actions/runs/53218698485/attempts/3),
`7778ee4b9827532efa3f27c70668db97d3d02a0d1b4d9479fd62cdd9fc2fa5b2`.
All six `alarm-screen-*/environment.txt` files match the commit and stable
1.101.0; all placements are physically disjoint. The last set contains one
Xeon 6975P-C, two EPYC 9V45, two Neoverse V3 and one N2. Below, x64 / arm64,
median of three host medians. Ratios use the **same host** first; brackets
are the range across hosts, not confidence intervals. `before` is the
`971ccad2` overlay, **not** the `f5245e3f` starting tree. HTTP is the
`43cf6c08` rehearsal only. No rejected sample is counted as zero.

| Per operation | Present | Tokio | Registration | Before | Trial | Trial / before (sleep CPU: / Tokio) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Sleep calls | 2.104 / 2.100 | 3.028 / 3.032 | 4.108 / 4.104 | 5.418 / 5.966 | 2.054 / 2.058 | 0.379 [0.373–0.493] / 0.344 [0.340–0.369] |
| Sleep CPU, µs | 7.06 / 2.90 | 7.93 / 3.28 | — | 12.65 / 5.68 | 11.58 / 4.66 | 1.539 [0.470–1.655] / 1.315 [1.302–1.421] |
| HTTP calls | 6.214 / 6.214 | — | 7.140 / 7.208 | 5.232 / 5.230 | 7.442 / 7.118 | 1.422 [1.399–2.200] / 1.363 [1.361–1.843] |
| HTTP CPU, µs | 17.71 / 11.95 | — | — | 17.64 / 11.97 | 31.11 / 17.57 | 1.763 [0.973–1.859] / 1.453 [1.204–1.523] |

In `samples.csv`, divide `strace-residual` and `cpu` by `replies` (500 and
2,500 respectively); convert ns to µs. The largest within-host ranges for
the trial were 0.444 / 0.112 calls and 1.56 / 0.71 µs per sleep, 1.048 /
0.206 calls and 13.62 / 3.93 µs per HTTP request. Worst observed sleep
lateness was 397 / 924 µs, versus 689 / 583 before, 294 / 132 present and
1,361 / 1,936 Tokio. These maxima are not bounds.

The trial spent about one `epoll_pwait2` and 1.054 / 1.056 futex calls per
sleep, no steady timerfd arm. Present spent one arm and about 1.1 waits;
Tokio one write and about two waits. HTTP futex calls rose from 0.240 /
0.236 to 2.442 / 2.120 without timer arms. Aggregate traces do not name the
lock or distinguish every wake from a timeout.

| Paced echo connections | Trial calls, CPU µs, p99 µs (x64; arm64) | Paired calls ratio | Paired CPU ratio | Paired p99 ratio [range] |
| --- | --- | --- | --- | --- |
| Single 1,000 | 5.396, 12.74, 36.2; 5.409, 7.33, 25.8 | 1.033 / 1.035 | 1.127 / 1.050 | 1.224 [1.026–1.336] / 0.989 [0.985–1.040] |
| Single 64 | 5.203, 10.65, 30.0; 5.206, 6.86, 21.7 | 1.030 / 1.031 | 1.096 / 1.050 | 0.834 [0.221–1.339] / 0.987 [0.981–1.019] |
| Burst 1,000 | 4.619, 11.46, 41.1; 4.773, 8.22, 28.4 | 1.036 / 1.045 | 1.067 / 1.044 | 1.058 [0.958–1.297] / 0.994 [0.851–1.000] |
| Burst 64 | 4.451, 10.95, 37.8; 4.589, 7.47, 25.5 | 1.042 / 1.036 | 1.067 / 1.037 | 1.178 [0.976–1.239] / 0.982 [0.963–1.004] |

Use `strace` syscalls/replies, `timing` CPU and p99 as recorded. Largest
within-host spans across the four cells were 0.103 / 0.018 calls, 2.87 /
1.97 µs CPU and 99.7 / 5.6 µs p99. At 64 single connections all three
runtimes used about one send per reply. The trial used two receives and two
epoll calls, present three and two (6.040 / 6.040 total), Tokio two and
one (4.047 / 4.047). Trial worker calls fell to 0.00102 / 0.00010 per reply,
but lookout returns rose from 0.020 to 0.189 / 0.190, consistent with the
extra futex calls. Once idle, both empty and loaded trials recorded zero
scheduling activations and zero CPU in two seconds on all six hosts. Loaded
`before` medians were 99.0 / 99.5 activations/s. This is not a wake trace.

| Held p99, µs, trial | One CPU | Half quota | Worst host, either limit |
| --- | ---: | ---: | ---: |
| Task | 1,999 / 1,986 | 1,953 / 1,963 | 2,004 / 1,999 |
| Socket | 82 / 85 | 85 / 63 | 1,128 / 92 |
| Timer | 56 / 53 | 48 / 52 | 66 / 54 |

Zero lost in 7,200 trial probes. Every half-quota sample recorded 9.94–9.99 s
throttled. Task help under quota still slowed (paired 1.194 / 1.350).

**The workflow failed; the moving pair is complete in the last set.** On
[attempt 1](https://github.com/mkusaka/ritsu/actions/runs/53218698485/attempts/1)
x64 hosts 1 and 3 had short 49,999/50,000 counts (including trial singles)
or late clients. Original trial sleep calls were 2.070 / 2.058, paired sleep
CPU/Tokio 1.489 / 1.315 and HTTP calls 7.552 / 7.118. Only failed jobs were
retried. [Attempt 2](https://github.com/mkusaka/ritsu/actions/runs/53218698485/attempts/2)
missed one present single count (49,977). Both new Xeons improved single-64
p99 from 136–153 to 30–33 µs, unlike the original EPYCs. On the final retry,
x64 host 3 lost one timing round each for present and Tokio in both bursts
(client p99 112–146 µs); those control comparisons remain open. No pooling
across attempts, relaxed limit or claim of a stable tail improvement.

The [separate help-cost sweep](help-cost.md) varies only the regular
observation periods of the base. Its results do not qualify stage 1.

### Stage 2 rehearsal passes nothing

`aa19860e` planned fault finding against failed attempt 1. Its preflight
checked shell syntax and enumerated 220 planned timed jobs (88 at rehearsal
widths); it ran no timed rehearsal at that revision. The 60-second smoke at
`a7e91fa6` finished 303 rounds, not the required final-revision 9,000-second
soak. Keep all rehearsal results out of the adoption ledger. Run the real
stage 2 only after stage 1 qualifies, with unchanged limits and production
sample sizes on the final hash.
