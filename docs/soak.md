# Runtime and file soak

Run from the repository root. Build separately so the wall clock guard covers the workload and shutdown.

```sh
cargo +stable build --release --locked -p ritsu --features uring --example soak
RITSU_SOAK_SECONDS=150 timeout 180s target/release/examples/soak
```

To require native execution on Linux, run the same release binary with the strict flag.

```sh
RITSU_REQUIRE_URING=1 RITSU_SOAK_SECONDS=150 timeout 180s target/release/examples/soak
```

Any value of `RITSU_REQUIRE_URING` selects `Policy::Native`. Unset the variable for automatic selection. Strict mode propagates setup failures even when ring support was omitted at build time. Check that a successful strict run reports `backend=Native`.

The default target is 60 seconds. For a longer run increase both deadlines. Each batch has a five-second async deadline. The outer process timeout also covers a blocked executor or shutdown. The example uses a scratch file in the system temporary directory, removes it on normal exit and pauses three milliseconds between batches.

Each round exercises four work-stealing workers and an eight-slot [file driver](files.md).

1. Eight tasks each write and read a distinct 4 KiB block. They verify the round number, task marker and byte counts.
2. Each task requests a second read and immediately races cancellation against dispatch. The task checks for `Interrupted` if cancellation won and a full read otherwise.
3. A second group of eight permanently pending tasks is aborted and joined. A weak reference checks that every captured token was released.
4. Every 256 rounds the example prints elapsed time, completed rounds, cancellation wins and the running peak descriptor count and current resident set size (RSS) on Linux with procfs. RSS comes from the `Rss` field in `/proc/self/smaps_rollup`, in KiB. Missing RSS readings appear as `None`.

Shutdown joins the runtime and driver, checks the final 32 KiB file length and compares the descriptor count against the warmed baseline. The baseline is taken after timer initialization and before starting workers. Both baseline and final readings include the open scratch file. Descriptor growth across shutdown fails the run. RSS is observational, since allocator caches and newly resident code can survive worker shutdown. Between-batch peaks can miss transient spikes. These samples cannot establish absence of leaks.

## Local release runs

Linux denied ring setup with EPERM. The strict command with a one-second target exited with status 1 at setup. With the strict flag unset, `Policy::Auto` selected blocking workers even with the feature enabled. A 62,003 ms run completed 18,024 rounds and 288,384 jobs, including 144,192 aborted jobs. Of 432,576 accepted file operations, 92,282 were cancelled before dispatch. Descriptor counts were eight before and after, with eight as the maximum between-batch sample. No batch timed out. This run predates RSS sampling.

A second run with RSS sampling completed in 150,002 ms on the blocking backend. Across 42,647 rounds the runtime processed 682,352 jobs including 341,176 aborted jobs. Of 1,023,528 file operations, 227,376 were cancelled before dispatch. No batch timed out.

| Measurement | Before starting workers | Sampled peak across 166 readings | After shutdown |
| --- | ---: | ---: | ---: |
| Open descriptors | 8 | 8 | 8 |
| Resident memory (KiB) | 1,504 | 1,984 | 1,968 |

The last between-batch RSS reading was 1,968 KiB. These are short, paced runs on cached regular files. See the separate release baseline below.

## Strict Linux CI

