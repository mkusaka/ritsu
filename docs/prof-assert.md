# Profiling and profile assertions

## Criteria before collecting data

A diagnostic must preserve the optimized build, label its event and unit, keep
its raw viewer capture, and distinguish thread identities. It must refuse to
rank a capture with no samples or with more than 5% unresolved or visibly
broken stacks (the union, not two independent allowances); reported losses
also invalidate the ranking. This is a quality policy, not a claim that the
remaining frames are correct. Report missing kernel and scheduler coverage as
unavailable, not zero.

For a qualification screen, pair three independently started Linux host jobs
using the same executable artifact and record its digest. On each host use
three independently launched duplicate pairs and three pairs at each planted
dose (1%, 2%, 5%, 10% additional loop iterations), alternating pair order.
Keep event and settings fixed; keep cycle and CPU-clock results separate. A
pair needs at least 1,000 user samples in each arm after the quality gate.
Use the largest absolute same-binary difference in self share on any host as
the spread, in percentage points; require the planted leaf to exceed it in
all pairs, in the predicted direction. Report the smallest tested dose that
qualifies, or no verdict. If a host has no valid pairs the screen is
inconclusive; missing PMU access cannot qualify a user-cycle assertion.
These are diagnostic thresholds, not a CI false-positive estimate. Do not
promote a hard sampled-share gate from three hosts alone. Compare separately
with executed instruction counts and syscall counts on the same fixture.

The regression corpus must catch all of these planted cases: >5% of user
cycles in one named leaf, a futex below `wake`, >1 switch per completed
operation, a >2 percentage-point differential, and bad/lost stacks. It must
produce zero false alarms on the paired look-alikes (including a kernel-only
leaf, a futex on a sibling stack and differences at the spread boundary).
Unsupported events, incomplete stacks for a negative stack claim, and
unmatched selectors must never pass. In the native screen the target is zero
false alarms in all nine duplicate pairs with each host held out of its
spread estimate, and detection of the 10% dose. Nine pairs do not establish
a population false-positive rate. Ordinary use must
name the event/thread or rule, observed count or share, limit and remedy on
failure. Target: under 120 s for a cold named `spawn` build and 10 s extra for
capture/report of a 2 s workload on an unloaded free runner; exclude tool
installation. Screen official stable Rust on Linux x86-64 and ARM64 and
macOS ARM64 and x86-64, using standard hosted runners for the CI screen.
A failed or unmeasured cell stays unknown.

## Capture and compare

Use Python 3.11+, stable Cargo, and native profiling permissions. `--out`
requires a new directory. Everything after `--` goes to the workload.

```sh
python3 scripts/prof-assert.py workload --out target/profile-spawn spawn -- 200000
python3 scripts/prof-assert.py cargo --out target/profile-app --bin my-app -- --my-flag
python3 scripts/prof-assert.py run --out target/profile-sched --scheduler ./app -- --my-flag
python3 scripts/prof-assert.py report target/profile-spawn
```

- `workload` builds the [existing cost workload](../perf/connmem/src/bin/cost_work.rs)
  in release with full debug information and no stripping. Other names are
  `wake`, `channel`, `timer`, `echo`, `h1`, `h2`, and `ws`. `cargo` can select
  a manifest, package and features, and optionally use `--locked`. `run`
  does not rebuild: keep the matching binary, debug files and kernel symbols.
- Linux uses `perf` (override its executable with `PROF_PERF`). It records
  DWARF stacks and weights by sample period. `--event cycles` requests
  hardware cycles first. Before launching the workload, the collector tries
  the requested event with both modes then as user-only; if cycles are
  unavailable it tries CPU-clock alone and records **nanoseconds, not cycles**.
  It checks `perf evlist` before accepting each probe: some perf versions
  return success after substituting `task-clock` for `cycles`. That is not
  a cycle sample or a CPU-clock event. It retains failed probe messages in
  `perf-probes.txt`. Without a matching open event there is no result. Linux self shares use physical symbols, not
  compiler inline frames (which remain available in the native viewer).
  `--call-graph dwarf-wide` doubles the default 16 KiB dump; `fp` builds the
  chosen Cargo binary and its source-built dependencies with frame pointers
  but does not rebuild the shipped standard library. `run` never rebuilds.
  `lbr` is a hardware-dependent trial, not equivalent to DWARF kernel coverage.
  With `--scheduler`, it probes BPF off-CPU and the wake tracepoint
  before launching the workload once. BPF measures recorded blocked time;
  wake events are initiations **by** captured threads, not all wakeups **of**
  them. Neither is a substitute for exact switches. The viewer input is
  `perf.data` (`perf report -i FILE`).
