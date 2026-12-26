# Targeted thief notification

The opt-in stealing runtime publishes movable work to the owner and
notifies at most one eligible peer per submission. Explicitly pinned
submissions still go only to the owner. With two workers there is only
one peer, so both sides use direct discovery without maintaining bitmaps.

## Protocol and assumptions

- A movable count under the inbox lock tracks transitions between zero
  and nonzero stealable jobs. Those edges set and clear a work bit.
  Owner claims and transfers both update that count.
- An open worker with an empty inbox and spare capacity registers its
  root waker and sets an idle bit before looking for work. Idle means
  eligible to rescan, not necessarily parked. Capacity release from a
  full inbox also triggers a rescan.
- A submitter sets the work bit before reading idle bits. A worker sets
  the idle bit before reading work bits. Both publication paths include
  an explicit sequentially consistent fence. The submitter atomically
  claims a peer bit before taking its waiter and releases locks before
  waking it. Competing submissions can recruit separate workers.
- Bitmaps are discovery hints. A stale source cannot transfer work without
  passing the two-inbox checks in ascending lock order. The global order
  of the locks and the existing reservation protocol are unchanged.
  Closing an owner clears its hints. An already-claimed hint can yield no
  waiter if another wake or shutdown intervened.

An empty scan reads one word per machine-word group of workers. A busy
scan can still visit every advertised victim. Each victim can require
a linear search past pinned entries. Hints favor low bits in each word.
This does not establish fairness or an upper bound on response time.
A delayed notifier or a worker blocked inside a poll can postpone theft.
The owner retains its own wake independently of all thief notifications.

[The Loom checks](../crates/ritsu/loom/tests/fanout.rs) cover one work bit
racing one registration, then competing publishers with two initially
eligible peers. They assume a successful idle claim discharges a wake
obligation. They do not model arbitrary worker counts, close or repeated
transfers. Loom weakens sequentially consistent accesses, so the code and
model use explicit fences. The [runtime tests](../crates/ritsu/tests/runtime.rs)
exercise saturated workers, blocked owners and recruitment of all peers.

## Measurement

Run on Linux with nine allowed CPUs.

```sh
cargo +stable build --locked --release -p ritsu --example fanout
taskset -c 0-8 target/release/examples/fanout
```

The test runs 12 batches of 512 immediately ready jobs per sample with
one producer. Balanced uses rotating placement. Skew always prefers worker
zero. All tasks are movable. Submission time includes producing a vector of
handles. Total time also includes joins in order and output validation.
Each run discards a warmup for each workload, alternates workload order and
records ten samples. Both executables use Rust 1.101.0 in release mode and
the same harness. The earlier runtime broadcasts to all peers. The coordinator
and workers share the same CPU mask on an AMD EPYC 9V74 host. The OS can
migrate them and other work shares the host. These are exploratory timings.

Run order was baseline, targeted, targeted, baseline. Each number is a
median over 20 samples in milliseconds for 6,144 jobs.

| Workers | Workload | Baseline submit | Targeted submit | Baseline total | Targeted total |
| ---: | --- | ---: | ---: | ---: | ---: |
| 2 | balanced | 19.43 | 18.27 | 20.11 | 19.17 |
| 2 | skew | 20.42 | 20.11 | 21.60 | 21.48 |
| 4 | balanced | 116.19 | 52.57 | 117.05 | 53.61 |
| 4 | skew | 125.15 | 56.25 | 125.94 | 57.18 |
| 8 | balanced | 225.19 | 53.64 | 226.10 | 54.46 |
| 8 | skew | 226.63 | 53.69 | 227.58 | 54.51 |

The two-worker policy has the same direct peer fanout in both builds.
Variation there illustrates the sensitivity to scheduling. Earlier
exploratory timings also varied strongly with host load. Avoid inferring
a general speedup from these results. Compare under isolated CPUs before
adopting timing thresholds.

<details>
<summary>Raw samples in nanoseconds</summary>

