# Joined queues, echo cuts, connection memory and TLS idle screens

**Keep the defaults and do not book the paid core run.** Neither architecture
qualified the joined queue-depth calibration, and both missed the series-help
limit. The echo cuts preserved the ARM64 rest burst but did not pass the ARM64
screen. The completed memory jobs returned native objects, but are not a
replacement memory pass. The TLS logs support the ARM64 warm timing result
only; they do not establish the two-architecture adoption gate.

## Fixed-criteria table

Runs (stable 1.101.0): joined [x64 52845460970][join-x64] and its
[ARM64 twin 52845447895][join-arm]; echo [ARM64 52865835350][echo-arm];
connection memory [ARM64 52845615067][memory-arm]; TLS idle
[ARM64 52875097690][tls-arm]. Slash-separated host results are in host order;
for traffic, the entries are medians of same-host, same-round ratios, not
ratios of separately aggregated medians. The traffic verdict uses the median
across hosts except for service, where a host breach requires a repeat.
`C/P/T` = candidate/present/Tokio.

| Condition | Fixed limit | x64 hosts | ARM64 hosts | Verdict |
| --- | --- | --- | --- | --- |
| Joined depth, 166 and 250 connections | ≥3 common rounds on each of 3 hosts; duplicate CPU/p99/rate within 3%; C/best CPU and p99 ≤1.03, rate ≥0.98 | 0/0/0 valid at both depths | 166: 2/0/2 valid; 250: 4/7/2, host 2 fails duplicate | No verdict at either depth. No calibrated 8/12-worker replay (530/357 µs limits not judged). |
| Joined singles, 5,000/s at 64 and 1,000 connections | C/best CPU ≤1.03; rate ±1%, lag ≤100 µs, duplicate CPU within 3%; ordinary p99 ≤1.03 of adaptive and lazy | CPU/T: 64 = 1.010/1.016/1.010; 1,000 = 0.996/1.000/1.023 | 64: host 2 excluded; 1,000: all three hosts excluded for duplicate CPU | x64 CPU passes both; p99 vs adaptive misses at 64 and 1,000 (medians 1.083 and 1.0344). ARM64 no verdict. |
| Joined even-paced / paced-64 | Same light CPU and ordinary traffic limits | CPU/P: even 1.028/0.991/0.978; paced 1.018/0.979/0.965 | Even: host 3 excluded; paced CPU/P 1.040/0.997/1.021 (8/8/7 rounds) | x64 passes on host medians. ARM64 even: no verdict; paced CPU passes but p99/lazy misses (median 1.143). |
| Joined busy worker / mixed blocked worker | CPU/p99 ≤1.03 of adaptive; rate ≥0.98; ordinary p99 also ≤1.03 of lazy | Busy p99/adaptive 1.873/1.870/2.236; mixed CPU/adaptive 1.178/1.113/1.140 | Busy p99/adaptive 0.942/0.950/1.035; mixed CPU/adaptive 1.090/1.063/1.095 | Busy x64 misses, ARM64 passes on host medians. Mixed misses CPU on both. Mixed p99 is not help latency. |
| Joined first / series help | First p99 ≤12 ms; series p99/lazy ≤2.00; attribution ≥98% in expected path | First ms 11.127/11.113/11.119; series 2.087/2.042/2.051× | First ms 11.180/11.178/11.190; series 2.215/2.149/2.216× | First passes measured limit; series misses on all six hosts; repeat before a final service verdict. |
| Echo `rest-burst-64` | 80/s ±1%, launch p99 ≤100 µs, near fraction ≥75%, C/unchanged CPU and p99 ≤1.03 | Not supplied | Pairs 6/8/8; CPU 0.969/1.007/0.999, p99 0.978/1.000/1.002 | ARM64 cell passes after two exclusions. No x64 verdict. |
| Echo ordinary traffic | C/unchanged and C/adaptive CPU/p99 ≤1.03 and rate ≥0.98; p99/lazy ≤1.03; light CPU/best ≤1.03; duplicate all three within 3% | Not supplied | Closed-64 passes; even-paced CPU/P 1.031/1.076/1.104; single-5000-64 CPU/T 0.991/1.039/1.070. Six other cells lose hosts to duplicate drift. | ARM64 misses both qualified light CPU rows; six cells have no verdict. No x64 verdict. |
| Echo first / series help | Same 12 ms / 2.00× and attribution limits as joined | Not supplied | First ms 11.305/11.229/11.213; series 2.045/2.057/2.119× | ARM64 first passes measured limit; series misses on every host; repeat before a final service verdict. |
| Idle and all-stopped service | Zero settled-idle looks and worker patrols; native sockets/timers ≤20 ms with all workers blocked | No such observations in supplied CSVs | No such observations in supplied CSVs | No verdict from these artifacts; separate native checks and joined proof obligations remain. |
| Connection census, idle/warm H1, HTTPS, H2, WS | 0/1,000/5,000; 2 and 8 workers; five rounds × two drains; report slopes, peaks and >10% costs vs present; native counts return | Not supplied | Hosts 1–2 at both widths; host 3 absent. All 1,440 drains reconcile; heap and RSS slope ratios C/P <1 across completed host cells. | Cleanup passes on completed jobs; no verdict for the full memory row, trivial-task ≤256 B or bounded-overload RSS ≤1 MiB. |
| TLS idle warm: small, 16 KiB, download, upload, fragmented | Six rounds, ≥3/4 hosts **per cell per arch** with C/control CPU and p99 ≤1.03 and copy/control CPU 0.97–1.03 | Not supplied | Logged rounds: 3/4, 4/4, 4/4, 4/4, 3/4 respectively; no CSV artifact | ARM64 numeric limit met in logs; no CSV-backed or two-architecture adoption verdict. |

