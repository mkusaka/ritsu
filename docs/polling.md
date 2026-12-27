# Polling and socket waiters at 1,000 connections

Keep the 50 µs busy-turn threshold. Doubling it helped small messages
in seven of eight rounds on AMD but only three of eight on Intel. On
AMD the 64-byte median p99 rose from 2,541 to 2,743 µs. Halving it
lowered median throughput for small messages on both machines.

## Polling interval

Each entry gives median replies per second and median round p99 in µs.
All runs used Unix sockets. The paced case targeted 20,000 replies/s.
The server used two workers on two CPUs and the client ran on the other
two CPUs. Each cell has eight 2 s measurements after 500 ms of warmup.
Variant order rotated each round, with the case order reversed on odd
rounds. Each comparison is within one shared Linux runner.

| CPU and load | 25 µs | 50 µs | 100 µs | Tokio |
| --- | ---: | ---: | ---: | ---: |
| AMD, 64 B closed | 466624 / 2710 | 468522 / 2541 | 473796 / 2743 | 507634 / 2375 |
| AMD, 16 KiB closed | 231887 / 5323 | 236239 / 5268 | 236640 / 5360 | 229969 / 5177 |
| AMD, 64 B paced | 20000 / 77 | 19998 / 85 | 20000 / 78 | 20000 / 93 |
| Intel, 64 B closed | 683435 / 1630 | 699042 / 1616 | 691213 / 1606 | 802503 / 1429 |
| Intel, 16 KiB closed | 331178 / 3381 | 328418 / 3445 | 330070 / 3371 | 327044 / 3330 |
| Intel, 64 B paced | 20000 / 171 | 20000 / 157 | 20000 / 164 | 20000 / 207 |

Tokio won every paired 64-byte closed round against every interval.
At 50 µs the server used 4.25 vs 3.80 CPU µs per reply on AMD and
2.85 vs 2.36 on Intel. For 16 KiB the throughput gap disappeared,
but the default p99 still exceeded Tokio on both hosts. Paced delivery
had lower p99 than Tokio on both hosts. The thresholds bound the time
between checks only when turns return promptly.

- [AMD EPYC 9V74](../perf/poll-amd.csv), server CPUs 0,1 and client
  CPUs 2,3. [Measurement job](https://github.com/mkusaka/ritsu/actions/runs/52075865919/job/161020994385) at 64b7e138.
- [Intel Xeon 6975P-C](../perf/poll-intel.csv), server CPUs 0,2 and client
  CPUs 1,3. [Measurement job](https://github.com/mkusaka/ritsu/actions/runs/52076555235/job/161023190151) at aa077a8a.
  Its separate proof job failed on work in progress. Only the release
  benchmark is evidence here.

Both runs used stable 1.101.0. From the repository root, raise the
descriptor limit to 65536 and run `python3 perf/poll_intervals.py`.
It builds disposable copies of HEAD and emits POLL_SAMPLE JSON lines.
Replay the archived rows with `python3 perf/poll_report.py perf/poll-amd.csv perf/poll-intel.csv perf/poll-edges.csv`.
These samples do not cover TCP, physical networks or idle energy.

## Waiter representation

Run `python3 perf/poll_intervals.py edges` to keep the same 50 µs
threshold but switch the readiness registration. The [third job](https://github.com/mkusaka/ritsu/actions/runs/52076849723/job/161024132649)
at 20560273 ran nine rounds on an AMD EPYC 7763, server CPUs 0,1
and client CPUs 2,3. [Raw rows](../perf/poll-edges.csv) use 50 for
the default implementation. The units and warmup match the table above.

| Load | Default | inline-readiness | Tokio |
| --- | ---: | ---: | ---: |
| 64 B closed | 399213 / 3128 | 402174 / 3044 | 451197 / 2654 |
| 16 KiB closed | 208765 / 5446 | 209941 / 5828 | 209579 / 5803 |
| 64 B paced | 20000 / 70 | 20000 / 66 | 20000 / 94 |

The inline path won six of nine paired throughput rounds for each
closed case. Median throughput changed by less than 1% and 16 KiB p99
grew by 7%. Keep the feature opt-in. Neither experiment explains the
small-message CPU gap. Measure syscall and wake counts per delivered
reply next.