- macOS uses Samply 0.13.1 on `PATH` for the ordinary CPU-time capture if
  available, otherwise Xcode Time Profiler. Open `profile.json.gz` with
  `samply load` and keep the adjacent symbols sidecar. The time weight is
  an observed thread CPU delta attributed to the current stack, not cycles.
  `--event cycles` selects Xcode CPU Profiler; `--scheduler` adds Thread
  State Trace in the same launch. This is **slow mode**: it took 26.00 s
  on hosted Intel and 41.76 s on hosted ARM64 for the fixture. Leave it off
  for routine CPU diagnosis. Open `.trace` in Instruments. Off-CPU
  means blocked/runnable/preempted intervals; wakes are observed Runnable
  transitions, not wake calls. Stock Instruments exports and Samply on Mac
  provide no reliable privilege split: these reports say `unclassified`,
  never `user`. Use the same decoder and event for both sides of a comparison.
  `rustfilt` on `PATH` can demangle names when the native export does not.
- Keep native captures private unless inspected: they can contain binary
  paths, command arguments, and, for Instruments scheduler tables, activity
  of unrelated threads. The summary filters Instruments rows to the launched
  PID. Sampling and unwinding can perturb the workload. Visible bad stacks
  count toward both a sample and a weight limit; a plausible but silently
  truncated stack may escape detection. `loss reported 0` does not certify
  absence of lost data. A working collector may still return 2 for quality.

Record both revisions on the same host with the same workload and sampling
settings, in separate output/build directories. Record distinct duplicate
launches of the unmodified binary, and retain every pair (repeat `--control`
for each pair). `diff` compares **self** share, not elapsed cost; an unchanged
function can lose share when other work grows. It omits differences inside
control spread plus unattributed weight. Use `--mode kernel` for Linux kernel
leaves or `--mode unclassified` for macOS (the default on macOS).

```sh
python3 scripts/prof-assert.py diff target/base target/head \
  --control target/same-a target/same-b
```

## Rules and levels

`check` reads a JSON array of named rules. A `symbol` or `parent` is a
case-sensitive full-name shell glob. Match a module with e.g. `my_app::wake::*`.
Here are examples from the corpus (not Ritsu baselines):

```json
[
  {"name":"wake-cpu","kind":"share","symbol":"my_app::wake::*","max":5},
  {"name":"wake-futex","kind":"below","parent":"my_app::wake","symbol":"*futex*"},
  {"name":"switches","kind":"count","metric":"context-switches","max":1}
]
```

```sh
python3 scripts/prof-assert.py check target/head --rules rules.json \
  --control target/same-a target/same-b --counts counts.json
```

`count` imports a receipt, for example
`{"operations":100,"counts":{"context-switches":101},"source":"perf stat -e context-switches"}`.
Use the verified number of completed operations and exact counters from the
same measurement window; setup counts unless the measuring tool excludes it.
This does not replace existing instruction, syscall or allocation collectors.

`share` needs 1,000 classified user-cycle samples, a ranked-quality profile,
and duplicate controls. The displayed spread is the largest possible
within-host difference across supplied pairs after accounting for unknown
weights. Set `margin` in **percentage points** only after measuring it on
this workload. If the spread exceeds the margin, or the measured range
expanded by that margin straddles the limit, the assertion is inconclusive.
Do not use a different workload's spread or treat CPU time as cycles.
`below` checks strict ancestry in observed stacks. A negative result needs
complete samples, observed kernel coverage, and a sampled parent. It does
not prove the child never runs. A missing named leaf or parent is `not found`.

