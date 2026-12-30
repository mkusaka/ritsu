# Can a single readiness wake skip the queue?

**Inconclusive. Keep the control.** The 700 µs confirmation reduced
blocked-worker p99 relative to handoff alone, but not to control levels.
Both checks jobs failed, the duplicate missed its band and the apparent
ARM64 CPU saving at 64 connections was only 1.1% (required: over 3%).

## Confirmation at 3c8925d2

[Linux x64](https://github.com/mkusaka/ritsu/actions/runs/52630960609)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/52630966591),
stable 1.101.0. Same [rules](#decision-fixed-before-ci), three hosts each,
five rounds per host. T = `proto-lazy` at the tip; C, U, D and H are the
[original arms](#results-at-875df8a6). Compare within these runs, not
across host pools. All six CSVs contain five matched rounds for the cells
below. Take the median of paired ratios on each host, then the median of
those three. Absolute values use host medians separately.

| 5k singles | T/C CPU | D/C CPU | Duplicate CPU/C by host 1, 2, 3 |
| --- | ---: | ---: | --- |
| x64 64 | .8763 | .9709 | .984, .974, 1.003 |
| x64 1,000 | .8840 | .9882 | 1.012, .991, .996 |
| ARM64 64 | .9887 | 1.0931 | **.957**, .994, .982 |
| ARM64 1,000 | .9568 | 1.1069 | .996, .998, 1.008 |

Deadlines alone cost 9.3% and 10.7% more CPU on ARM64 singles at 5k,
13.2% more at 20k/64. Blocked-worker p99 (H → T; C) in µs was
840.8 → 139.1; 95.5 on x64 and 2,073 → 57.6; 51.8 on ARM64.
The blocked CPU duplicate also missed on x64 host 2 (1.041) and ARM64
host 1 (.960), as did even-paced on ARM64 host 3 (1.036).

Tip CPU in µs/reply and latency in µs; ratios to C/Ritsu/Tokio. Median
rates round to 20,000 replies/s for 20k and paced-64 and 5,000 otherwise.
These are observations, not valid wins. Even against Tokio alone the tip
misses CPU parity on both 64-connection 5k cells.

| Load | CPU | CPU ratios | p50/p99/p99.9 | p99 ratios |
| --- | ---: | --- | --- | --- |
| x64 5k/64 | 11.80 | .876/1.002/1.042 | 20/28.9/41.6 | .938/1.014/1.023 |
| x64 5k/1k | 13.13 | .884/.987/1.024 | 24.5/38/121.6 | .974/1.056/1.254 |
| x64 20k/64 | 11.02 | .946/.980/.996 | 19.1/27.6/269.3 | .938/1.038/1.008 |
| x64 paced-64 | 11.18 | .985/1.029/1.020 | 59.3/147.9/212.4 | .992/1.005/1.003 |
| x64 even-paced | 15.90 | .970/1.119/1.068 | 34.3/60.5/127.1 | 1.060/1.105/.923 |
| x64 blocked | 18.63 | .955/1.500/1.466 | 38.3/139.1/1289.1 | 1.164/.003/.003 |
| ARM64 5k/64 | 8.01 | .989/.988/1.123 | 11.9/16.2/19.9 | 1.006/1.058/1.095 |
| ARM64 5k/1k | 9.09 | .957/.947/1.071 | 14.6/18.8/22.6 | .984/.990/1.034 |
| ARM64 20k/64 | 6.40 | .985/.944/1.025 | 10.1/13.2/17.5 | .964/1.015/1.000 |
| ARM64 paced-64 | 7.27 | 1.007/1.052/1.067 | 35.1/84.1/104.3 | .979/.910/1.067 |
| ARM64 even-paced | 9.95 | .957/.993/1.077 | 18.6/34/42.1 | 1.018/.982/.953 |
| ARM64 blocked | 11.86 | .984/1.283/1.563 | 21.4/57.6/1065.7 | 1.152/.001/.001 |

T, C and U idle medians were zero ms/s on each host. T lone-child p99
was 731/833/731 µs on x64 and 712/713/712 µs on ARM64. Separate probes
reported 499–500 looks and zero calls per 500 starts across watched arms.
Tip socket/timer maxima rounded up were 1.398/.405 ms and 1.378/.022 ms.

### Shutdown timeout

Both **checks** jobs ran x64, regardless of the measurement architecture.
All five native variants passed the drop test and all four busy-CPU variants
completed 300 runtime repetitions per job. The first strict-provenance Miri
pass (nightly `543beefeb`, default features) failed at `runtime.rs:46` in
`dropping_the_runtime_destroys_every_future_once`. That 30-second watchdog
covers creation, 200 spawns, drop, joins and late rejection for **both**
worker counts. It is not a stuck drop. With the limit raised to 3,000 s the
test ends, on nightly Miri for x64 Linux with strict provenance and seed 0:

| Virtual seconds at | 1 worker spawned | dropped | 3 workers start | spawned | dropped | end |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| C (`d65a1fdb`) | 5.2 | 9.5 | 10.7 | 20.4 | 24.1 | 25.5 |
| Tip | 6.4 | 11.0 | 12.1 | 24.1 | 28.0 | 29.4 |

Miri counts executed instructions as time, so the tip does about 15% more
of them here and other seeds pass the limit of 30 s. As after the
[earlier timeout](#why-checks-failed) each worker count now has its own
watchdog, with the same workload and assertions. The whole `runtime` binary
then passes. This is progress in one execution, not a liveness proof.

## Results at 875df8a6

[Linux x64](https://github.com/mkusaka/ritsu/actions/runs/52601357229)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/52601365019),
stable 1.101.0. C = 700 µs (`d65a1fdb`), U = its `@h32` duplicate,
D = deadlines (`c88214fe`), H = deadlines and handoff (`a52aaa0b`).
Five paired rounds in each `baseline-lookout-N/lookout.csv`. Ratios are
medians within host, then across hosts, not ratios of medians. The 5k
singles all returned 5,000 replies/s. Keep even the noisy hosts.

| Host | CPU/reply U/D/H over C, 64 sockets | Same, 1,000 | Blocked p99 µs C/D/H | Lone child p99 µs C/D/H |
| --- | --- | --- | --- | --- |
| x64 1 | 1.005/.976/.873 | .996/.986/.871 | 96.1/120.2/840 | 705/732/732 |
| x64 2 | **1.087**/1.011/.893 | .994/1.009/.918 | 87.1/107.3/644.6 | 712/739/739 |
| x64 3 | .995/.962/.850 | 1.003/.980/.865 | 126.2/146.9/874.7 | 709/740/741 |
| ARM 1 (N1) | **.948**/1.005/.903 | 1.006/.910/.938 | 314.3/484.8/1073 | 752/871/860 |
| ARM 2 (V3) | 1.004/1.038/.912 | .996/1.039/.925 | 34.1/34.2/1455.4 | 702/708/709 |
| ARM 3 (V3) | 1.000/1.046/.918 | .998/1.015/.933 | 31.9/36/1290.4 | 702/709/709 |

The ARM models are from `environment.txt`. The **bold** duplicates alone
break the rule. H also cost 1.044 and 1.039 times Tokio on the 64-socket
singles. Blocked-worker p99 was 96.1 → 840 µs on x64 and 34.1 → 1,290.4 µs
on ARM, still below both references (48–49 ms). This is not the lone-child
probe. In `lookout-counts.md` every watched arm had 499–500 looks and zero
calls in 500 starts. Idle host medians were zero ms/s for C, U, D and H.
The largest socket/timer observations in `rescue.txt` were 4.693/3.320 ms
(rounded up, H only).

<details>
<summary>Traffic medians and paired ratios (descriptive only)</summary>

CPU in µs/reply, latencies in µs. Each ratio triple is to C/Ritsu/Tokio.
5k/64 and 5k/1k are the two singles, 20k is `single-20000-64`. Rates
rounded to the nearest ten replies/s: 20,000 for 20k and `paced-64`,
5,000 otherwise (paired rate ratios round to 1.000).

| Group, load | Arm | CPU | CPU ratios | p50/p99/p99.9 | p99 ratios |
| --- | --- | ---: | --- | --- | --- |
| x64 5k/64 | D | 13.56 | .976/1.113/1.159 | 20.9/31.4/54.7 | .805/.969/.953 |
| x64 5k/64 | H | 12.04 | .873/.996/1.044 | 20.7/32.4/55.2 | .916/1.056/1.044 |
| x64 5k/1k | D | 14.84 | .986/1.119/1.182 | 25/35.2/67.3 | .925/1.000/1.035 |
| x64 5k/1k | H | 13.13 | .871/.989/1.042 | 24.5/36.5/59 | .920/.922/1.048 |
| x64 20k | D | 12.06 | 1.064/1.062/1.109 | 19.4/35.7/53.6 | 1.147/1.026/1.227 |
| x64 20k | H | 10.93 | .955/.972/1.002 | 18.9/32.3/52.4 | .942/.956/1.072 |
| x64 paced-64 | D | 11.28 | .987/1.048/1.030 | 58.8/148.9/234.4 | 1.010/1.012/1.016 |
| x64 paced-64 | H | 11.20 | .980/1.057/1.026 | 59.3/156.8/313.1 | 1.002/1.018/1.020 |
| x64 even-paced | D | 16.41 | .980/1.131/1.083 | 35.7/62/91.8 | 1.036/1.081/.926 |
| x64 even-paced | H | 16.28 | .974/1.129/1.076 | 35.6/62.1/131.1 | 1.018/1.092/.924 |
| x64 blocked | D | 19.23 | .975/1.530/1.492 | 38.6/120.2/1893 | 1.170/.002/.003 |
| x64 blocked | H | 18.76 | .947/1.496/1.445 | 40.6/840/3684 | 6.969/.017/.018 |
| ARM 5k/64 | D | 5.809 | 1.038/1.096/1.183 | 8.4/9.9/11.8 | 1.043/1.054/1.089 |
| ARM 5k/64 | H | 5.058 | .912/.969/1.039 | 8/9.2/11.2 | 1.000/1.000/1.022 |
| ARM 5k/1k | D | 6.394 | 1.015/1.066/1.104 | 10/11.7/13.9 | 1.027/1.018/.911 |
| ARM 5k/1k | H | 5.702 | .933/.945/1.027 | 9.7/11.1/13.9 | .982/.982/.928 |
| ARM 20k | D | 5.316 | 1.079/1.043/1.115 | 8.1/11.5/25.7 | 1.307/1.058/1.299 |
| ARM 20k | H | 4.884 | .984/.952/1.013 | 7.9/12.2/13.2 | 1.023/.989/1.023 |
| ARM paced-64 | D | 4.886 | 1.015/1.090/1.052 | 23.1/61.1/66.6 | 1.020/1.005/1.014 |
| ARM paced-64 | H | 4.819 | .997/1.028/1.024 | 23.4/57.3/65.7 | .975/.951/1.025 |
| ARM even-paced | D | 5.918 | .998/1.074/1.098 | 12/20.5/29.1 | 1.050/1.124/.954 |
| ARM even-paced | H | 5.826 | .996/1.048/1.057 | 11.4/19.2/29.8 | 1.038/1.028/.939 |
| ARM blocked | D | 7.165 | .999/1.399/1.500 | 12.6/36/1806 | 1.137/.001/.001 |
| ARM blocked | H | 7.087 | .988/1.391/1.481 | 12.4/1290.4/3979 | 44.806/.027/.026 |

</details>

## Confirming a stall

The [blocker](../perf/baseline/src/bin/server.rs) alternates a 50 ms
blocking poll with a 50 ms timer. The timer is **queued**, not handed off.
Its enqueue requests a scan within 700 µs. Once the worker takes it, the
queue can be empty. The first awake sample alone cannot authorize shard
assistance. Without another publication the second sample waits **4 ms**.
D's other worker shortens that wait when it queues socket wakes. H can
serve a lone edge directly, without publishing. For example, with the
first scan at 700 µs and a lone peer edge at 1 ms, D can confirm at 1.7 ms,
H at 4.7 ms. Pending edges on the blocked shard cannot shorten their own
wait. This is a delay before observation, not loss of the runnable.

The counts support this explanation, not attribution of every slow reply.
On blocked traffic, H selected .418/.394 direct wakes per reply (x64/ARM).
D → H publisher locks fell from 2.392 → 1.549 and 2.381 → 1.665; scans
fell from .177 → .156 and .187 → .175. Assisted event batches stayed
near .18/.22 per reply and both arms had at most .0002 help moves per
reply in host medians. On 5k/64, D scanned .250 times per reply on both
architectures, H about .050.

**Follow-up, not in those runs.** Request a 700 µs confirmation whenever
an awake worker is not yet classified as stalled. Keep both samples and
the old movable-work retry. No extra lock or alarm on direct delivery;
the lookout can take one extra deadline lock per scan and scan more often
when workers keep moving. A poll with no publication may still wait up to
the slow interval for its **first** sample, before scheduling delays.
`RITSU_CHECK_SEED=188 cargo +stable test --locked -p ritsu-core-proto --test hostile_shuttle -- --exact confirm_a_possible_stall_promptly`
reported `second scan after 4ms` before the change. It now checks ≤700 µs
on the simulated clock. This tests the arming decision, not OS latency.
Repeat the paired screen with the new tip before judging p99 or CPU.

## Why checks failed

Both checks jobs used Linux x64. With nightly `543beefeb`, strict provenance,
seed 0, `--test runtime -- --exact many_tasks_from_inside_and_outside`,
`09c6cba2` and C passed. D was first to exhaust the shared 30 virtual seconds;
H and the tip did too. The tip timed out on seeds 0–15. In a diagnostic
replay at timeout the sleep mask was zero, all four queues held work, no
application timers existed and the scan was due. Turns advanced from
44/37/47/43 to 55/50/55/53; all joins and shutdown finished at 34.42 s.
No socket handoff occurs in this test. Each Miri worker count now gets
its own watchdog, with the same workload and assertions. This is evidence
of progress in that execution, not a liveness proof or a retroactive pass.

## Original experiment

Stage 1 only. Compare the [700 µs socket-fix policy](price-of-help.md)
with deadlines alone and with deadlines plus direct handoff. No shipped change.
A queue round trip should cost one more worker lock; slower empty scans should
save wakeups. Prefer deadlines alone if they achieve the same result. An
untagged wake cannot defer help until the next poll: a wrapper can forward
then block before returning. Even a queue drained immediately may pay to arm.

## Invariants

- During a movable poll retain the runtime's own waker. On `will_wake` in
  the same runtime, store **our** clone, never the caller's. Nested `block_on`
  hides the worker; another Runnable masks the original. A false negative
  just publishes. A waiter on 64-bit targets grows from 16 to 24 bytes.
- Only a worker leaving sleep can consume one such callback alone. The
  ordinary wake transition must issue a Runnable. Under the queue lock,
  require open phase, open queue and no older movable or pinned work.
  Advance the same pinned turn. No more callbacks, drops of user values,
  driver looks or recursive polls. Recheck shutdown and use the common
  budget, scope and Begin path. Abort consumes the same right without polling.
  Timers, batches, helper delivery and the competing wake-slot policy stay queued.
- Start the next 4 ms inspection **before** sampling. A movable enqueue,
  including a steal or visible requeue, shortens it to at most 700 µs before
  user code. Retry while work remains, even if a searcher took the last hint.
  Serialize producers with rest through alarm delivery; recheck the earliest
  scan and assisted timer inside the alarm update. Without movable alarms,
  interrupt the wait. Rest after 50 ms quiet and a second check of sleep,
  turns and queues. Two unchanged observations still enable callback help.

## Decision fixed before CI

Use [paired rules](price-of-help.md#rules-fixed-before-timing) separately on
Ubuntu 24.04 x64 and ARM64, stable 1.101.0. Three hosts each, two server and
two client CPUs, five rotating paired rounds, 500 ms warmup, 10 s paced windows.
Keep raw `lookout.csv`, revisions, environment, failures and every host.
Report CPU µs/reply, replies/s, p50/p99/p99.9, ratios to both references and
control. Discard failed, incomplete, zero-reply or unequal-load rounds and
singles with p99 launch lag >100 µs. Require ≥3 valid matched rounds per host;
median paired ratios per host then median across hosts. Missing data, failed
checks or duplicate/control outside [0.97,1.03] on any host: inconclusive.
Idle after one echo: compare absolute CPU ms/s, duplicate gap ≤0.1, no periodic
scans after settling. No-helper is traffic and idle only, never service.

Reject unless CPU drops **more than 3%** against control on both 5k singles
(64 and 1,000 connections) on both architectures. Require no p99 regression,
no extra idle CPU >0.1 ms/s and [parity](task-core.md#conditions-for-replacing-the-present-core)
within 3% of the better of Ritsu and Tokio on judged cells, including bursts.
Choose per metric and cell by reference round medians then host medians before
reading prototypes. Include single-20000-64, paced-64 and even-paced.
Require untraced rescue p99 ≤1 ms (500 starts/round); invalidate attribution
unless separate `lookout-counts.md` probes have ≥98% looks and ≤2% calls.
Require socket and timer maxima ≤20 ms in `rescue.txt` on the candidate tip.
That test covers only the tip: rerun on a deadline-only tip before choosing it.
No paid scaling run or adoption from this screen.

## Repeat

Preserve the archive commits and use the integrated candidate as the tip.
Eight rounds rotate each of the eight traffic arms through every position.
Budget about 165 minutes per measurement host (102–104 minutes for five
rounds scaled by 8/5; job cap 180). Checks run separately. More rounds
cannot guarantee a valid duplicate: keep every host and the original gates.

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref exp/direct-handoff-2 -f runner="$runner" -f groups='["lookout"]' -f only='.*' \
    -f runtimes=ritsu,tokio,proto-lazy+d65a1fdb,proto-lazy+d65a1fdb@h32,proto-lazy+c88214fe,proto-lazy+a52aaa0b,proto-lazy \
    -f traffic_control=proto-lazy+0a580979 -f workers=2 -f hosts='[1,2,3]' -f rounds=8 -f window=10000 -f checks=true
done
```

## Counts per reply, not timings

C = 700 µs control, D = deadline only, H = both, in dispatch order. On each
revision, macOS arm64, stable 1.101.0, build the unchanged server with
`cargo +stable build --locked --release --manifest-path perf/baseline/Cargo.toml --bin server --features proto-lazy,proto-counters`.
Run `python3 perf/handoff_counts.py`: two workers, 64 sockets, 64-byte echo,
6,400 checked replies after one per socket. One outstanding at 5k or 20k/s,
five per ms, or 64 per batch without gaps. Offered rates, not achieved rates.
Push includes transfers; locks = shared queue / publisher deadline locks.
Alarm = explicit outer set_alarm calls (interrupt fallback here); wakes =
worker wait returns / outer returns. Switches = server `pti_csw`. H adds
one original clone per poll. Direct is selections per reply.

| Load | Arm | Push | Locks | Scans | Alarm | Wakes | Switches | Direct |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 5k | C | 1 | 6.0055 / 0 | .2313 | 0 | 2.0027 / .2313 | 2.5452 | 0 |
| 5k | D | 1 | 6.0169 / 2 | .2430 | .2428 | 2.0080 / .4858 | 3.0114 | 0 |
| 5k | H | 0 | 5.0134 / 0 | .0448 | 0 | 2.0067 / .0448 | 2.4764 | 1 |
| 20k | C | 1 | 5.9808 / 0 | .0628 | 0 | 1.9903 / .0628 | 2.2148 | 0 |
| 20k | D | 1 | 5.9981 / 2 | .0619 | .0620 | 1.9991 / .1239 | 2.5502 | 0 |
| 20k | H | 0 | 4.9997 / 0 | .0112 | 0 | 1.9998 / .0112 | 2.5939 | 1 |
| Five | C | 1.1087 | 4.9200 / 0 | .2139 | 0 | 1.2731 / .2153 | 1.9994 | 0 |
| Five | D | 1.1172 | 5.1286 / 2.2344 | .1988 | .1989 | 1.3297 / .3977 | 1.6270 | 0 |
| Five | H | .8058 | 4.8152 / 1.6116 | .1697 | .1691 | 1.3414 / .3387 | 1.5650 | .3002 |
| Busy | C | 1.1719 | 4.0392 / 0 | .0130 | 0 | .8634 / .0130 | .7183 | 0 |
| Busy | D | 1.1614 | 4.0211 / 2.2028 | .0127 | .0075 | .8314 / .0202 | .7334 | 0 |
| Busy | H | .8978 | 3.8302 / 1.6491 | .0108 | .0058 | .8911 / .0166 | .8244 | .2677 |

Separate count-only replay of H with confirmation, same commands and
columns (not paired with the earlier counts):

| Load | Arm | Push | Locks | Scans | Alarm | Wakes | Switches | Direct |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 5k | H + confirmation | .0006 | 4.9769 / .0013 | .0434 | .0003 | 1.9881 / .0441 | 2.3169 | .9995 |
| 20k | H + confirmation | .0041 | 4.9670 / .0081 | .0150 | .0020 | 1.9814 / .0180 | 2.2250 | .9964 |
| Five | H + confirmation | .7303 | 4.5900 / 1.4581 | .1380 | .1172 | 1.3139 / .2533 | 1.4595 | .3595 |
| Busy | H + confirmation | 1.0222 | 3.0741 / 1.8522 | .0120 | .0056 | .4886 / .0177 | .4537 | .1469 |

D did not remove fast scans on singles. H skipped every single enqueue but
only 30% of burst callbacks. Its extra locks and interrupts could cost more.
Loom models the task right and alarm recheck; omitting the phase or deadline
recheck fails. Shuttle tests late injection, forwarding, nesting, FIFO, abort
and close (188, 189, 724, 20816008180, 190–199). Neither proves scheduler
progress or OS service; no new executable proof. Roll back to C if rejected.
