# What CI runs

Most required checks are suites of [scripts/check.sh](../scripts/check.sh), so
`bash scripts/check.sh NAME` repeats them. The Checks workflow decides which
suites a commit can affect and groups them by setup and duration.

| Job | What it does |
| --- | --- |
| `first` | [Decides](../scripts/ci-select.py) which checks to start |
| `quick` | Selection tests, proof coverage, the decision log and local Markdown links, [source defect lints](defect-lints.md), the [profile-rule](prof-assert.md#evidence-and-tuning) and [compiler-artifact](ir-debug.md) corpora, unused dependencies, copied functions, and advisories if a manifest changed |
| One job for several suites | [Runs](../scripts/ci-run.py) them all, even if one fails, and reports each by name |
| `windows` | Clippy and tests on Windows, plus a build check for all `ritsu-compat` features |
| `api` | [Informational public API comparison](#public-api) and unmeasured operation inventory, outside the suite queue and pass cache |
| `Deterministic operation costs` | [Fixed-window costs](zero-cost-checks.md#fixed-window-operation-costs) on standard Linux x86-64 and ARM64 runners, capped at four minutes per job |
| `Mini-Redis (native)` / `Mini-Redis (compat)` | Independent Linux checks of the [standalone port](../examples/mini-redis/README.md), outside the suite queue and pass cache |
| `One server (curl)` | Runs the [unstable server trial](one-server.md) with an HTTP/2-capable curl, then the demo service tests on that build |
| `Rust 1.95 (locked libraries)` | Checks the six user libraries on Linux at [the 1.95 floor](rust-version.md) with representative stable features and [the core-only HTTP wire code](no-alloc-protocol.md) on `thumbv7em-none-eabi`, within a five-minute job budget. It does not check fresh registry resolution. |

A page in docs normally selects only `quick` among the suites. Mini-Redis,
One server, deterministic costs and Rust 1.95 run independently. The stable suite runs the
[archive rehearsal](package-delivery.md#what-the-archive-test-establishes).
Suite jobs wait for selection, not for `quick` to pass. The grouped suites live in
[suites.yml](../.github/workflows/suites.yml), which only the Checks workflow
calls.

Pull request workflows from outside contributors wait for approval on every
run. Before approving, review changes under `.github/workflows/` first,
including runner selection, permissions and the scripts the jobs execute.

## Public API

`first` selects `api` for changes to the six user crates, their local
library dependencies, workspace manifest or lock, comparison script or Checks
workflow. Compare the PR merge against its base SHA or a push against the
previous main SHA. If that SHA is outside the shallow checkout, run rather
than skip. Daily and manual runs always compare, against the first parent on
main or `origin/main` on a branch. The separate read-only job records both
SHAs, [breaks and rustls changes](one-zero.md#api-comparison) or errors in
the step summary. The stable rustdoc inventory also lists functions and
methods without recorded operation costs. Neither a finding nor a failed
job blocks Checks.

With Python 3.11+, Rust 1.101.0 and `cargo-semver-checks` 0.52.0 on PATH,
run `RUSTUP_TOOLCHAIN=1.101.0 python3 scripts/api-diff.py origin/main`.
A nonzero exit means review the output. On macOS ARM64 at `2b1af081`
against `af01a1c0`, a fresh `CARGO_TARGET_DIR` took 83.6 s (85.6 s including
download, verification and extraction of the Linux binary); a warm repeat
took 35.4 s. Rust and registry caches were available and the comparison ran
with a native build of the same tool. These are local observations, not
hosted timings. Check the first cold Linux run including setup; move to daily
only if it takes over five minutes.

## The scarce resource

This repository shares an account pool of 20 concurrent GitHub-hosted jobs.
Configured Ubicloud and Instabox jobs do not use those slots. Audit runs and
fork pull requests stay on GitHub-hosted runners. A manual dispatch can also
set `hosted=true` without changing the repository variables. A slow mirror or a queued
tracing job must not delay the start of stress and duplex tests.

- Groups that share builds or proof answers fill a job up to 4.5 minutes of
  estimated work for affected Checks or seven for full. A group can exceed
  the target. These are packing estimates, not timeouts. Inside parallel
  groups start the longest suite first, assigning the next to the first free
  worker. Full Checks put fresh I/O controls on a separate runner: there
  are no shared answers to reuse, and liveness can start immediately on the
  proof runner. Affected Checks keep the shared cache. The dedicated job has
  its own cache key so the two saves cannot race.
- Full Checks give each demo server a separate job. Both Miri models of the
  prototype run concurrently. Each runs `room_check` separately from the
  other targets, with its own Cargo directory. All four processes must
  pass. They have a runner of their own: beside the other Miri suites they took
  766 of their 900 s, and more shutdown tests [passed that limit](https://github.com/mkusaka/ritsu/actions/runs/52664622884). Stress keeps the debug pair together and builds release separately.
- The first job starts at once for every push. The suites of one push run at a
  time, and only the newest push waits for them. GitHub ends the ones in between
  before they take a slot. The newest one covers them. It decides again when its
  turn comes, and runs everything that has not passed until then.
- **A turn is never cut short.** However many pushes arrive, the suites that run
  end, and then the newest push has its turn. So every push has a complete result
  after at most two turns, its own or that of a newer push which covers it.
- A job that gets its slot late tests the newest commit of main then. The
  summary names the commit. If CI itself changed in between, it keeps its own.
- [macOS](../.github/workflows/macos.yml) is a workflow of its own, and nothing
  waits for it. It starts for files with code for macOS and once a day. The
  summary of every push says if macOS has not passed with these files.
  **Green Checks say nothing about macOS.**
- On a push the two demo servers share one machine. They then take about half as
  many uploads and downloads. Messages, restarts and all assertions stay the
  same, and the daily run gives each server a machine for itself.
- Before suites took turns separately, the first job waited 215 minutes for
  the run before and 44 for a runner (2026-12-27 20:35 to 2026-12-28 16:43 UTC).
  [The next sample](#time-to-a-result) shows more time waiting for runners.
- `SHORT_RUNNER` is Ubicloud Ubuntu 24.04 x64 (2 vCPUs) for selection,
  planning, reports, quick checks and small Linux suites. `LONG_RUNNER` is
  `instabox-large` for longer suites and x64 benchmark builds. Both fall back
  to `ubuntu-24.04` (workflow lint falls back to `ubuntu-latest`). `ARM_RUNNER`
  is Ubicloud Ubuntu 24.04 ARM64 (4 vCPUs) for builds, instruction counts and
  plumbing smoke, with `ubuntu-24.04-arm` as fallback. No new repository secrets
  or token permissions are needed.
- Qualifying Linux comparisons use the GitHub-hosted runners on both architectures.
  Ubicloud ARM64 runs are exploratory; do not combine them with qualification
  data. Report and judge jobs still wait for their
  own inputs, but no longer compete for a hosted slot when those inputs arrive.
- In [prototype.yml](../.github/workflows/prototype.yml), five variants and
  Miri run separately on `LONG_RUNNER` beside the mixed `counts` job on GitHub's
  `ubuntu-24.04`. That job includes timed counters and bpftrace. All must pass
  before using the timings. The four busy
  variants each repeat both programs 300 times, including the blocking
  waker every tenth round. The wake-slot job runs both counter builds.
  In [run 52554814218](https://github.com/mkusaka/ritsu/actions/runs/52554814218),
  bpftrace stopped before it counted on the long runner. Keep bpftrace and
  perf on GitHub's kernel.
- In Checks, `counts` installs strace and Valgrind without recommended
  packages, refreshing the image's package lists only on failure. Other
  Linux matrix jobs in audit mode install only strace. The pinned compiler,
  allocation accounting and Callgrind workloads do not change with the
  runner; confirm the syscall limits too, since kernel behavior and scheduling
  can change those counts.
- The [cost-map workflow](../.github/workflows/cost-map.yml) accepts `lineage` (space-separated hexadecimal commits, or `REV+FIX` for a recorded WebSocket borrow-scope overlay) to archive echo/notify receipts, linked assembly, and IR source ranges on one pinned x86-64 runner without updating limits.
- Measurements run beside each other with their existing matrix limits (three
  for most comparisons, six for the protocol screens). Their arms alternate on
  one host. Strict native endurance and recovery keep the GitHub-hosted kernel;
  recovery records worst-case time. Explicit free fuzzing keeps its hosted
  runner budget.
- Only [multicore.yml](../.github/workflows/multicore.yml) may use the largest
  runners of Ubicloud, for [measurements with many workers](multicore.md). It
  starts only by hand, one run at a time, with at most 60 minutes for a job and
  no secrets. A quick check fails if another workflow names these runners.

## ARM64 timing pilots

Workflows with Linux ARM64 timing accept `arm_mode=pilot`; the default is
`qualifying` on GitHub-hosted runners. Stage 1, stage 2 and adoption cannot use
pilot results. A judge requires the recorded Actions runner environment
(`github-hosted`) beside every sample set it considers, independent of dispatch
inputs. Pilot summaries report machine minutes and link to raw artifacts, not
qualifying verdicts. x64-only, Windows and macOS workflows do not switch OS or
architecture. Many-core ARM64 work requires a pilot because the ordinary hosted
rehearsal has too few CPUs for the 8/12-worker placement.

The ordinary ARM64 pilot uses `ubicloud-standard-4-arm-ubuntu-2404`. A
2-vCPU machine cannot run the fixed screens' server CPU, spare CPU and two
separate peer CPUs, or the baseline's two-plus-two placement. The
[Ubicloud published standard pricing](https://www.ubicloud.com/use-cases/github-actions)
comparison lists $0.0012/min for 2 vCPUs and $0.0025/min for 4 vCPUs
(checked 2027-01-02; excluding credits). Three 60-minute timing hosts would
cost at most $0.45 at the displayed 4-vCPU rate, before a build or judge.
Every pilot dispatch has at most five jobs, each capped at 60 minutes or less.
The screen build is ARM64-only in pilot mode. Prototype measures the first
requested group or the selected protocol work, not both, and does not repeat
its qualification checks. Existing larger many-core pilot rates are separate.

Calibrate the pilot runner with `gh workflow run dissect.yml -f group=arm-host
-f arm_mode=pilot` (pass both flags in one command). It records topology,
clock source, actual hardware `perf` counters, syscall bpftrace and five paired
same-binary repeats for burst and single echo. The [hosted ARM64 depth control](task-core-swap-checks.md#arm64-depth-calibration)
used three hosts and ten valid pairs per cell for closed connections, not this
short burst/single fixture. Neither that comparison nor one pilot host estimates
between-host spread for this fixture. No timing threshold changes with the pilot.

The [first pilot](https://github.com/mkusaka/ritsu/actions/runs/53271335339)
used a Neoverse-N1 VM (4 cores, 1 thread per core, `arch_sys_counter`), with
server CPUs 0–1 and client CPUs 2–3. It used 3.12 machine minutes by Actions
job timestamps (2.93 between the workflow's recorder steps). Five of five
same-binary pairs were valid. B/A min / median / max was 0.672 / 0.934 / 1.344
for burst-last p99, 0.950 / 1.101 / 2.007 for single p99, and 0.952 / 1.033 /
1.336 for single CPU/reply. This much spread on identical inputs is not a
candidate effect. The first tool probe missed the installed `perf` symlink
and counted a zero-event bpftrace output as success; neither claim counts.
The probe now requires numeric hardware counts and a nonzero traced event
from the intended child.

The corrected runs used the same revision and placement, and both recorded
nonzero cycles and instructions and one syscall from the traced child.
Both VMs reported four cores, one thread per core, and `arch_sys_counter`.
Machine minutes are measured between recorder steps; five of five pairs
were valid on each host. Entries are B/A min / median / max.

| Runner | CPU | Minutes | Burst-last p99 | Single p99 | Single CPU/reply |
| --- | --- | ---: | --- | --- | --- |
| [Ubicloud ARM64 pilot](https://github.com/mkusaka/ritsu/actions/runs/53275345630) | Neoverse-N1 | 3.07 | 0.686 / 0.981 / 1.146 | 0.135 / 1.117 / 1.282 | 0.755 / 0.969 / 1.158 |
| [GitHub-hosted ARM64 control](https://github.com/mkusaka/ritsu/actions/runs/53275349173) | Neoverse-N2 | 2.89 | 0.946 / 1.038 / 1.109 | 0.928 / 1.007 / 1.194 | 0.958 / 0.994 / 1.071 |

The N1 repeat was more variable in each of these cells. This is one VM per
provider, not a provider-wide variance estimate or evidence for promotion.
The 4-vCPU size remains the smallest that runs the unchanged CPU placement.

## Hosted minutes moved in January 2027

The latest successful runs with matching jobs give the gross hosted minutes
moved below. Reproduce them with `gh api repos/mkusaka/ritsu/actions/runs/ID/jobs`:
subtract `started_at` from `completed_at` for the listed jobs or build steps,
without rounding each job, and do not include queue time. For large downloads,
use the `Finished release profile` durations in the seven measurement job logs.

| Workflow and prior run | Hosted job minutes moved | Hosted build minutes moved |
| --- | ---: | ---: |
| [Baseline](https://github.com/mkusaka/ritsu/actions/runs/52795358973), plan and report | 0.18 | — |
| [Checks](https://github.com/mkusaka/ritsu/actions/runs/53262809192), Mini-Redis twice and One server | 2.45 | — |
| [Core soak](https://github.com/mkusaka/ritsu/actions/runs/53216493092), short rollback run | 0.52 | — |
| [Default driver](https://github.com/mkusaka/ritsu/actions/runs/52174509635) | 0.18 | 3.18 |
| [Dissect](https://github.com/mkusaka/ritsu/actions/runs/53229490637), H2 instruction counts | 2.75 | — |
| [TLS duplex](https://github.com/mkusaka/ritsu/actions/runs/53232238482) | 36.70 | — |
| [HTTP/1.1](https://github.com/mkusaka/ritsu/actions/runs/53091915366) | 0.12 | 147.28 |
| [HTTP/2](https://github.com/mkusaka/ritsu/actions/runs/53089023203) | 0.15 | 160.58 |
| [Many workers](https://github.com/mkusaka/ritsu/actions/runs/53146531245), rehearsal plan | 0.85 | — |
| [Prototype](https://github.com/mkusaka/ritsu/actions/runs/53258258965), report | 0.12 | — |
| [Large downloads](https://github.com/mkusaka/ritsu/actions/runs/52182849848) | 4.00 | 7.38 |
| [WebSocket](https://github.com/mkusaka/ritsu/actions/runs/53148212025), judge (counts skipped) | 0.17 | 152.10 |
| [Workflow lint](https://github.com/mkusaka/ritsu/actions/runs/53232814052) | 0.42 | — |

About **519 hosted minutes** move off GitHub across these sample runs, before
artifact transfer and with runner variables configured. This is not a net
forecast: the same baseline run spent 25.43 minutes timing on Ubicloud ARM64,
which will now use hosted slots. A full 9,000-second [core soak](https://github.com/mkusaka/ritsu/actions/runs/53191658549)
would move about 151 minutes instead of the short run's 0.52. There is no prior
function-cost-map run, or matching sample here for every mode or report; these
do not count toward the total. None of these figures estimates the runner bill.

The five build splits target workloads whose build step crossed 25% of hosted
job time: 5 of 50 HTTP/1.1 jobs, 50 of 50 HTTP/2, 34 of 50 WebSocket and both
Default driver task jobs. Six of seven large-download jobs crossed the limit
(the listed build minutes include all seven). The HTTP and WebSocket screens
use one build job per architecture, not one executable layout per architecture:
reuse of one layout would remove a control. The same four independent builds
per host are compiled, packaged once per architecture, and checked against the
producer's SHA-256 manifest by the timing job before execution. Compiler and
revisions come from the builder; topology comes from the timing host. Default
driver and large downloads share the same checked binaries across all x64 jobs.
The comparison inputs, thresholds and number of hosts are unchanged.

## Parallel I/O controls

On GitHub `ubuntu-24.04` (4 CPUs, 16 GiB), the same round-16 controls took
**1557 s serial and 280 s parallel**. These are single full Checks samples
with fresh Verus answers, not a prediction for other runners. The experiment
changed both scheduling and the scope of individual negative proofs. The
positive roots did not change. Both runs made 374 verifier calls (367 nonzero,
7 successful); sorting the `Rejected` lines in the `io-controls` group, without
removing duplicates, gave the same 303 lines. Some lines cover several edits.

| Run and revision | I/O seconds | Largest verifier tree (MiB) | Job peak (MiB) |
| --- | ---: | ---: | ---: |
| [Serial](https://github.com/mkusaka/ritsu/actions/runs/52628291254), `6050e620`, shared with other proofs | 1557 | 745 | 6226 |
| [Parallel](https://github.com/mkusaka/ritsu/actions/runs/52637580055), `949f6c2b`, dedicated job | 280 | 745 | 2577 |

The longest serial calls were `late_status_control` (14.23 s),
`false_success_control` (14.13 s) and `skip_live_window_control` (12.23 s).
By root, framing took 188 s, HTTP/2 frames 161 s and drain batches 128 s.
The parallel scripts took 248 s for HTTP/1, 203 for ring, 154 for buffer,
117 for HTTP/2, 103 for sync, 100 for WebSocket, 77 for channel, 60 for
HPACK and 25 for TLS. They overlap. Later additions to the suite are not
part of this comparison. Full Checks passed in 28 min 17 s including queue
and setup, versus 29 min 25 s before. The remaining proof job took 14 min
14 s (4452 MiB peak); `stable ohm` took 26 min 24 s. I/O no longer set the
finish time. The four-CPU workflow did not meet a ten-minute target.

The first trial rejected an ambiguous `payload` selector and a solver limit
when checking `read_head` alone. At module scope the blank-line mutation
produced the expected postcondition **and** a resource limit during further
error search. The suite failed despite identical rejection lines. Keeping
module scope and raising just that search budget from 10 to 100 let it finish
in 30.77 s. Since then a control passes if it reports the failed obligation,
even if the search for further errors runs out. See [how to repeat a control](checking.md#verifier-controls).

The live job log, step summary and `verus-times.md` artifact give elapsed
seconds and peak summed RSS per launcher, including Verus and solver children,
and for the whole suite runner. Samples every 100 ms can miss short peaks and
count shared pages more than once. Neither sample implicates memory pressure;
the earlier lost runner left no job log. Proof pools divide available CPUs
among concurrent suites rather than each claiming all CPUs.

## Time to a result

**Full Checks met the ten-minute target. Affected Checks missed six minutes.**
The shared demo job alone took 407 seconds, including 381 seconds in the
longer suite. Each server still gets the entire 300-second load plus builds,
service tests and restarts. Counts took 362 seconds even with a two-second
wait for a runner. Cutting the queue alone cannot get this change under six.

Successful `ci.yml` dispatches on `ci/faster-results`, 2026-12-29 UTC,
`audit=false`, stable Rust 1.101.0. Times in minutes from the Actions run
and jobs APIs: elapsed is creation to last update, longest is the maximum
job duration, wait is the maximum from job creation to start (not additive),
all and paid sum job durations, paid counting only Instabox. These are
observations, not a price quote or a prediction of queue time.

| Checks | Run | Commit | Elapsed | Longest | Wait | All | Paid |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Full before | [52585749320](https://github.com/mkusaka/ritsu/actions/runs/52585749320) | 7d67975c | 35.13 | 25.00 | 14.65 | 78.92 | 57.35 |
| Full after | [52601210658](https://github.com/mkusaka/ritsu/actions/runs/52601210658) | 81daabd3 | 9.68 | 8.92 | 0.30 | 72.62 | 64.10 |
| Affected before | [52590589132](https://github.com/mkusaka/ritsu/actions/runs/52590589132) | a193bc3f | 13.60 | 11.65 | 4.50 | 53.00 | 43.63 |
| Affected after | [52599776273](https://github.com/mkusaka/ritsu/actions/runs/52599776273) | 81daabd3 | 7.53 | 6.78 | 0.22 | 47.67 | 38.55 |

- Paid job time rose 11.77% full and fell 11.65% affected, within the 15%
  limit in each pair. Some of the elapsed gain came from shorter waits.
  Full's longest job changed from demos, Miri and Autobahn to Miri, features
  and comparison. Affected's changed from Miri to demos.
- The affected control added CPU reporting and a runner guard, not new
  scheduling. Both affected revisions changed shared CI inputs. Both ran
  the same 33 suites, reusing only Autobahn, duplex and worker-tcp. Full
  ran all 36 once each, including 112 runtime and 50 library proof checks
  with fresh answers. The nextest totals matched, including 1,895 tests
  each on stable and Ohm. Both Miri models ran all seven prototype targets.
  Fuzz kept 12 one-minute targets and duplex six cases with 16 copies each.
- `time -p` on the affected control gave 284 CPU seconds in 290 elapsed
  for uring with features and comparison. Standalone uring on four CPUs
  used 89 in 218 after the split. Stable used 1,035 in 221 on eight CPUs.
  These ratios include builds, not just the tests.

The first affected trial (52595003096) **failed** after 7.68 minutes.
`http2/6.3/2` saw DATA instead of the expected frame error. The reply can
retire the stream before PRIORITY arrives. The [live-stream replay](http2-design.md#h2spec-differences)
now holds back DATA and requires the exact reset. Miri took 412 seconds including setup; `room_check`
alone took 178 seconds in each model, hence the additional split.

### Prototype checks

[52578156988](https://github.com/mkusaka/ritsu/actions/runs/52578156988)
spent 62.45 paid minutes in one checks job. In the checks-only dispatch
[52603151377](https://github.com/mkusaka/ritsu/actions/runs/52603151377)
at `5eff0205`, the longest paid job took 10.92 minutes, all six paid jobs
49.07 in total. Counts on GitHub finished last (11.13 minutes); the result
arrived in 11.25. All five variants, both counter builds, 2,400 busy rounds
and both Miri models passed. These runs differ in revision and the earlier
one also ran measurements. Compare checks, not the end of the workflow.

### Earlier push samples

From d1e98b62 through b0eb1820 (2026-12-28 17:31 to 12-29 03:30 UTC),
35 pushes to main got a result in a median of 18.8 minutes, down from 24.3.
Finished runs alone did not speed up. Eight pushes were superseded, all
among the first 15. The pace of pushes changed as well as the packing.

Minutes from creation to update of Checks, median / p90 / maximum. The p90
is at index `floor(0.9 * (n - 1))` from zero. Finished includes failures.
Every push counts the next finished run for a replaced push, even across a
boundary. Rows start at the named push and stop before the next boundary.

| Start or sample | Pushes | Finished | Finished minutes | Every push |
| --- | ---: | ---: | --- | --- |
| Earlier sample above | 133 | 55 | 15.3 / 26.2 / 62.7 | 24.3 / 73.6 / 110.5 |
| Earlier, Dec 28 12:00–17:31 | 60 | 24 | 16.4 / 24.3 / 29.9 | 21.3 / 30.4 / 33.9 |
| d1e98b62 | 12 | 6 | 17.4 / 23.6 / 25.4 | 24.5 / 31.4 / 36.9 |
| 358b9d7a | 19 | 17 | 15.7 / 41.2 / 63.9 | 15.9 / 41.2 / 63.9 |
| 11c7966c | 4 | 4 | 21.4 / 25.9 / 42.0 | 21.4 / 25.9 / 42.0 |
| All three | 35 | 27 | 15.9 / 41.2 / 63.9 | 18.8 / 36.9 / 63.9 |
| Suites requested | 30 | 22 | 18.1 / 41.2 / 63.9 | 22.0 / 41.2 / 63.9 |
| No work left at decision | 4 | 4 | 13.1 / 14.1 / 15.9 | 13.1 / 14.1 / 15.9 |
| Page only | 1 | 1 | 1.3 / 1.3 / 1.3 | 1.3 / 1.3 / 1.3 |

The median longest suite job fell from 12.6 to 8.6 minutes with corrected
packing. The next four runs give 10.3, too few to isolate the proof removal.
In the 27 finished runs, runner delay accounts for 204.6 minutes, the prior
turn 92.9, the longest job 221.1 and everything else 27.3. Just three runs
account for 126.3 minutes of runner delay. In 52413359906 the first job
alone waited 1,264 seconds. Packing cannot shorten that wait.

**Why not combine counts with features and comparison again?** Replay the
five separate pairs at the earlier of their two starts, add both durations
and leave other jobs unchanged. The signed savings in seconds are −47, 12,
0, 44 and 0. At the counts start instead, the total is a loss of 349 seconds.
Neither model predicts runner assignments or shared setup. Standalone Ohm
finished last twice in eight runs. Dropping its simulations would lose a
compiler check and cannot explain the long waits. Keep the push checks.

### Run breakdown

Use `gh run list --workflow ci.yml --branch main --event push` and the
Actions jobs API for each ID. Seconds below add to elapsed time, not runner
minutes. Own is the overlap of the pending decision with the prior turn
through its last job. Runner includes the remaining queue for first and
decision, then the time from matrix creation to last completion minus the
longest matrix duration. This counts only delay not hidden by parallel work;
it includes dispatch overhead, not a direct measure of slot exhaustion.
Longest includes first. Rest includes serial work and workflow overhead.
Replaced runs stop at cancellation here. P is page only, D decision only,
C replaced, F failure, S successful suites.

```text
Run          Own Runner Longest Rest
52348315876 F   0   19 729 63
52348679430 C 145   37  42  1
52349025715 S 464   75 903 83
52350512038 C 168   24  77  1
52351082538 D 738   18  73 14
52353236103 S   7  101 757 88
52354810019 S 306  229 532 62
52355532328 C 363  154  58  1
52356939305 S 307  258 782 67
52357469811 C  16  228  60  0
52358186023 C 298    6  53  1
52359073287 C 519    8  49  1
52360219594 S 111  523 556 87
52360658337 C 283  157  64  2
52361589323 C 283  125  61  2
52362464715 S 339  270 691 64
52365137566 S 296  167 518 67
52369377258 S   0    6 453 93
52373660211 S   0  234 542 66
52374104468 D 486  153  74 14
52376754471 S   0   91 783 67
52380369071 S   0    6 765 65
52397631637 S   0  577 489 63
52398225274 D 806   61  81  7
52402769497 S   0  182 468 79
52403879457 D 198   31  61 16
52407789360 S   0    7 501 86
52411595302 P   0    1  77  2
52413359906 S   0 3275 484 75
52418516280 S 1474 556 368 77
52422667085 F   0 2467 528 66
52428626291 F  44 1836 574 67
52438253027 F   0  281 662 73
52440269932 S   0  105  66 68
52441498043 S   0  744 751 60
```

## Cost of a push

Before is the state at 5f126d95, with one job for each suite and its own
workflow for some. The minutes come from jobs of 2026-12-27.

| Change | Jobs before | Jobs after | Runner minutes before | After |
| --- | ---: | ---: | ---: | ---: |
| One page in docs | 3 | 1 | 0.8 | 0.6 |
| crates/ritsu-http/src/serve.rs | 21 | 5 | 54 | 31 |
| crates/ritsu/src/runtime/vacancy.rs | 28 | 7 | 64 | 42 |
| Everything on Linux and Windows, nothing reused | 27 | 9 | 104 | 86 |

Rows two and three contained a macOS job before. These changes no longer start
it. The last row compares the daily run with the first run of the new workflow,
which also repeats Autobahn, TLS duplex, fuzzing, the TCP comparison and the
development compiler.

A simulation of ten pushes in ten minutes shows when the tenth has all its
results. Every push changes the same file, and a number of slots is free for
Ritsu.

| Change | Free slots | Minutes before | After | Jobs before | After |
| --- | ---: | ---: | ---: | ---: | ---: |
| HTTP | 2 | 77 | 29 | 91 | 9 |
| HTTP | 5 | 29 | 14 | 91 | 10 |
| HTTP | 20 | 13 | 14 | 126 | 10 |
| Runtime | 2 | 92 | 22 | 112 | 10 |
| Runtime | 5 | 31 | 11 | 110 | 14 |
| Runtime | 20 | 14 | 11 | 187 | 14 |

With many free slots the wait hardly changes, because fewer jobs also run less
side by side. The runtime rows assume that most answers of the verifier are
reused. Then the proof suites take about 2 minutes. If a change reaches every
proof, they take 23.

## The rule

Each suite has a key, a hash of its input files, its part of `check.sh`, the
released compilers and the format of the script. A suite is skipped only if
exactly the same inputs passed before, on main or the same ref. A push to
main can also reuse a successful full dispatch of `ci.yml` in this repository
at the exact pushed SHA. GitHub must report the successful `quick` job with
the full-run digest of the suite keys, including compiler dates. No cache
from another ref supplies that evidence. Quick checks marked `always` still
run, and macOS is not covered. Missing evidence means normal selection.

- A cancelled run records nothing. The next push runs the suite again, however
  many commits later.
- A suite that builds packages reads them and everything they name by path.
  Files that they include from elsewhere count too. `miri-io` builds the HTTP
  library tests for a socket-free HTTP/2 replay: partial output batches with
  reset or flush failure, cancelled reads and writes, and shutdown. It uses
  the in-memory transport without worker polling, reads the clock for Date
  and joins the shared timer after all three cases. It does not test OS I/O.
- Proofs and their controls read the sources and proofs of the three core
  crates, what the proofs of other crates include, and the scripts that the
  suite starts. The proof runner also follows the modules of each source that a
  proof script reads, so those count.
- `packages.sh` packs whole crates, so every file below `crates` is an input of
  `stable`.
- Tests, benchmarks and examples count for the suites that build their own
  package. Cargo does not compile them for a package that depends on it.
- Cargo reads the manifests of all workspace members before it builds any, so
  they count for every suite that builds one. They also count for the advisories
  and for the development compiler.
- A file that no rule knows is an input of every suite. So are `ci.yml`,
  `suites.yml`, lock files and shared scripts. Helpers that only a person starts
  are listed in the script, and a test checks that no suite names them.
- Markdown pages, measurements and licenses are inputs only if a source
  includes or a script names them. The README files of the HTTP, TLS and
  WebSocket crates are doc tests, so they count.
- The short fuzz run follows the `fuzz` manifest, including transitive path
  dependencies, shared test code and stored inputs. `miri-proto` follows
  `ritsu-core-proto` and runs the prototype test list with Stacked Borrows
  and Tree Borrows. Other Miri suites use Tree Borrows only.
- Autobahn, TLS duplex and the TCP comparison are long and rarely
  find anything. Only the files that they are about start them on a push, for
  example `crates/ritsu-ws` for Autobahn. The daily runs cover the rest.
- Without an answer from GitHub about earlier results, every suite runs.

### Current fuzz targets

The 12 targets in the December 29 timing sample were the set at the time.
Today, when a push selects `fuzz`, it runs every target, not just those
whose files changed. The daily and manual long runs use [Fuzzing](../.github/workflows/fuzz.yml),
not `deep-checks.yml`. Both call `scripts/check.sh fuzz` without a target list,
so [the runner](../scripts/fuzz.sh) takes every `fuzz/fuzz_targets/*.rs` file.
The last two columns are the default time budgets per target, not measured times.
The long run is the daily one. On Saturday each target gets another 45 minutes on a
free runner, which its time limit keeps below six hours a week. Each run leaves its
inputs as the artifact `fuzz-corpus` for 30 days, and the next one starts with those
of the last scheduled run. A cache cannot do that, because LONG_RUNNER keeps its own.

| Parser or state machine | Target | What the target checks | Selected push | Long run |
| --- | --- | --- | --- | --- |
| HTTP/1 request pipeline | `http_request` | Whole and split reads agree; complete messages round-trip | 60 s | 20 min |
| HTTP/1 response pipeline | `http_response` | Whole and split reads agree; complete messages round-trip | 60 s | 20 min |
| HTTP/1 body framing | `http_body` | Split reads agree and decoded bytes fit within the input | 60 s | 20 min |
| HTTP/1 heads and chunks | `http_reference` | Compare with httparse, the parser of hyper. What is accepted has the same end, start line, fields and body there, and an unfinished message is not complete there. A [stable test](../crates/ritsu-http-proto/tests/fuzz_reference.rs) runs it on stored and changed inputs | 60 s | 20 min |
| HTTP/1 server | `http_server` | Each response matches its request for whole and split input, short and vectored writes, and any number of interrupted reads; nothing follows a refusal. A [stable test](../crates/ritsu-http/tests/fuzz_server.rs) runs it on stored and changed inputs | 60 s | 20 min |
| HTTP client and pool | `http_client` | Response head and body agree with expected values, also if reads are interrupted any number of times; redirects respect origin boundaries and Host matches the connection authority | 60 s | 20 min |
| HTTP client upload | `http_upload` | A streamed request body while a hostile server answers early, late or badly. Response, body and end agree with the parser; an answered request arrives whole, a refused one never looks complete with another body, and bytes after the answer prevent reuse. A [stable test](../crates/ritsu-http/tests/fuzz_upload.rs) runs it on stored and changed inputs | 60 s | 20 min |
| Tokio streams below the HTTP client | `compat_budget` | An HTTP/1.1 client and its server over `FromTokio` in one Tokio task that runs out of budget at chosen moments. Bodies arrive whole, a cut one is an error, the end follows the last byte, an idle connection is reused, and a used one with an old answer or an end is refused without a byte written. A [stable test](../crates/ritsu-compat/tests/fuzz_budget.rs) runs it on stored and changed inputs | 60 s | 20 min |
| URL and reference resolution | `http_url` | Display and parse round-trip; normalized targets survive request encoding with the origin authority | 60 s | 20 min |
| HTTP/2 frames | `h2_frame` | Split reads preserve events, peer settings and end state | 60 s | 20 min |
| HTTP/2 codec and stream state | `h2_connection` | Split reads preserve the action trace and result; queued data stays bounded | 60 s | 20 min |
| HTTP/2 connection, the async driver with handlers | `h2_driver` | A scripted peer mixes legal and raw frames with short and blocked reads and writes, late flushes, resets, windows, time and shutdown. Written frames are legal and within the windows, open streams and queued output stay within their limits, a confirmed reply is flushed whole, budgets return to zero and no poll repeats without progress. A [stable test](../crates/ritsu-http/src/h2/tests.rs) runs it on stored and changed inputs | 60 s | 20 min |
| HPACK | `hpack` | Field bounds, round-trip and sensitivity preservation | 60 s | 20 min |
| HTTP/3 control and request frames | `h3_frame` | Split traces agree, frames round-trip and terminal errors persist | 60 s | 20 min |
| HTTP/3 request stream | `h3_request` | Field validation, body length and stream completion agree | 60 s | 20 min |
| QPACK | `qpack` | Field bounds and round-trip; split instructions yield the same state | 60 s | 20 min |
| TLS ClientHello acceptance | `tls_accept` | Whole and 127-byte reads agree on acceptance | 60 s | 20 min |
| TLS streams, both roles | `tls_stream` | A rustls peer sends whole, changed, foreign and cut records over a scripted transport with late polls, interrupted calls, short writes and dropped reads. Only whole records before the damage become plaintext, a missing close is an error, and an undamaged stream echoes everything and closes. A [stable test](../crates/ritsu-tls/tests/fuzz_records.rs) runs it on stored and changed inputs | 60 s | 20 min |
| WebSocket handshake | `ws_handshake` | Split reads agree for both roles; accepted headers meet upgrade constraints | 60 s | 20 min |
| WebSocket session | `ws_session` | An echoing connection over split reads and short writes delivers the messages of the reference decoder. Its output is legal, echoes and pongs keep their order, and the close frame and the result match who closed first or what was wrong. A [stable test](../crates/ritsu-ws/tests/fuzz_session.rs) runs it on stored and changed inputs | 60 s | 20 min |
| WebSocket connection | `ws_opened` | The same echo after an opening handshake by `accept`, `connect` or over an HTTP connection, or with early bytes. Frames arrive with the handshake, polls are late or interrupted, waits are dropped and repeated, and the two halves work apart. A [stable test](../crates/ritsu-ws/tests/fuzz_opened.rs) runs it on stored and changed inputs | 60 s | 20 min |
| WebSocket frame decoder | `ws_frames` | Compare with a reference decoder and re-encode frames | 60 s | 20 min |
| WebSocket frame encoder | `ws_encode` | Rejection preserves output length; reference decoding checks message count | 60 s | 20 min |

**What has no target of its own.** The other adapters of `ritsu-compat` move bytes
and interpret none; their tests cover short, late and vectored calls. HPACK is also
compared with the h2 crate in [a test](../crates/ritsu-compat/tests/hpack.rs). The
HTTP/3 targets cover the protocol code only, because no QUIC driver exists yet. There
is no native HTTP/2 client; [hyper through Compat](http2-gate.md#client-for-10) is the
application path. The accept loops in `serve.rs` and `h2/api.rs` choose a handler
before any byte is read. `HttpsStream` in `ritsu-tls/src/http.rs` only forwards calls.

**What the stored inputs reach.** On 2026-12-31 the 22 targets before `compat_budget` ran only their inputs
from `fuzz/corpus`, built with `-Cinstrument-coverage`. They reached every module that
interprets bytes of a peer. `upgrade.rs`, which hands early bytes to the next protocol,
is reached thinly with 17%. Lines covered: 97% in `body.rs`, 90% in `scan.rs` and 88% in
`parse.rs` of the HTTP/1 parser, 79% in `h2/frame.rs`, 81% in `h2/streams/input.rs`,
92% in the HTTP/2 driver, 96% in the HPACK decoder, 87% in `h3/streams.rs`, 71% in
`wire.rs` and 59% in `stream.rs` of TLS, 93% in `frame/rules.rs` and 80% in
`session.rs` of WebSocket. Most of the rest are refusals, which changed inputs reach,
and formatting. This counts lines, not states, and says nothing about the larger
corpus that the daily runs keep. The lowest files that see bytes of a peer are
`stream/poll.rs` with 42% and `transport.rs` with 51%, both of TLS. `hpack/huffman.rs`
shows 0%, because the compiler builds its table.

**Failures of the HTTP targets that were faults of the test,** not of the
code under test. The times are single runs on a loaded ARM64 Mac.

| Failure | Cause | Repair |
| --- | --- | --- |
| `h2_driver`, timeout in [the daily run](https://github.com/mkusaka/ritsu/actions/runs/52888423409) | The scripted peer copied up to two pages byte by byte for each vectored write, also if it then took a few bytes. That was about 90% of the samples of a profile | 69.9 s of CPU with sanitizer and coverage became 3.0 s, and 1.12 s without them became 0.08 s |
| `h2_driver`, a timeout in CI and one in a local run | The peer cut every read and write to a few bytes without limit. The 27 bytes of the CI input caused 289,536 polls, the 39 bytes of the local one 246,500. On a branch that redesigns the stream tables the local input polls equally often | Since `07a9cd06` a direction moves everything at once after 10,000 short transfers. The CI input went from 8.3 s to 0.4 s of CPU with instrumentation |
| `h2_driver`, "stream window" | The check refused an empty DATA frame with END_STREAM after the peer had made the window negative. [RFC 9113, section 6.9.1](https://www.rfc-editor.org/rfc/rfc9113#section-6.9.1) allows it | Only that frame is excused. The input is stored as `empty_end` |
| `http_upload`, 2 GiB of memory after seven minutes, before it landed | Bodies of 45 KB written byte by byte under the sanitizer | Smaller pieces, then 720 MB at most in 400 s. A million cases without the sanitizer peaked at 7.6 MB, from which we infer that it was no leak |

No poll without a transfer that the socket took or delivered was found in the two slow cases. That is read
from the code and the counts, not proved. The local runs were short, from 60 s to 8 minutes for
each target, and macOS has no leak check.

`http_reference` excuses two differences from httparse, which refuses minor versions above 1
and chunk sizes of more than 16 digits with leading zeros. RFC 9110, section 2.5 and RFC 9112,
section 7.1 allow both.

## Before pushing and landing

Before a branch enters a train: run `cargo +stable fmt --all --check`,
`python3 scripts/decisions.py`, a staged secret scan, targeted tests and
proofs, and `bash scripts/check.sh defect-lints`. For WebSocket changes,
include all three regressions:

```sh
cargo +stable test --locked -p ritsu-ws --features test-clock --test write_order --test liveness --test connection
```

Do not wait for the local-check lock. `bash scripts/check.sh affected` is an
optional diagnostic, not an entry or landing requirement.

A working branch does not need its own full dispatch when it goes into a
[train](way-of-working.md#people-and-trains). The integrator dispatches full
Checks on the combined integration branch with the normal runner policy.
Only the exact green candidate may land on main. For a failed run, use
`python3 scripts/ci-jobs.py RUN_ID` to list all unsuccessful jobs with their
first decisive lines, and repair the whole list before pushing again. Pass
`--expect 'JOB NAME'` for each expected matrix job in the dispatch ledger to
also flag skipped or absent jobs; the API cannot infer those names. This is
one paginated snapshot, not a poll. A local result does not replace full Checks.
If a cost changes, walk the train's first-parent merges and compare each
merge to its first parent with [`perf/costgate.py compare`](zero-cost-checks.md#compare-revisions-without-updating-limits)
to attribute it to a branch before accepting or rejecting it.

```sh
gh workflow run ci.yml --ref "$BRANCH" -f full=true
```

The Linux memory jobs check [recorded heap sites](memory-assertions.md#heap-sites-on-hot-paths), optimized poll fixtures, and release erasure.

### Optional local landing diagnostics

[landing.py](../scripts/landing.py) can diagnose what a change reaches, but
its local runs and lock do not gate a push or landing:

```sh
python3 scripts/landing.py                 # what the commits since origin/main can affect
python3 scripts/landing.py --pending       # only name what has not passed
```

- **What the script runs:** the tests, examples and doc examples of `stable`, for the
  changed packages first and then for those that build on them, and `models`.
  Each runs only if a file that it reads has changed. The files come from the
  same rules as in CI. The first failure ends the run.
- **Controls that the script runs even under load:** a change to a suite command,
  a script it calls or an input named by that script requires the suite.
  Removing or moving any possible input also requires it, because scripts
  can build paths from variables. This applies to `liveness`, `runtime-controls`,
  `io-controls`, `storage-controls`, `weak-even` and `weak-odd`.
- **What gets three minutes:** other affected control suites. A
  change of ordinary code rarely changes what they refuse, and without stored
  answers they take up to 13 minutes each. What is not finished is left to CI,
  and its answers stay for the next try. One branch at a time runs them, and
  nobody if the load is above five for each processor.
- **Nothing runs twice.** A pass is stored under the contents of the files, the
  command and the compiler. After a rebase only that runs again whose files the
  new commits of main have changed. All worktrees share these passes and the
  answers of the verifier. They lie in `.tools` of the main checkout.
- **Space:** a check starts only with 25 GB free. It waits up to 30 minutes for
  that and says so.
- The last line names the affected suites that are left to CI.

## Results

The last step of a job stores an empty cache entry. Its name holds the commit
and the key of every suite, with an exclamation mark if it failed. GitHub lists
such names in one request, so nothing else has to be stored or permitted. An
entry of another branch does not count. Entries live for seven days, and the
daily complete run renews them.

For every failure the job prints since which commit the suite fails, and the
commits that changed its inputs since the last pass.

## Answers of the verifier

A selected suite does not repeat every proof.
[scripts/cached-verus.py](../scripts/cached-verus.py) stands in front of Verus
and stores each answer under a hash of the options, the verifier and all files
that it reads. This also covers the negative controls, because a control calls
the same verifier on a mutated copy. The script still makes the copy and checks
the message, so a control that no longer finds its line fails as before.

The files come from a scan of includes and modules. The compiler lists what it
really read, and an answer is stored only if the scan had all of it. For a
projected proof, the launcher also reports repository inputs to the proof
runner before temporary roots and symlinks disappear. The runner combines that
report with the script's own reads, and does not store a script pass if a
verifier invocation could not account for its inputs. Crashes and exceeded
resource limits are never stored as verifier answers. `RITSU_PROOF_FRESH=1`
ignores both kinds of stored result; full Checks set it. `RITSU_VERUS_LOG=file`
notes what happened to each launcher call.

## The daily runs

| Workflow | What |
| --- | --- |
| Checks | Every suite, without earlier passes and stored answers. If one fails although its inputs had passed, the report says that selection would have skipped it. Then an input is missing in the script or the check is unstable. A full manual dispatch also runs the source defect checks on Linux and macOS, on x86-64 and ARM64. These jobs and the quick job pin Python 3.13 for the source parser wheels. |
| macOS readiness | The macOS suite |
| [Fuzzing](../.github/workflows/fuzz.yml) | 20 minutes for each target. A push takes one. On Saturday also 45 minutes for each on a free runner |
| [TLS duplex progress](../.github/workflows/duplex.yml) | 6 minutes for each case. A push takes one |
| [Deep checks](../.github/workflows/deep-checks.yml) | More seeds in [five parts](../scripts/nightly-seeds.sh) that share the first seed, the thread sanitizer, runtime mutations and callback swaps |
| [Protocol mutations](../.github/workflows/protocol-mutants.yml) | [Weekly WebSocket, TLS and HTTP areas](checking.md#weekly-protocol-mutations), at most six hosted jobs at a time; manual dispatch runs one smoke shard |
| [Long soak](../.github/workflows/core-soak.yml) | By hand only: the [task core](core-soak.md) under mixed load for hours |

If the last daily run of one of them failed or was cancelled, the quick job of every push shows
an error with a link until a later run passes. Endurance runs and measurements
start only by hand.

```sh
gh workflow run ci.yml                  # every suite
gh workflow run ci.yml -f full=false    # what a push would run
python3 scripts/ci-select.py --explain origin/main
```

The daily run also traces the proof, Miri, Cargo and io_uring suites with
strace. A suite fails there if it opens a tracked file that is not among its
inputs. After a change of the rules start it with
`gh workflow run ci.yml -f audit=true`. The first audit on 2026-12-27 found one
missing file in 15 suites.

### Kani scheduling

The short Kani checks run in normal full Checks and in affected proof
selection, keyed on the harness, tool and production inputs. Reserve a weekly
job for Kani checks that take minutes. Record bounds and check unwinding;
verify that a known wrong implementation fails the intended assertion. See
[the checks and their bounds](checkers.md).

## Changing a suite

A new suite needs a part in `check.sh` and a row in `ci-select.py` with its
group, its inputs and its usual minutes.
[scripts/test-ci-select.py](../scripts/test-ci-select.py) holds a table of
example changes and the suites that they must select. Add a line there with
every new rule. Run it locally when editing selection; CI runs it in `quick`. It also fails if
a file with code for macOS does not start the macOS workflow.

### Why not an existing tool

- [guppy's determinator](https://github.com/guppy-rs/guppy/tree/main/tools/determinator)
  selects packages in the same way. It ignores README files by default and
  needs a rule for every file that a package includes from outside. Here these
  are most Loom tests and proofs, and they live in separate workspaces.
- nextest has the filter `rdeps()`. It selects packages, not changes.
- [cargo-difftests](https://github.com/dnbln/cargo-difftests) selects tests by
  coverage. It needs nightly and had no push since 2024. Coverage also misses
  constants, types and the schedules that a changed atomic allows. A change in
  `ritsu` therefore runs all tests of `ritsu`.

## Builds

Jobs build without incremental state and debug info. For the tests of the
workspace this took 183 instead of 316 CPU seconds and 0.8 instead of 3.6 GB
on 2026-12-27. There is no cache of Cargo build results. Third-party crates
were only 59 of the 183 seconds, about 15 seconds of a job before the download.
Both full runs above restored all five existing caches: similarity, cargo-fuzz,
the fuzz corpus, weak Verus and proof answers. Full Checks still verify afresh.
Stable already uses nextest; its entire test build took 35 seconds in the
control. Keep the workspace together rather than adding another build or a
linker for a job that was not last.

## Dependencies

[scripts/shear.sh](../scripts/shear.sh) runs
[cargo-shear](https://github.com/Boshen/cargo-shear) on every lock file, and
[scripts/deny.sh](../scripts/deny.sh) runs cargo-deny. Both take the list from
git. An exception needs its reason in a comment next to it.