| Level | Pass | Over | Inconclusive / not found |
| --- | --- | --- | --- |
| `allow` | Report | Suppress | Always report, exit 0 |
| `warn` (sampled default) | Report | Warn, exit 0 | Warn, exit 0 |
| `deny` (exact count default) | Report | Fail, exit 1 | Fail, exit 1 unless `--unknown report` |

Set `"level"` on a rule, `PROF_ASSERT_LEVEL=warn,switches=deny` in the
environment, or `--level warn --level switches=deny` on the command. Command
line overrides environment, which overrides the rules file. Within either
override source, a named level beats the global level. Warnings identify the
rule, observation, limit, spread or why it is unavailable, and the exact
check command; GitHub Actions also receives annotations. For example:

```text
over [warn] switches: 1.01/op (101/100); limit 1/op; spread n/a; perf stat -e context-switches; rerun: python3 scripts/prof-assert.py check target/head --rules rules.json --counts counts.json --level switches=warn
```

## Evidence and tuning

These are tests and diagnostic observations, not proofs. The [corpus](../scripts/test-prof-assert.py)
runs without a profiler in Checks. The [native workflow](../.github/workflows/prof-assert.yml)
compiles a stable x86-64 fixture once, hashes it, and runs it on three free
Linux runners. Read the `readout` summary and the three host artifacts;
permission or quality failures are recorded as inconclusive. The dedicated
Linux runners try file capabilities on a private copy of `perf` rather than
changing system-wide permissions or running the workload as root. The first
run tried Linux ARM64 and both hosted Mac architectures. The follow-up
retries hosted ARM64. The [Ubicloud pilot](https://github.com/mkusaka/ritsu/actions/runs/53274100993)
uses the existing ARM64 pilot input; the current branch's runner guard
refuses adding that runner to the profiler's push workflow. The pilot is
not a third qualifying host. The study compares `cycles` or `cpu-clock` only with itself;
if they differ across hosts there is no pooled verdict.

| Reference trial | What it gave | Gap against the bar |
| --- | --- | --- |
| [Gungraun 0.20.2](https://crates.io/crates/gungraun/0.20.2), tried first | The [reproducible Linux harness](../perf/prof-assert/gungraun.sh) exited 0 and emitted two companion `perf record` files; the macOS probe exited 2 because the release has no macOS runner. | It is a benchmark harness, not the Mac or validated-stack path. Keep its count/regression machinery as a reference, not a runtime dependency. |
| [Samply 0.13.1](https://crates.io/crates/samply/0.13.1) | `samply record --save-only --cswitch-markers --unstable-presymbolicate` on a two-thread Rust probe: exit 0, 2,869 sample records, two threads, native viewer and symbols sidecar, 3.11 s wall; target panic propagated as 101. | Zero switch markers in that Mac capture, no privilege split or validity/assertion decision. Reuse its fast capture and symbols, not the inferred scheduler fields. |
| Xcode 26.3 Time Profiler, CPU Profiler and System Trace | All three native launches and exports exited 0; the CPU table has cycle weights; Thread State Trace reports two thread IDs in the combined capture. | Stock CPU and time rows have `needs-kernel-callstack=0`. Standalone System Trace missed one probe thread. Adding an instrument named `System Trace` failed (56). Neither absence nor time weight is a user-cycle result. |
| Linux `perf`, Callgrind, `strace` | In the [first native run](https://github.com/mkusaka/ritsu/actions/runs/53268546620), x86-64 host 1 collected CPU-clock and counts; the PMU did not support cycles. The existing [function cost map](cost-map.md) keeps counts separate. | ARM64 did not open the event; its stderr was not surfaced. In-process pprof and flamegraph rendering, and timing and allocation harnesses, were not qualified. |

| Round | Cases / observation | Disposition |
| --- | --- | --- |
| False alarms | Weighted 3% user leaf passes even with a hot kernel namesake and an inclusive caller; sibling futex and equal-spread delta do not alarm (0/3 explicit look-alikes). | Separate modes, self costs and uncertainty; do not round before comparing. |
| Missed faults | Corpus caught 7% vs 5%, sampled futex below wake, 101 switches/100 ops, 3.10 pp vs 2.00 pp, and bad/lost stacks. The first Linux text fixture failed on a `(deleted)` DSO; the repaired decoder passes it. Mac System Trace alone: 781 samples in one thread; Time Profiler plus Thread State Trace: 1,825 in two threads, 1 bad (0.05%). | Keep the combined capture and fail closed for loss, bad stacks, or an unfamiliar export. The policy corpus is not a Linux acquisition test. |
| Time | Same small release probe, loaded M1 Max: Xcode Time Profiler 15.04 s, System Trace 27.17 s, combined one-table export 28.31 s. Samply plus validation 2.09 s, 1,872 CPU-bearing samples, two threads and no detected bad stacks. | The fast CPU-only arm met the short capture target on this probe. Xcode scheduler capture did not; keep it explicit and do not claim the unloaded/cold workspace target. |

The fixture adds 1%, 2%, 5% or 10% of the base loop iterations to one leaf
without adding a syscall. This is extra executed CPU work, not necessarily
wall slowdown: the background and planted leaves run on separate threads.
The [checked instruction limits](../perf/baseline/limits.csv) guard four
existing operation cells, not this probe. Instructions can detect extra
work even with absent PMU access; syscall counts can detect extra calls, not
arithmetic that makes none. On x86-64 host 1 in the first run, Callgrind recorded 8,092,577
instructions at baseline and 8,162,579 at the 1% dose; `strace` counted 89
calls in each arm. Gungraun emitted two companion profiles and counted two
switches in each case. The named spawn capture refused to rank 700/3,368
bad samples (20.78%). The fixture had clean stacks, but inline expansion
made Rust core helpers the leaves rather than the planted function. A
post-hoc one-host inclusive read found a 0.033 pp duplicate spread and
all three 1% pairs above it (+0.808 to +0.891 pp); that is neither the
registered self-share measurement nor a user-cycle threshold.

The first three-host workflow finished without a verdict: host 3 had
444–488 user samples in each arm, below 1,000, and none of the three hosts
reported the planted symbol as a self leaf. Fix the next run at 1.8 billion
loops rather than lowering the gate. Before that run, require the physical
planted leaf in both arms, and compare 16 KiB DWARF, 32 KiB DWARF, LBR, and frame
pointers against the same 200,000-spawn operation count. Record capture
plus decode time and sample loss separately from Cargo build time. Probe
cycles and CPU-clock independently on ARM64, record the kernel, perf build,
paranoid level and caps, and treat the Ubicloud port as a pilot. Do not
infer a PMU or permissions cause from a generic exit code.

### Follow-up results

[Run 53278968750](https://github.com/mkusaka/ritsu/actions/runs/53278968750)
ran all four methods on the same x86-64 host and 200,000 spawns. The times
include capture and decode, excluding Cargo; they do not estimate incremental
profiler overhead relative to an untraced run.

| Method | Bad samples | Capture and decode | Result |
| --- | ---: | ---: | --- |
| DWARF 16 KiB | 794/3,353 (23.68%) | 8.55 s | Refused |
| DWARF 32 KiB | 750/3,328 (22.54%) | 8.57 s | Refused |
| LBR | No samples | — | CPU-clock does not support branch-stack sampling on this host |
| Frame pointers with shipped std | 3,251/3,251 (100%) | 8.12 s | Refused; no rebuilt-std claim |

No method passed 5%, so keep the default and do not add a Ritsu warn rule.
Hosted ARM64 used perf 7.0.14, paranoid 4 and a private copy with
`cap_perfmon` and `cap_syslog`. `perf stat` counted cycles and CPU-clock;
cycle sampling opened but refused 1,388/1,398 bad samples (99.28%).
`perf record` rejected the software CPU-clock event at both privilege
scopes, reporting no sampling/overflow interrupts. This is not evidence
of a wholly missing PMU or blanket permission denial. A perf version vs
kernel/guest interaction was not isolated. The Ubicloud pilot completed
5/5 timing pairs but did not try event acquisition.

Two x86-64 runners silently substituted `task-clock` for `cycles`; the
original decoder correctly refused the mismatch, and the probe now checks
for it before launching the workload. The third host's physical-symbol
cycle baseline had 89.49% bad samples. No three-host spread, smallest
caught dose, or deny margin is qualified. Keep sampled findings advisory.