## Joined queues: exclusions and tails

Apply the [pre-run join rules](shard-lookout.md#screen-fixed-before-timing-on-x64-and-arm64)
and [adaptive comparison](adaptive-lookout.md#screen-fixed-before-measurement)
at `774c1042`. Both runs have the three expected host CSVs and matching
revision/toolchain metadata. `perf/busy_tail.py --shards --depth` stops at
x64 host 1, 250 connections, zero common rounds. The full exclusions below
use zero-based round numbers and require all six arms in a pair. At both x64
depths all rounds on every host exceed the client cap in at least one arm;
host 3 at 250 also fails drift in round 2. ARM64 exclusions:

- 166: host 1, round 0 drift and 1/3/5/6/7 client; host 2, round 0 drift and
  1–7 client; host 3, round 0 drift/client and 1/4/5/6/7 client.
- 250: host 1, rounds 1/3/4/5 client; host 2, round 7 client and the host's
  remaining duplicate CPU/p99/rate are 1.066/1.046/0.940; host 3, round 0
  drift/client, 2 drift and 1/5/6/7 client. ARM64 host 1 alone qualifies at
  250; C/P p99/rate there are 0.841/1.148 (four pairs), not an architecture verdict.
- ARM64 `paced-64` host 3 round 0 fails rate. ARM64 duplicate CPU exclusions:
  `even-paced` host 3 (1.033), `single-5000` hosts 1/2/3
  (0.936/0.968/1.032), and `single-5000-64` host 2 (1.041).
  The single-arrival writer rejects lag >100 µs before emitting that arm's
  row; this revision does not emit the individual lag values for those cells.

For context only, pairing all depth rounds **without validity filtering**
produces C/P p99 and rate ranges of 0.90–0.94 and 1.08–1.09 on x64 at both
depths, versus 0.87–0.99 and 1.10–1.17 on ARM64 at 166, and 0.80–0.91 and
1.11–1.16 on ARM64 at 250. These ranges are not evidence for the gate;
throughput comparisons to present also do not establish parity with Tokio.
In the separate busy-worker cell, C/P p99 is 1.186/1.204/1.307 and
1.013/1.039/0.983 (x64 and ARM64); T/P is 0.573/0.480/0.545 and
0.534/0.665/0.621. Mixed blocked C/P p99 is 0.023/0.022/0.022 and
0.024/0.024/0.026, respectively. Series p99.9 in ms is
2.719/2.355/2.166 on x64 and 5.669/2.660/3.384 on ARM64. First-help p99.9
is 11.176/11.153/11.148 and 11.361/11.300/11.260. Both split cells have
eight pairs per host and pass the separate call/patrol attribution check.
None replaces the bigger-worker, setup or correctness conditions in
[the replacement gate](task-core.md#conditions-for-replacing-the-present-core).

## Echo cuts: a failed job is not a blanket exclusion

Use the [echo rules](echo-cost.md#criteria-fixed-before-counting) and the
reader at `41591ce1`. The unchanged joined arm is `c33085b0`. The full
reader returns exit 2 because x64 metadata is missing. On ARM64 host 1 the
job log and missing candidate rows agree: `rest-burst-64` rounds 4 and 7
were late (102.7 and 101.1 µs at p99). The remaining six matched rounds
qualify; do not throw out host 1's valid cells, or impute the two rows. Eight
pairs per host remain in all other cells before duplicate filtering. The
six cells without an ARM64 verdict lose these hosts (duplicate outside 3%):

- `blocked-worker` host 1 (p99 1.0334); `busy-worker` hosts 2 and 3 (p99
  0.9304 and 0.9422); `paced-64` host 2 (CPU 1.0556).
- `single-20000` hosts 1/2/3 (p99 1.0461/0.9464/0.9579, host 3 CPU
  0.9644); `single-20000-64` host 3 (CPU 0.9530);
  `single-5000` hosts 2 and 3 (CPU 0.9445 and 1.0337).

On the four qualified traffic cells, C/unchanged host-median p99.9 ratios
are 0.848/0.976/1.150 (closed), 0.963/1.009/0.971 (even-paced),
0.964/0.925/1.001 (single-5000-64), and 1.110/1.117/0.937 (rest).
These are diagnostics, not p99 verdicts. Both attributed help cells have
eight common rounds per host. First p99.9 is 13.146/12.775/12.731 ms;
series p99.9 is 2.234/2.230/2.246 ms. No default change follows from counts
or from the qualified rest cell.

## Connection memory: cleanup and retention are different

Use [row 5 and its census procedure at `9aa46c59`][memory-rules]. The
candidate built in all four artifacts is `5fc67d48`, not the workflow
revision `9aa46c59`. `memory.jsonl` is the raw artifact (not a CSV); all
5,040 rows were checked and the 192 reported host slopes recomputed from
matched round, cycle and endpoint. Both drains return all connection sockets,
tasks, timers and charges; total descriptors return to the warmed empty count.

For each host/worker pair, split idle from warm and 0→1,000 from
1,000→5,000. The following ranges summarize those separate host medians,
not a pooled slope. Candidate requested heap/RSS bytes per additional
connection: H1 7,846–8,171 / 8,067–8,485; HTTPS 34,765–35,194 /
31,441–32,623; H2 35,890–40,143 / 28,203–32,397; WS 6,597–6,794 /
6,737–7,008. In the same rounds the C/P requested-heap ratios span
0.912–0.922 (H1), 0.979–0.981 (HTTPS), 0.976–0.979 (H2), and 0.899–0.908
(WS); C/T spans 0.278–0.286, 1.038–1.043, 0.886–0.897, and 0.046–0.048.
C/P RSS slopes span 0.897–0.998 across all cells. No >10% candidate slope
cost versus present appeared. These protocol cohorts do not measure a
trivial idle task or build a universal byte budget.

Candidate peak RSS across the four jobs was 187.5 MiB. The second quiet
drain reached 49.6–52.6 MiB above the first in the worst HTTPS 5,000 cases
(host 1/w2 round 4, host 1/w8 round 3, host 2/w2 round 3, host 2/w8 round 4), while
the largest candidate live-heap increase in any second drain was 18,816 B.
RSS did not return to its first-drain value. That is compatible with
allocator retention, not proof of its cause. The +1 MiB gate is for the
**bounded overload** fixture; it cannot pass or fail from this census. Do
not report a leak or declare memory approved. Host 3 at both widths and the
separate bounded-overload and trivial-task checks remain open.

## TLS idle: log evidence is narrower than adoption evidence

The [fixed rules](tls-idle.md#screen-fixed-before-counting) remain unchanged.
All four ARM64 jobs succeeded at `3cc34dd7`; `gh run download` found no
artifacts and the artifacts API reported zero. The workflow only uploads
artifacts for `h2-native`. Independently pairing the log's six raw
CPU/p99 rounds per cell per host reproduced all 40 printed host median
pairs. This is log evidence, not a CSV-backed verdict. CPU and copy/control
CPU qualify on all four hosts in all five cells. The two p99 misses are
small/host 3 (1.1050) and fragmented/host 1 (1.0333); keep both as misses,
not invalid rounds. The other three hosts meet both limits in each of those
cells. All four meet both limits for the other three cells. There is no x64
twin in this evidence. Setup, first promotion, post-bulk retention and
blocked-worker help are outside this warm pipe comparison; keep the default.

## First replacement candidate `74337928` on x64: no row passes

Runs of 2026-12-31: [52963245034](https://github.com/mkusaka/ritsu/actions/runs/52963245034), [52963249421](https://github.com/mkusaka/ritsu/actions/runs/52963249421), [52963253697](https://github.com/mkusaka/ritsu/actions/runs/52963253697), [52963257733](https://github.com/mkusaka/ritsu/actions/runs/52963257733), [52963262490](https://github.com/mkusaka/ritsu/actions/runs/52963262490), [52963267067](https://github.com/mkusaka/ritsu/actions/runs/52963267067),
[52963271180](https://github.com/mkusaka/ritsu/actions/runs/52963271180), [52963275396](https://github.com/mkusaka/ritsu/actions/runs/52963275396), [52963279877](https://github.com/mkusaka/ritsu/actions/runs/52963279877), [52963284169](https://github.com/mkusaka/ritsu/actions/runs/52963284169), [52963296886](https://github.com/mkusaka/ritsu/actions/runs/52963296886). Three hosts, two workers unless
stated, shared and own queues as two candidates, judged with the script and the rules of that revision. There were
no ARM64 runs, paid cells, reviews or soak files, so only a row with a miss is decided. The runs 52963289756,
52963301457 and 52963306523 were cancelled and left no memory census of the shared layout and no overload census.

| Row | Shared | Own |
| --- | --- | --- |
| Condition 2, CPU for each reply | **miss** | **miss** |
| Depth, 125 connections: host 2 against Tokio, limits 1.03 and 0.98 | **miss**: CPU 1.042, rate 0.960 | **miss**: CPU 1.039, rate 0.962 |
| Tail: block and spike | pass | pass |
| Tail: busy, one | unqualified, 0 and 1 of 3 hosts | the same |
| First burst after rest | unqualified, 2 of 3 hosts | the same |
| Quota: half a CPU | pass | pass |
| Quota: one CPU, limit 1.10 | unqualified, 2 of 3 hosts; p99 **20.4 and 23.5 times** present | unqualified, 2 of 3; **8.5 and 9.6 times** |
| Memory census | cancelled | all 24 cells pass; heap and overload missing |
| Quiet idle | pass | pass |
| Overload by arrivals | void, because a control arm was void | pass |
| Lifecycle | cells pass, review missing | the same |
| Protocols, 60 cells | 3 pass, none misses, 57 unqualified | 2 pass, none misses, 58 unqualified |
| Earlier confirmation: p99 of series | pass | pass |

**Condition 2 missed under a rule that compares machines.** One reference was used for all hosts, and Tokio alone needed
10.2, 14.3 and 20.0 µs for each reply on the three. Against the better control on the same host (limit 1.03, not the rule of that run, so
no verdict):

| Cell | Shared, hosts 1 / 2 / 3 | Own, hosts 1 / 2 / 3 |
| --- | --- | --- |
| `burst-5000` | 0.992 / 0.999 / 1.012 | 1.055 / 0.997 / 0.963 |
| `burst-5000-64` | 1.045 / 1.009 / 1.048 | 1.073 / 0.971 / 0.974 |
| `single-5000` | 1.007 / 0.986 / 1.009 | 1.049 / 0.993 / 1.027 |
| `single-5000-64`, one host | 1.018 | 1.036 |

The [rule of the free runners](task-core-swap-checks.md#rule-of-the-free-runners) replaces it for later runs. The miss of `burst-5000-64` led to
[one call after a delivery](task-core-prototype.md#the-look-before-a-sleep), and one CPU to
[the extra system call](one-cpu-tail.md#cause-and-a-system-call-that-repairs-it).

Warnings without a verdict:

- The p99 of the closed 1 MiB upload over WebSocket and TLS was 1.63 and 1.38 times present with shared queues and 1.75 and 1.81 with own ones, and
  1.22 over WebSocket with own queues on one host. See [short reads](task-core-prototype.md#short-reads-of-a-bulk-upload).
- CPU beside a blocked worker with own queues was 1.14 to 1.21 of present, with a diagnostic limit of 1.10.
- Reported only, against present: ping-pong of two workers 2.0 to 2.7, eight channels to one 1.15 to 1.24, `spawn-local-1` 1.08 to 1.20.

[join-x64]: https://github.com/mkusaka/ritsu/actions/runs/52845460970
[join-arm]: https://github.com/mkusaka/ritsu/actions/runs/52845447895
[echo-arm]: https://github.com/mkusaka/ritsu/actions/runs/52865835350
[memory-arm]: https://github.com/mkusaka/ritsu/actions/runs/52845615067
[tls-arm]: https://github.com/mkusaka/ritsu/actions/runs/52875097690
[memory-rules]: https://github.com/mkusaka/ritsu/blob/9aa46c5975b61e178e979793c200b2ac63afc6d9c9729f05192f30d32011cf60/docs/task-core-swap-checks.md#connection-census-and-overload
