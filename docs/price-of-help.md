# What does help behind a blocked worker cost?

Diagnostic only. In x64 run 52554834200 the prototype cost 1.50 and 1.48
Tokios per reply on the two 5k singles. Removing both helper kinds once
cost [0.817 of unchanged](light-load-cpu.md) on the 1,000-connection cell.
That was another scheduler. Subtracting watcher CPU assumes unchanged
worker costs; sleep, migration and network costs could change too.

## Arms

Compare Ritsu, Tokio, the base policy `proto-lazy+0f7a85ce` and its identical
`@h32` duplicate, then 700 (`e8fc567f`), 2000 (`52090275`) and 5000 µs
(`6c245ec3`) and no helpers (`0a580979`). All include the socket fix below;
unchanged refers to the help policy. Use the same server and probe.
No helpers disables the lookout and
both callback threads via the existing disabled-watch path. Traffic and
idle only: it can strand work indefinitely. It must never ship.

At each due inspection OR every awake owner's nonempty movable hint into
help, even on a changed turn. Ring a sleeper and retry each interval;
the victim lock, not the hint, grants work. Keep two unchanged observations
for I/O and earlier timer deadlines. No catch-up ticks. Unlike continuous
polling, stop after all sleep and 50 ms without observed turns: ten of the
slowest ticks, long enough to bridge 200 µs arrivals and short bursts.
Sample turns even for sleepers. Only the first departure from rest requests
an alarm or interrupt; retain the [serialized recheck](lookout-light-load.md).
Like [Go 1.24 sysmon](https://github.com/golang/go/blob/go1.24.0/src/runtime/proc.go),
rest needs a wake path; an awake blocked worker here still needs inspection.

## Rules fixed before timing

Official stable 1.101.0, Ubuntu 24.04 x64 and ARM64 separately, three
hosts each, two server workers on two CPUs, two other CPUs for clients.
Rotate arms in five paired rounds per host, 500 ms warmup and 10 s windows.
Record revisions, environment, raw rounds and failures. No local timings.

- `single-5000-64` and `single-5000` are co-primary. Also report
  `single-20000-64`, `paced-64`, `even-paced`. Record server CPU µs/reply,
  replies/s and p50/p99/p99.9. Reject failed, incomplete, zero-reply,
  unequal-load or single-client p99 launch lag >100 µs samples.
- Idle: keep a socket open after one echo; measure process CPU ms/s after
  warmup. Require no periodic looks after settling (counter test). Report
  absolute idle differences when a denominator is zero, not a speedup.
- Rescue: for each watched prototype use the two-worker `probe rescue`
  lone child behind a blocking parent, 500 starts per round, untraced p99
  in µs. Separately require ≥98% looks and ≤2% calls in the counter probe;
  failed attribution invalidates the cell. No rescue ratio to unlike APIs.
  Mark p99 >1 ms as missing service. Both slow arms risk the Linux ignored
  `deadlines::lone_task_help` assertion (2 ms; 2 ms leaves no margin, 5 ms
  exceeds it). Keep socket/timer callback maxima ≤20 ms. Not OS bounds.
- Per metric require ≥3 valid matched rounds per host; median paired ratios
  within host then median of hosts. Show all hosts, both reference ratios
  and ratios to unchanged. Duplicate/unchanged outside [0.97,1.03] on any
  host, missing data or failed checks make that comparison inconclusive.
  For idle use absolute values and require duplicate gap ≤0.1 ms/s.

Use `prototype.yml`, group `lookout`, with `traffic_control` set to
`proto-lazy+0a580979` outside `runtimes`. Read paired `lookout.csv` rows,
not the descriptive summary. `lookout-counts.md` records a separate 500
starts per watched arm and host. `rescue.txt` tests only the 700 µs tip.
The [Loom model](../crates/ritsu-core-proto/tests/lookout_loom.rs) shares
inspection and hint operations; it models two scans and persistent requests,
not the kernel, scheduling fairness or an executable proof of queue service.

## Socket removal during inspection

`RITSU_CHECK_SEED=188 cargo +stable test --locked -p ritsu-core-proto --test hostile_shuttle -- --exact the_driver_hides_no_task`
failed on order 3 at `1d907354`. Worker 2 stopped dropping a timer waker.
Worker 0 held a self-wake after turn 14, cloned a socket for a write edge
and released the sources lock. Worker 1 removed the socket. Worker 0 then
dropped the last reference, blocking in the read waker destructor under
`fetch`, before delivery could publish the self-wake. Worker 1 slept with
all queues empty. Even 32,000 simulated clock turns did not free the task.
The one-hour timer is outside the simulation horizon, not awaited work.

`removing_a_socket_cannot_hide_a_self_wake` pins that order. Borrowing the
source through `set` keeps the table reference live. The lock order is
fetch, sources, waiter table; readiness operations release the waiter lock
before dropping replaced wakers. Collection moves wakers into scratch, never
calls them. The original and fixed-order tests pass without changing the
clock. This is a schedule test, not a proof. The base shares this path;
repeat all arms because the sources lock now spans edge collection.

With `--test hostile_shuttle -- --test-threads 1` and `RITSU_CHECK_SEED`
set separately to 188, 189, 724 and 20816008180, the original base
`9419c860` passed 32/32 tests. The original 700, 2000 and 5000 µs arms
all failed the driver test on 188. After the fix all five arms passed the
driver test and replay on all four seeds. Base, 700 and 2000 passed 36/36.
The 5000 µs arm still exceeded the simulated 5 ms help limit on all four
seeds. Without helpers both the blocked watcher and help tests still fail
on all four. Neither is a service candidate.

## Result of the first run

Runs 52577304289 (x64) and 52577309748 (ARM), three hosts each, five paired
rounds, median of host medians. **Direction only, not adoption evidence.**
These arms predate the socket fix; their checks job failed for that defect.

| CPU/reply as a ratio to the 400 µs base | dup | 700 | 2000 | 5000 | none | Ritsu | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| x64 single-5000-64 | 0.999 | 0.833 | 0.754 | 0.740 | 0.720 | 0.763 | 0.710 |
| x64 single-5000 | 0.985 | 0.839 | 0.756 | 0.736 | 0.720 | 0.789 | 0.735 |
| x64 single-20000-64 | 0.997 | 0.951 | 0.903 | 0.887 | 0.881 | 0.936 | 0.900 |
| ARM single-5000-64 | 1.001 | 0.890 | 0.878 | 0.862 | 0.845 | 0.887 | 0.837 |
| ARM single-5000 | 1.015 | 0.921 | 0.862 | 0.876 | 0.856 | 0.886 | 0.869 |
| ARM single-20000-64 | 0.995 | 0.958 | 0.948 | 0.952 | 0.912 | 0.994 | 0.910 |
| x64 paced-64 | 0.995 | 1.005 | 0.977 | 0.974 | 0.956 | 0.987 | 1.001 |
| x64 even-paced | 1.001 | 1.003 | 0.940 | 0.925 | 0.914 | 0.897 | 0.929 |

Rescue p99 on x64 was 843–873 µs at base. At 700, 2000 and 5000 µs it
was 0.84, 2.40 and 5.9 times base respectively, with similar ratios on ARM.
Duplicate p99 left [0.97,1.03] on the x64 5k cells: no p99 claim there.
Duplicate CPU reached 1.04 on x64 20k host 3 and 1.05 on ARM paced host 2.

Without helpers CPU was within about 1–2% of Tokio on both 5k singles on
both architectures. This suggests testing a 4 ms inspection deadline that
shortens to 700 µs on each movable publication. Compare that rule alone
against also bypassing publication for a single trusted readiness wake.

## Reading the curve

Pair CPU/reply with help p99 at each cadence. Slower scans buying >3% CPU
per step but worse help on both primary cells and architectures support a
cadence cost; flat CPU within 3% despite increasing help delay argues
against it. A >3% drop only without helpers implicates the combined path,
not watcher CPU alone. If even that arm exceeds 1.03 of the better reference,
removal alone misses parity. Mixed results stay cell-specific. Flag p99
above unchanged, CPU or p99 above 1.03 of either reference, or extra idle
CPU >0.1 ms/s. No adoption decision or change to the service target.