[Job 160638112802](https://github.com/mkusaka/ritsu/actions/runs/51955892601/job/160638112802)
ran the native backend for 5,003 ms at f804cbe after 13 strict tests.
It completed 1,415 rounds, 22,640 jobs and 33,960 accepted operations,
including 10,216 queued file cancellations and 11,320 aborted jobs.
Descriptors returned from ten to ten, with a sampled peak of fourteen.
RSS changed from 3,704 to 4,220 KiB. This debug smoke run confirms
native execution. It cannot be compared to local release throughput.

## Multi-hour protocol

Build the release binary above on a Linux host with ring access and log the
strict run. Keep the outer timeout longer than the requested duration.

```sh
set -o pipefail
RITSU_REQUIRE_URING=1 RITSU_SOAK_SECONDS=7200 timeout 7500s target/release/examples/soak | tee native-soak.log
cargo +stable test --locked -p ritsu --example soak
```

The soak compares the address of each allocation after all three file
operations. It keeps a constant-space linear fit of RSS against actual
elapsed seconds. It excludes the first 30 seconds and reports KiB/hour
only for samples spanning at least another 120 seconds. Missing readings
are skipped. The summary includes the sample count, first and last
post-warmup readings and the slope, separate from shutdown RSS. A positive
slope merits inspection of the raw time series across repeated runs.
It can reflect startup, allocator growth or file-system effects. The
slope test covers unavailable estimates and a decreasing synthetic trace.

A 160,014 ms local release run with these checks used the blocking backend.
It completed 46,249 rounds, 739,984 jobs and 1,109,976 file operations.
Cancellation won before dispatch 244,032 times. All address checks passed.
Descriptors remained at eight. RSS rose from 1,620 to 2,116 KiB. Across
146 post-warmup samples, first and last RSS were both 2,116 KiB and the
fitted slope was +2.03 KiB/hour. This short-window estimate cannot predict
multi-hour behavior. Strict local setup still failed with EPERM.

## Integrated ticket workers

Set `RITSU_TICKET_STEALING=1` to use the [ticket worker pool](ticket-pool.md).
The regular Linux CI job requires both tickets and the native ring for
160 seconds. The [endurance workflow](../.github/workflows/native-soak.yml)
runs a two-hour strict release workload on manual dispatch or when this
workflow itself changes on main. Read the final backend, elapsed time,
counts and RSS fit from the job log. A running job is not a passing result.

[Strict ticket CI at 7e91617](https://github.com/mkusaka/ritsu/actions/runs/51958064424/job/160644892533)
passed 18 tests and ran 160,002 ms on the native ring. It completed
1,086,960 file operations with 323,080 queued cancellations and 724,640
jobs including 362,320 aborts. Descriptor counts were ten before and after.
RSS was 3,780 KiB before and 4,400 KiB after. The 143 post-warmup samples
rose from 4,192 to 4,280 KiB with a fitted +3,137 KiB/hour. This short
debug run does not establish a leak rate. Compare the longer release
[run](https://github.com/mkusaka/ritsu/actions/runs/51958064456) separately.

## Recovery endurance

The [baseline](https://github.com/mkusaka/ritsu/actions/runs/51963464608)
uses 139c1e68. The [recovery run](https://github.com/mkusaka/ritsu/actions/runs/51964389284)
uses f6c6434f and exercises partial submission and late descriptor release
before starting the two-hour workload. These runs are separate from the
short strict CI job and from the older adapter run. The newer workload
does not cover subsequent changes to the thread creation failure fallback
or atomic capacity return.

The workflow retains the raw native log for fourteen days. The summary
checks backend, scheduler, elapsed time, file operations, cancellation
counts, final descriptor growth and a finite post-warmup RSS slope.
No RSS threshold is inferred from a single host. Repeat by dispatching the
Native endurance workflow on the exact revision being qualified.

The pooled workload uses eight preallocated buffers and checks zeroing
before each reuse. Every round must return all eight permits before the
next group starts. Native loss tests run before and after endurance in
separate processes. Earlier vector-based runs remain separate baselines.

Set `RITSU_ATOMIC_STEALING=1` instead of `RITSU_TICKET_STEALING` to
use inline tasks with atomic admission and stealing. The two flags are
mutually exclusive. The strict suite runs an additional 30-second native
pass in this mode. The historical two-hour job still selects ticket workers.

## Completed native release baseline

[7e916174](https://github.com/mkusaka/ritsu/actions/runs/51958064456/job/160644799335)
ran the ticket scheduler for 7,200,001 ms. Rechecking its terminal records
with `scripts/soak-report.py` at 7,200 seconds gave 2,215,873 rounds,
35,453,968 jobs (17,726,984 aborted) and 53,180,952 file operations
(16,889,615 cancelled). Descriptors started and ended at ten with a sampled
peak of fourteen. RSS before and after was 2,652 and 3,360 KiB. The 8,619
post-warmup observations went from 3,212 to 3,240 KiB with a fitted
+7.84 KiB/hour. This predates the new recovery and pooled workloads.
A finite run cannot establish leak freedom.

[Strict CI at c682741e](https://github.com/mkusaka/ritsu/actions/runs/51971917110/job/160688613458)
passed 41 tests including mixed loss after observer disconnection. Its
160-second ticket and 30-second atomic passes completed 1,148,808 and
216,672 file operations respectively. Both held final descriptor counts
at seven. These short runs exercise the updated code separately.

A local release build during the atomic scheduler work used pooled
buffers with the blocking backend for 1,800,003 ms. It completed 517,752
rounds, 8,284,032 jobs and 12,426,048 file operations with 2,489,928 file
cancellations and 4,142,016 aborts. Descriptor counts stayed at five.
RSS started at 1,528 and ended at 1,564 KiB. This workspace build predates
the latest worker changes and supplies no evidence about kernel rings.

### Integrated pool endurance

The native workflow now defaults to atomic stealing. A manual run can
select ticket stealing to reproduce the earlier workload. The report
rejects a different scheduler, duplicate scheduler records and a blocking
fallback. A successful run applies only to its checked-out revision.

### Second ticket-stealing baseline

[Native run on 139c1e68](https://github.com/mkusaka/ritsu/actions/runs/51963464608/job/160661783017)
passed the report validator at 7,200,002 ms. Across 2,199,716 rounds,
35,195,456 jobs included 17,597,728 aborts. The run recorded 52,793,184
file operations including 17,390,127 cancellations. Descriptors began
and ended at seven, with a sampled peak of eight. RSS rose from 2,564
to 2,976 KiB. The 8,557 post-warmup samples gave a fitted slope of
+6.60 KiB/hour. The endpoint includes teardown and can exceed the
periodic peak. This run predates the asynchronous recovery monitor.

### Recovery revision with ticket stealing

[Native run on f6c6434f](https://github.com/mkusaka/ritsu/actions/runs/51964389284/job/160664676514)
passed the validator at 7,200,002 ms. It ran 2,198,702 rounds,
35,179,232 jobs, 17,589,616 aborts, 52,768,848 file operations and
17,288,403 file cancellations. Open descriptors were seven before
and after, with a sampled peak of eight. RSS endpoints were 2,584
and 2,972 KiB. The post-warmup fit over 8,553 samples was +0.75
KiB/hour. Ordinary cancellation does not imply fatal owner loss.
The finite run cannot rule out leaks or cover later revisions.

### Native wait policy

Use `RITSU_STALL_MS=3000` with a Linux uring build to require bounded
completion waits. This selects a native driver explicitly and cannot
silently select a blocking backend. It is independent of the five-second
outer batch timeout. Short CI uses it for the atomic scheduler run. The
ticket-stealing control retains the original wait policy. Before this
change [strict native tests on 8ba95144](https://github.com/mkusaka/ritsu/actions/runs/51980322900/job/160715055213)
passed 54 cases, including the lost-completion timeout and actual drain.

### Pooled ticket-stealing run

[Native run on 4a52a898](https://github.com/mkusaka/ritsu/actions/runs/51967952548/job/160675998398)
passed validation after 7,200,002 ms with 2,227,736 rounds, 35,643,776
jobs, 17,821,888 aborts, 53,465,664 file operations and 17,713,287
file cancellations. Descriptor endpoints were 7 and 7, sampled peak 8.
RSS endpoints were 2,620 and 2,924 KiB. The post-warmup fit across
8,666 samples was +3.05 KiB/hour. This measures ordinary pooled traffic
and cannot establish leak freedom or bound recovery time. Subsequent
workflow runs require a matching 3,000 ms native stall policy record.

### Series validation

The report requires all 256-round checkpoints. It checks monotonic time,
round and cancellation deltas, the final partial interval, descriptor and
RSS peaks, and post-warmup RSS endpoints. A separate least-squares fit
uses the printed millisecond times with a 0.01 KiB/hour absolute or 0.1%
relative tolerance for the unrounded Rust timestamps. Replaying the full
4a52a898 ticket log passed, including all 8,702 checkpoints.

### Pooled atomic-stealing run

[Native run on 5306d0bd](https://github.com/mkusaka/ritsu/actions/runs/51974723118/job/160697367561)
finished in 7,200,002 ms. All 8,547 checkpoints passed the series check.
The 2,188,089 rounds included 35,009,424 jobs, 17,504,712 aborted jobs,
52,514,136 file operations and 17,291,489 file cancellations. Open
descriptors started and ended at seven with a sampled peak of eight.
RSS was 2,636 KiB before starting workers and 2,924 KiB after shutdown.
The sampled peak was 2,804 KiB between batches. The 8,512 post-warmup
readings had a slope of 0.00 KiB/hour. This predates the explicit
3,000 ms stall setting and the redundant drain implementation. No leak
freedom or bound on recovery time follows from this run.

### Repeated fault timing

The [fault workflow](../.github/workflows/recovery-soak.yml) times
six concurrent writes per wave. Four lanes hide the data completion
and the first drain. Two hold a real CQE until the first periodic scan
after disconnection. This delays dispatch, not the kernel operation.
Half of each class denies reaper creation. The other half must run on
a dedicated reaper. Each lane checks the final classification, the
returned pool address and the file image after an intervening write.
The [report](../scripts/fault-report.py) checks sample counts, elapsed
time, resource endpoints and class maxima. Earlier four-lane runs
measured only missing completions. Latencies
include file setup, timeout, recovery and worker join. The test uses
nearest ranks with integer millisecond bins. Values of at least ten
seconds occupy the last bin and increment the reported overflow count.
The maximum is independent of binning. These numbers do not measure
ordinary I/O service or individual request latency.

The [30-minute fault run](https://github.com/mkusaka/ritsu/actions/runs/51990228291)
on f673b544 completed 8,697 four-lane waves in 1,800,092 ms. All 34,788
operations exercised lost data and first-drain notifications. The
slowest wave took 233 ms. Open descriptors returned from 6 to 6 and
threads from 2 to 2. These are endpoint counts, not peak usage or a
proof of leak freedom. This run predates the one-pass retirement loop
and the percentile measurements.

The [second four-lane run](https://github.com/mkusaka/ritsu/actions/runs/51993895322/job/160758192875)
on a2e04df8 completed 8,695 waves and 34,780 requests in 1,800,119 ms
with one-pass retirement. Wave p50, p95 and p99 all landed in the
207 ms bin. The maximum was 212 ms with zero histogram overflows.
Descriptors returned from six to six and threads from two to two.
The deadline, synchronous wait and backup countdown account for much of
the end-to-end elapsed time. This measures simulated notification loss
with real kernel writes, not the probability of losing a notification.

### Bounded wait with atomic stealing

[The two-hour run on 42e7c428](https://github.com/mkusaka/ritsu/actions/runs/51983019572/job/160723629185)
used the native backend with a 3,000 ms stall timeout and redundant
drain support. The full series checker accepted 8,319 checkpoints
over 7,200,002 ms. In 2,129,675 rounds it ran 34,074,800 jobs,
aborted 17,037,400 jobs and issued 51,112,200 file operations with
16,897,819 file cancellations. Descriptors returned from seven to
seven with a sampled peak of eight. Native recovery checks also ran
before and after the soak.

RSS before startup was 2,572 KiB and after shutdown was 2,872 KiB.
The fitted trend of +2.59 KiB/hour over 8,285 post-warmup samples
came from one step. The first 2,597 readings were 2,748 KiB. At
2,279,363 ms the sample reached 2,752 KiB and remained there for all
5,688 remaining readings. This is a finite observation. The previous
run used another revision and runner allocation, so its higher round
count cannot isolate a timeout cost.

### Delayed dispatch alongside notification loss

[The six-lane run on d80c1787](https://github.com/mkusaka/ritsu/actions/runs/51997253938/job/160768922753)
completed 8,694 waves in 1,800,103 ms. All three wave quantiles
(p50, p95, p99) were 207 ms, with a maximum of 212 ms and no overflow.
Descriptors went from six to six and threads from two to two.

| Fault | Writes | Reaper maximum (ms) | Spawn denied maximum (ms) |
| --- | ---: | ---: | ---: |
| Data and first drain notifications hidden | 34,776 | 209 | 212 |
| Data completion held until first scan | 17,388 | 106 | 106 |

Each class split evenly between reaper creation and injected denial.
The wave measures the slowest concurrent path plus coordination.
The 106 ms maximum applies to the delayed dispatch lanes only.

### Sustained descriptor exhaustion

The workflow starts a second test process alongside the six-lane run.
Its child sets a soft descriptor limit of 64, fills all available slots
after losing the write CQE and verifies that a real duplication fails
with EMFILE. The first drain notification and reaper creation are
suppressed. The child checks descriptor recovery before dropping the
fillers, verifies the original pool address and overwrite, and checks
the idle descriptor count after every request. The peak is sampled
between requests. It excludes the deliberately exhausted interval.
The report requires the requested duration and unchanged or lower
endpoint counts. Set both RITSU_FD_SECONDS and RITSU_REQUIRE_URING for
the timed child. The ordinary fixture executes one round.

The [concurrent Linux run](https://github.com/mkusaka/ritsu/actions/runs/52001757334/job/160783414100)
on 6a322907 passed the fault-report checks again on the extracted
records. Both processes exercised the same host. Descriptor exhaustion
was local to the child. It did not restrict the six-lane process or
simulate system-wide exhaustion. The injected failures leave a real
backup drain available. This does not bound retirement if the kernel
never supplies any usable witness.

### 8,711 six-lane waves over 1,800,134 ms

P50 / p95 / p99 / max in ms were 206 / 206 / 206 / 209. 0 waves reached the ten-second bin.

| Path | Requests | Reaper max (ms) | Spawn denied max (ms) |
| --- | ---: | ---: | ---: |
| Data and first drain missing | 34,844 | 209 | 209 |
| Data delayed until first scan | 17,422 | 110 | 110 |

FDs 6 to 6. Threads 2 to 2.

### Descriptor exhaustion during the six-lane workload

8,721 recoveries in 1,800,145 ms, maximum 222 ms. Idle FDs 6 to 6, peak 6. Threads 2 to 2.

### Paired pressure protocol

The next recovery workflow enables RITSU_PAIRED_PRESSURE. Each round
stages two writes in one child on separate rings. Both complete the
overwrite check setup and reach the recovery gate before the coordinator
exhausts the descriptor limit. After an EMFILE probe it releases both
gates. One owner suppresses data and first drain, the other receives
delayed data. Both exercise reaper spawn denial. Fillers remain open
through both joins. Each lane checks the original pool address, sentinel
bytes and retirement classification. Available descriptors can increase
as soon as either lane retires. The protocol does not require both lanes
to run at the same instant or keep the table full after the first release.
The report requires equal lane counts and exactly two requests per wave.
The single-lane fixture still checks closure of the original descriptor
before releasing any fillers.

## Paired same-process descriptor pressure

The [paired run](https://github.com/mkusaka/ritsu/actions/runs/52007087128/job/160800472649)
overlapped two Linux processes. Within the descriptor-exhaustion process,
each pair combines a delayed write and a write with hidden data and first
drain completions under the same descriptor limit. A separate process runs
six fault lanes concurrently. The lost and delayed notifications are test
injections. The writes, descriptor exhaustion and kernel rings are real.
Both processes checked their own endpoint counts. This does not establish
a maximum lifetime when every terminal witness is lost.

### 8,697 six-lane waves over 1,800,034 ms

P50 / p95 / p99 / max in ms were 206 / 207 / 207 / 213. 0 waves reached the ten-second bin.

| Path | Requests | Reaper max (ms) | Spawn denied max (ms) |
| --- | ---: | ---: | ---: |
| Data and first drain missing | 34,788 | 211 | 213 |
| Data delayed until first scan | 17,394 | 112 | 109 |

FDs 6 to 6. Threads 2 to 2.

### Descriptor exhaustion during the six-lane workload

8,697 pairs of delayed and double-loss writes. 17,394 recoveries in 1,800,018 ms, maximum 213 ms. Idle FDs 6 to 6, peak 6. Threads 2 to 2.

## Local HTTP verification load

At f136e87f the release HTTP example verified 6,000,000 responses with
sixteen concurrent clients in 141.60 s on a shared Linux build host.
The four-worker server accepted 16 connections, with zero accept errors,
failures or aborts. The client compared every status and body, alternating
a GET with two POSTs carrying request-specific bytes. The observed 42,372
responses per second are a correctness workload, not a controlled rate.

The [one-second process samples](../perf/http-soak.csv) include both
client and server. Every sample after startup had 37 descriptors and
seven threads. Resident memory increased from 4,556 KiB at one second to
5,272 KiB at the last sample. This short run does not establish a steady
memory bound. The statistical sample omits post-exit resource counts.

To repeat on Linux, run the following with the default target directory.

```sh
cargo +stable build --release --locked -p ritsu-http --example http_load
python3 scripts/http-soak.py target/release/examples/http_load >http-samples.csv
```

## HTTP load after half-close integration

At b0c72dbe the same release workload verified 6,000,000 responses
in 221.68 seconds with 16 clients. ServeReport recorded 16 accepts,
zero accept errors, zero failures and zero aborts. All 220 samples after
startup in [the process trace](../perf/http-soak-close.csv) had 37
descriptors and seven threads. RSS rose from 4,176 to 5,052 KiB.
This measures the combined process before exit. The host was also
building and verifying other code. The observed 27,066 responses per
second cannot isolate the effect of a source change.

An interleaved check used four release runs per revision, each with
400,000 requests, 16 clients and zero server errors. The earlier
snapshot has the G90 changes applied before 4b4718fa. The later one
includes that integration and sets both new client connection limits
to 16. Times in execution order follow.

| Run | Earlier (s) | Later (s) |
| --- | ---: | ---: |
| 1 | 19.37 | |
| 2 | | 19.42 |
| 3 | | 10.54 |
| 4 | 19.42 | |
| 5 | | 20.58 |
| 6 | 9.76 | |
| 7 | 9.66 | |
| 8 | | 12.35 |

Each revision varies by about a factor of two under concurrent build
load. The pairwise direction changes. This host cannot resolve a
regression or establish parity. Repeat on an isolated runner before
drawing a throughput conclusion.

## Paired recovery after the marker enter check

The [Linux run](https://github.com/mkusaka/ritsu/actions/runs/52015673549/job/160828035678)
passed both native preflights. An unentered tail did not replay its
writes, and a missing data completion released its loan after a drain.
The timed runs then used real rings and descriptor limits, with injected
loss and delay. The report below was regenerated from the five terminal
records with fault-report.py in paired mode. It predates the interrupted
backup-enter fixture. Endpoint counts do not bound transient resource
use or prove reclamation if all terminal witnesses are lost.

### 8,694 six-lane waves over 1,800,127 ms

P50 / p95 / p99 / max in ms were 207 / 207 / 207 / 214. 0 waves reached the ten-second bin.

| Path | Requests | Reaper max (ms) | Spawn denied max (ms) |
| --- | ---: | ---: | ---: |
| Data and first drain missing | 34,776 | 212 | 213 |
| Data delayed until first scan | 17,388 | 108 | 108 |

FDs 6 to 6. Threads 2 to 2.

### Descriptor exhaustion during the six-lane workload

8,694 pairs of delayed and double-loss writes. 17,388 recoveries in 1,800,124 ms, maximum 212 ms. Idle FDs 6 to 6, peak 6. Threads 2 to 2.

## Paired recovery with interrupted backup submission

[Linux job 160838842677](https://github.com/mkusaka/ritsu/actions/runs/52019055408/job/160838842677)
tested `1bc057b5` with real rings and injected loss. Three preflights
passed, covering unentered writes, drain-backed reclamation and a mixed
batch after observer disconnect. Interrupting entry of the backup marker
adds scans, so comparisons with the previous fixture do not measure
normal I/O performance.

7,946 six-lane waves took 1,800,071 ms. P50 / p95 / p99 / max in ms were
226 / 226 / 227 / 228. No wave reached the ten-second bin.

| Path | Requests | Reaper max (ms) | Spawn denied max (ms) |
| --- | ---: | ---: | ---: |
| Data and first drain missing | 31,784 | 228 | 227 |
| Data delayed until first scan | 15,892 | 107 | 106 |

Concurrent descriptor pressure completed 7,946 pairs in 1,800,067 ms,
maximum 227 ms. Both workloads started and ended with six FDs and two
threads. Peak sampled idle FDs under pressure were six. Endpoint counts
cannot bound transient peaks or guarantee recovery without a witness.

Replay the [records](../perf/uring-recovery-1bc057b5.txt) with
`python3 scripts/fault-report.py perf/uring-recovery-1bc057b5.txt 1800 perf/uring-recovery-1bc057b5.txt --paired`.

### Same-process mixed recovery

The recovery workflow adds RITSU_MIXED_PRESSURE to the paired fixture.
Four independent rings reach the same gate before the child fills its
64-descriptor limit. Each owner type sees both a suppressed first drain
and a delayed completion, on separate rings. All four workers check their
owner, pool address and overwrite sentinel. The coordinator keeps fillers
through all joins. Free descriptors can reappear as other lanes retire.

A reaper can report retirement just before dropping the ring. The harness
allows up to five seconds from wave start for the descriptor count to
settle and includes this delay in wave timing. It does not start another
wave above baseline. The report checker requires the four completed lane
counts and total to agree. Previous two-lane reports still use --paired.

[Linux job 160892643742](https://github.com/mkusaka/ritsu/actions/runs/52035750100/job/160892643742)
passed at `b4d4298e`. All three preflights passed before the concurrent
workloads, including the check against replaying an unentered tail.

| Workload | Waves | Recoveries | Elapsed (ms) | Worst wave (ms) |
| --- | ---: | ---: | ---: | ---: |
| Six lanes | 7,920 | 47,520 | 1,800,046 | 229 |
| Four rings under descriptor pressure | 7,920 | 31,680 | 1,800,057 | 229 |

The six-lane wave p50, p95 and p99 were all 227 ms. None reached ten
seconds. Of 31,680 double losses, the maximum was 229 ms with a reaper
and 227 ms with local recovery. For 15,840 delayed data completions the
maxima were 109 and 108 ms. Each of the four pressure combinations
completed 7,920 requests.

Both processes returned to six descriptors and two threads. The 30
six-lane checkpoints recorded 6–7 descriptors and 3–6 threads. The
pressure process sampled at most six idle descriptors. These periodic
samples cannot rule out larger transient peaks. This tests injected
notification loss and delay on native rings. It gives no upper bound
for a kernel that never supplies a safe reclamation witness.

Replay the [records](../perf/uring-recovery-b4d4298e.txt) with
`python3 scripts/fault-report.py perf/uring-recovery-b4d4298e.txt 1800 perf/uring-recovery-b4d4298e.txt --mixed`.

### Ordered reaper recovery replay

[Linux job 160932084390](https://github.com/mkusaka/ritsu/actions/runs/52048003724/job/160932084390)
at 39692a19 passed all five preflights including sticky confirmation,
data after a marker and slot 255. Two processes then ran concurrently
for 30 minutes using native rings and injected notification failures.

| Workload | Waves | Recoveries | Elapsed (ms) | Worst wave (ms) |
| --- | ---: | ---: | ---: | ---: |
| Six lanes | 7,932 | 47,592 | 1,800,005 | 330 |
| Four rings under descriptor pressure | 7,932 | 31,728 | 1,800,003 | 329 |

Six-lane p50, p95 and p99 were 226, 227 and 227 ms. The maximum grew
from 229 to 330 ms compared with b4d4298e. No wave reached ten seconds.
The 31,728 double losses peaked at 329 ms for both recovery owners.
The 15,864 delayed receipts peaked at 122 ms for each. Each pressure
combination completed 7,932 times under the 64-descriptor limit.

Each process started and ended with six descriptors and two threads.
The 30 six-lane checkpoints sampled six descriptors and three or four
threads. Pressure peaked at six idle descriptors. Sampling cannot bound
transient peaks. This run does not simulate permanent kernel loss of
all reclamation evidence. The observed maximum is not a deadline.

The mixed report now rejects even a completely missing checkpoint
series once the wave count reaches 256. Replay the [records](../perf/uring-recovery-39692a19.txt)
with `python3 scripts/fault-report.py perf/uring-recovery-39692a19.txt 1800 perf/uring-recovery-39692a19.txt --mixed`.

### Recovery during capacity reuse

[Linux job 161016363284](https://github.com/mkusaka/ritsu/actions/runs/52074415741/job/161016363284)
tested 6b1df6bf before worker polling became the default. The strict
native preflights exercised capacity reuse from a callback, cancellation
of a detached peer and a full batch after observer disconnect. Two
processes then ran together for 30 minutes.

| Workload | Waves | Recoveries | Elapsed (ms) | Worst wave (ms) |
| --- | ---: | ---: | ---: | ---: |
| Six lanes | 7,939 | 47,634 | 1,800,085 | 229 |
| Four rings under descriptor pressure | 7,939 | 31,756 | 1,800,092 | 229 |

Six-lane p50, p95 and p99 were 226, 227 and 227 ms. Both recovery
owners peaked at 229 ms for double loss. The 15,878 delayed completions
peaked at 109 ms for the reaper and 108 ms for local recovery. Each of
the four pressure combinations completed 7,939 times.

Both processes started and finished with six descriptors and two threads.
The 31 six-lane checkpoints showed six descriptors and three to six threads.
Idle descriptors under pressure peaked at six. These samples do not bound
transient use or establish a deadline. This test injects missing notifications
and delayed results while retaining a way to confirm completion. Permanent
loss of all kernel evidence remains outside the claim.

Replay the [records](../perf/uring-recovery-6b1df6bf.txt) with
`python3 scripts/fault-report.py perf/uring-recovery-6b1df6bf.txt 1800 perf/uring-recovery-6b1df6bf.txt --mixed`.

### One hour of concurrent recovery

[Linux job 161026729653](https://github.com/mkusaka/ritsu/actions/runs/52077674536/job/161026729653)
ran the strict native preflights on b52a58e8 and then exercised two
processes concurrently. Both required io_uring. Together they recovered
158,400 requests.

| Workload | Waves | Recoveries | Elapsed (ms) | Worst wave (ms) |
| --- | ---: | ---: | ---: | ---: |
| Six lanes | 15,840 | 95,040 | 3,600,028 | 229 |
| Four rings under descriptor pressure | 15,840 | 63,360 | 3,600,019 | 229 |

The six-lane p50, p95 and p99 were all 227 ms. Double loss peaked at
229 ms for the reaper and 228 ms for local recovery. The 31,680 delayed
requests peaked at 108 ms for each owner. All four descriptor pressure
combinations completed 15,840 times. Peak idle descriptor count was six
in that process.

Both processes started and ended with six descriptors and two threads.
Of 61 six-lane checkpoints, wave 8,448 recorded seven descriptors and
nine threads. The remaining checkpoints recorded six descriptors and
three or four threads. These samples cannot bound peak usage or prove
absence of leaks. Progress assumes eventual kernel evidence, and the
observed times do not provide a deadline.

Replay the [records](../perf/uring-recovery-b52a58e8.txt) with
`python3 scripts/fault-report.py perf/uring-recovery-b52a58e8.txt 3600 perf/uring-recovery-b52a58e8.txt --mixed`.

### Repeated recovery and shared readiness shutdown

[Strict mixed recovery](https://github.com/mkusaka/ritsu/actions/runs/52087837526/job/161059338053)
on 12915360 completed **158,640 recoveries**. Each process started and
finished with six descriptors and two threads.

| Concurrent workload | Waves | Requests | Elapsed ms | Maximum ms |
| --- | ---: | ---: | ---: | ---: |
| Six lanes | 15,864 | 95,184 | 3,600,182 | 385 |
| Four rings under descriptor pressure | 15,864 | 63,456 | 3,600,183 | 384 |

The six-lane wave p50, p95 and p99 were 226, 227 and 227 ms. The
maximum increased from the prior run's 229 ms. The logs cannot
attribute that increase to a specific cause. The delayed lanes peaked
at 110 ms. One of 61 checkpoints (wave 10,752) reported seven
descriptors. The other 60 reported six. Thread samples ranged from
three to five. Replay the [records](../perf/uring-recovery-12915360.txt)
with `python3 scripts/fault-report.py perf/uring-recovery-12915360.txt 3600 perf/uring-recovery-12915360.txt --mixed`.

A separate [default scheduler run](https://github.com/mkusaka/ritsu/actions/runs/52087837526/job/161059337853)
failed the final descriptor assertion after an hour (7 to 9).
[Tracing shutdown](https://github.com/mkusaka/ritsu/actions/runs/52094871248/job/161082003637)
showed that all four worker queues, their timers and the ring closed.
The process-wide readiness service retained its epoll and eventfd pair.
The example now stops that idle service explicitly after joining workers
and the driver. It keeps the original descriptor check and prints the
default scheduler name for report validation. The [short replay](https://github.com/mkusaka/ritsu/actions/runs/52095117386/job/161082827710)
returned to seven descriptors for each of the three schedulers. The
default scheduler joined the shared service. The two experimental
schedulers had no such service to stop. Runtime shutdown alone does
not stop a service that other runtimes can use.