```csv
run,version,workers,sample,workload,tasks,submit_ns,total_ns
1,baseline,2,1,balanced,6144,14694306,15410546
1,baseline,2,1,skew,6144,17284448,17988779
1,baseline,2,2,skew,6144,16983505,17670191
1,baseline,2,2,balanced,6144,18276392,19049097
1,baseline,2,3,balanced,6144,19083411,19757795
1,baseline,2,3,skew,6144,22072270,22743112
1,baseline,2,4,skew,6144,15107577,15890849
1,baseline,2,4,balanced,6144,19778936,20459633
1,baseline,2,5,balanced,6144,20219389,20913536
1,baseline,2,5,skew,6144,26200560,26842789
1,baseline,2,6,skew,6144,17706415,18400690
1,baseline,2,6,balanced,6144,14341393,15083463
1,baseline,2,7,balanced,6144,11269038,12017514
1,baseline,2,7,skew,6144,11420556,14940497
1,baseline,2,8,skew,6144,22064621,22750242
1,baseline,2,8,balanced,6144,12008131,12766963
1,baseline,2,9,balanced,6144,15335554,16043099
1,baseline,2,9,skew,6144,23351660,24021358
1,baseline,2,10,skew,6144,23654735,24340158
1,baseline,2,10,balanced,6144,14247925,15585419
1,baseline,4,1,balanced,6144,88108192,88701357
1,baseline,4,1,skew,6144,96875041,97500974
1,baseline,4,2,skew,6144,104062719,104664897
1,baseline,4,2,balanced,6144,101177602,102052280
1,baseline,4,3,balanced,6144,114086536,114945750
1,baseline,4,3,skew,6144,132560613,133437527
1,baseline,4,4,skew,6144,135876938,136734750
1,baseline,4,4,balanced,6144,122507091,123411093
1,baseline,4,5,balanced,6144,127300160,128246036
1,baseline,4,5,skew,6144,123586231,124393087
1,baseline,4,6,skew,6144,125653081,126376350
1,baseline,4,6,balanced,6144,118696349,120005543
1,baseline,4,7,balanced,6144,109799256,110794386
1,baseline,4,7,skew,6144,126993773,127830452
1,baseline,4,8,skew,6144,129226169,130045943
1,baseline,4,8,balanced,6144,119682799,120548041
1,baseline,4,9,balanced,6144,106157940,106992158
1,baseline,4,9,skew,6144,111451470,112325026
1,baseline,4,10,skew,6144,131407150,132194186
1,baseline,4,10,balanced,6144,103499736,104332731
1,baseline,8,1,balanced,6144,221705246,222528278
1,baseline,8,1,skew,6144,232477867,233200544
1,baseline,8,2,skew,6144,275618184,276772113
1,baseline,8,2,balanced,6144,273338035,274392373
1,baseline,8,3,balanced,6144,243492505,244536118
1,baseline,8,3,skew,6144,277438475,278518092
1,baseline,8,4,skew,6144,222047569,223073875
1,baseline,8,4,balanced,6144,250714110,251752065
1,baseline,8,5,balanced,6144,237977369,238969413
1,baseline,8,5,skew,6144,227947543,228976356
1,baseline,8,6,skew,6144,227954479,228919423
1,baseline,8,6,balanced,6144,191319035,192034804
1,baseline,8,7,balanced,6144,230510175,231316870
1,baseline,8,7,skew,6144,214023087,214790315
1,baseline,8,8,skew,6144,207536004,208268088
1,baseline,8,8,balanced,6144,221899765,222701302
1,baseline,8,9,balanced,6144,192508856,193203724
1,baseline,8,9,skew,6144,211233377,212053732
1,baseline,8,10,skew,6144,197981073,198732594
1,baseline,8,10,balanced,6144,204483386,205268950
2,targeted,2,1,balanced,6144,12232320,13916125
2,targeted,2,1,skew,6144,14898964,16077820
2,targeted,2,2,skew,6144,22802473,23820075
2,targeted,2,2,balanced,6144,17589736,19019231
2,targeted,2,3,balanced,6144,19252242,20717430
2,targeted,2,3,skew,6144,21671206,22705395
2,targeted,2,4,skew,6144,19167136,20263496
2,targeted,2,4,balanced,6144,18828163,20343677
2,targeted,2,5,balanced,6144,17555418,18982656
2,targeted,2,5,skew,6144,22055377,23177457
2,targeted,2,6,skew,6144,16681902,17991914
2,targeted,2,6,balanced,6144,17100631,18766541
2,targeted,2,7,balanced,6144,15939201,17462757
2,targeted,2,7,skew,6144,13107175,14210658
2,targeted,2,8,skew,6144,17879465,19295498
2,targeted,2,8,balanced,6144,17602698,19121486
2,targeted,2,9,balanced,6144,16852729,18329964
2,targeted,2,9,skew,6144,12732439,13935823
2,targeted,2,10,skew,6144,14996904,16184071
2,targeted,2,10,balanced,6144,16160745,17700826
2,targeted,4,1,balanced,6144,39047733,39693097
2,targeted,4,1,skew,6144,47572135,48172911
2,targeted,4,2,skew,6144,47255109,47841942
2,targeted,4,2,balanced,6144,37988217,38708903
2,targeted,4,3,balanced,6144,41804853,42605920
2,targeted,4,3,skew,6144,35681785,36347267
2,targeted,4,4,skew,6144,31889045,32527134
2,targeted,4,4,balanced,6144,38096291,38748246
2,targeted,4,5,balanced,6144,38449476,39135018
2,targeted,4,5,skew,6144,40082519,40736010
2,targeted,4,6,skew,6144,44867012,45567299
2,targeted,4,6,balanced,6144,49254268,49956026
2,targeted,4,7,balanced,6144,51066715,51837355
2,targeted,4,7,skew,6144,39619738,40298161
2,targeted,4,8,skew,6144,32838560,33521741
2,targeted,4,8,balanced,6144,36386757,37126263
2,targeted,4,9,balanced,6144,37100804,37924504
2,targeted,4,9,skew,6144,56926322,57592144
2,targeted,4,10,skew,6144,40483289,41117024
2,targeted,4,10,balanced,6144,37450388,38144051
2,targeted,8,1,balanced,6144,56391036,57169478
2,targeted,8,1,skew,6144,55777663,56367028
2,targeted,8,2,skew,6144,46775411,47381001
2,targeted,8,2,balanced,6144,44583556,45260988
2,targeted,8,3,balanced,6144,47710951,48403116
2,targeted,8,3,skew,6144,56774481,57411572
2,targeted,8,4,skew,6144,53481554,54533296
2,targeted,8,4,balanced,6144,49011406,50074609
2,targeted,8,5,balanced,6144,49293675,50381842
2,targeted,8,5,skew,6144,51037199,51869744
2,targeted,8,6,skew,6144,50097114,50797578
2,targeted,8,6,balanced,6144,47952541,48646186
2,targeted,8,7,balanced,6144,55409566,56220418
2,targeted,8,7,skew,6144,51508941,52077917
2,targeted,8,8,skew,6144,53900715,54493056
2,targeted,8,8,balanced,6144,54490365,55239755
2,targeted,8,9,balanced,6144,47249005,47887664
2,targeted,8,9,skew,6144,55916780,56501542
2,targeted,8,10,skew,6144,44007190,44765561
2,targeted,8,10,balanced,6144,46734626,47377375
3,targeted,2,1,balanced,6144,18084002,18892072
3,targeted,2,1,skew,6144,22563084,23256026
3,targeted,2,2,skew,6144,18081047,18811841
3,targeted,2,2,balanced,6144,18453061,19216951
3,targeted,2,3,balanced,6144,27852049,28951175
3,targeted,2,3,skew,6144,42294968,43530339
3,targeted,2,4,skew,6144,49007021,50233629
3,targeted,2,4,balanced,6144,34433596,36358224
3,targeted,2,5,balanced,6144,18492690,20487906
3,targeted,2,5,skew,6144,10487469,11981021
3,targeted,2,6,skew,6144,13419738,15032076
3,targeted,2,6,balanced,6144,16826861,18414202
3,targeted,2,7,balanced,6144,31584443,33131264
3,targeted,2,7,skew,6144,36638656,37947339
3,targeted,2,8,skew,6144,23055423,24586069
3,targeted,2,8,balanced,6144,23273062,24965572
3,targeted,2,9,balanced,6144,27321830,29046790
3,targeted,2,9,skew,6144,22508350,24066137
3,targeted,2,10,skew,6144,21056292,22766478
3,targeted,2,10,balanced,6144,20849389,22759889
3,targeted,4,1,balanced,6144,54856364,56158145
3,targeted,4,1,skew,6144,67941495,68905759
3,targeted,4,2,skew,6144,66789113,67747695
3,targeted,4,2,balanced,6144,56182491,57514627
3,targeted,4,3,balanced,6144,56821287,58205449
3,targeted,4,3,skew,6144,70617297,71705036
3,targeted,4,4,skew,6144,55574905,56757957
3,targeted,4,4,balanced,6144,54603053,55846986
3,targeted,4,5,balanced,6144,55112649,56457645
3,targeted,4,5,skew,6144,69342599,70184265
3,targeted,4,6,skew,6144,69116756,70094860
3,targeted,4,6,balanced,6144,57025732,58312970
3,targeted,4,7,balanced,6144,54068095,55391349
3,targeted,4,7,skew,6144,66772625,67762255
3,targeted,4,8,skew,6144,69559541,71096219
3,targeted,4,8,balanced,6144,59648410,61037696
3,targeted,4,9,balanced,6144,56100506,57386584
3,targeted,4,9,skew,6144,69883112,70720703
3,targeted,4,10,skew,6144,76451486,77361978
3,targeted,4,10,balanced,6144,57237955,58903555
3,targeted,8,1,balanced,6144,61188709,62018278
3,targeted,8,1,skew,6144,68741240,69549979
3,targeted,8,2,skew,6144,64942961,65827705
3,targeted,8,2,balanced,6144,60068487,60954420
3,targeted,8,3,balanced,6144,65475038,66473134
3,targeted,8,3,skew,6144,60626526,61365098
3,targeted,8,4,skew,6144,51011011,51618655
3,targeted,8,4,balanced,6144,45761684,46463009
3,targeted,8,5,balanced,6144,53531437,54365974
3,targeted,8,5,skew,6144,43114893,43782219
3,targeted,8,6,skew,6144,52246003,52950725
3,targeted,8,6,balanced,6144,53426854,54240027
3,targeted,8,7,balanced,6144,53744422,54562463
3,targeted,8,7,skew,6144,43575042,44390130
3,targeted,8,8,skew,6144,69150679,70445369
3,targeted,8,8,balanced,6144,61442629,62816388
3,targeted,8,9,balanced,6144,65435228,66739482
3,targeted,8,9,skew,6144,70686784,71634561
3,targeted,8,10,skew,6144,70026717,70943279
3,targeted,8,10,balanced,6144,55699187,57058002
4,baseline,2,1,balanced,6144,29460383,31060579
4,baseline,2,1,skew,6144,25582608,26971751
4,baseline,2,2,skew,6144,21491014,22860607
4,baseline,2,2,balanced,6144,30551854,32147037
4,baseline,2,3,balanced,6144,34317996,36374525
4,baseline,2,3,skew,6144,35678046,37094740
4,baseline,2,4,skew,6144,15447028,17102413
4,baseline,2,4,balanced,6144,27809661,29336984
4,baseline,2,5,balanced,6144,26145697,27662611
4,baseline,2,5,skew,6144,37264737,38423301
4,baseline,2,6,skew,6144,31079910,32089750
4,baseline,2,6,balanced,6144,26312433,27477468
4,baseline,2,7,balanced,6144,17767607,18968945
4,baseline,2,7,skew,6144,18958978,20107269
4,baseline,2,8,skew,6144,16680759,18064693
4,baseline,2,8,balanced,6144,21633789,22806806
4,baseline,2,9,balanced,6144,21451426,22591112
4,baseline,2,9,skew,6144,19356560,20459922
4,baseline,2,10,skew,6144,18612219,19743862
4,baseline,2,10,balanced,6144,12863667,14038608
4,baseline,4,1,balanced,6144,120153284,121097857
4,baseline,4,1,skew,6144,131626513,132392296
4,baseline,4,2,skew,6144,124524797,125307845
4,baseline,4,2,balanced,6144,100527734,101411267
4,baseline,4,3,balanced,6144,101708398,102477363
4,baseline,4,3,skew,6144,116992851,117755072
4,baseline,4,4,skew,6144,129043595,129802175
4,baseline,4,4,balanced,6144,122077467,123044164
4,baseline,4,5,balanced,6144,103109342,103917519
4,baseline,4,5,skew,6144,118906616,119631766
4,baseline,4,6,skew,6144,129713001,130540817
4,baseline,4,6,balanced,6144,118293885,119156942
4,baseline,4,7,balanced,6144,119669633,120518002
4,baseline,4,7,skew,6144,131184993,131925349
4,baseline,4,8,skew,6144,124655936,125512517
4,baseline,4,8,balanced,6144,120539532,121482766
4,baseline,4,9,balanced,6144,121367582,122553870
4,baseline,4,9,skew,6144,108999419,109606845
4,baseline,4,10,skew,6144,107567012,108237642
4,baseline,4,10,balanced,6144,100617363,101355033
4,baseline,8,1,balanced,6144,256427957,257477289
4,baseline,8,1,skew,6144,212916454,213711409
4,baseline,8,2,skew,6144,210650520,211439288
4,baseline,8,2,balanced,6144,227134041,228104563
4,baseline,8,3,balanced,6144,211790632,212647522
4,baseline,8,3,skew,6144,200724192,201973858
4,baseline,8,4,skew,6144,188719628,189464892
4,baseline,8,4,balanced,6144,222089195,223060259
4,baseline,8,5,balanced,6144,216400838,217272109
4,baseline,8,5,skew,6144,244577315,245543751
4,baseline,8,6,skew,6144,225312636,226250221
4,baseline,8,6,balanced,6144,237077501,238117528
4,baseline,8,7,balanced,6144,229707379,230737249
4,baseline,8,7,skew,6144,242403183,243392495
4,baseline,8,8,skew,6144,260185512,261419993
4,baseline,8,8,balanced,6144,223226627,224035694
4,baseline,8,9,balanced,6144,223247155,224101163
4,baseline,8,9,skew,6144,246787962,247758944
4,baseline,8,10,skew,6144,233925754,234885631
4,baseline,8,10,balanced,6144,237027833,238021395
```

</details>
