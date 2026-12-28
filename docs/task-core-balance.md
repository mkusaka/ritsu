# Keeping a small load together

Work on the [goals of stages 1 and 2](task-core.md): better than Tokio in CPU, p99 and throughput in every scenario, with
help within about 1 ms, and no gain in CPU paid with p99. Rules and rounds are written here before each run starts.

## What a second worker costs

The [prototype](task-core-prototype.md) takes 1.41 times the CPU of Ritsu for a load that one worker can carry, and Tokio 1.39.
In that scenario Ritsu keeps all connections on one worker, and the others cannot be told to. From earlier runs, CPU for
each reply at 20,000 requests/s with 1,000 connections, on the same types of processor:

| Processor | Ritsu, two workers | Ritsu, one | Prototype | Tokio |
| --- | ---: | ---: | ---: | ---: |
| EPYC 7763 | 14.9 µs | 10.1 to 11.0 | 15.5 to 16.2 | 15.3 to 16.3 |
| EPYC 9V74 | 11.1 to 13.1 | 8.8 to 9.5 | 12.0 to 14.0 | 11.7 to 13.9 |
| EPYC 9V45 | 9.4 to 11.8 | 8.9 to 10.0 | 10.9 to 12.2 | 10.1 to 11.8 |

So Ritsu pays most of it as well when it uses both workers. These are different hosts of one type, so it is a hint only.

### Run 1: attribution

**Fixed on 2026-12-28, before it started.** One load, 20,000 requests/s on 1,000 connections of 64 bytes. Eight arms on the
same host in each round: Ritsu with all on one worker, Ritsu with one worker for the whole runtime, Tokio with two and with
one worker, and the prototype with two, with one, with two on one CPU, and with a look once in a second. Four hosts, five
rounds. A host counts with the median of the ratios within its rounds, the run with the median of the hosts.

| Reading | Holds if |
| --- | --- |
| The second worker is the cost, not the design of the prototype | The prototype with one worker is at most 1.05 of Ritsu on one worker |
| It is the second CPU: waking it, cold caches, two threads of one core | The prototype with two workers on one CPU is at most 1.05 of the one with one worker |
| It is the second thread: switches, calls, locks | That arm is at least 0.95 of the prototype with two CPUs |
| Neither alone | It lies between them. Then the share of each is reported |

Times come from this run only. A second run samples the CPU time by function on two hosts, eight rounds. It explains and
judges nothing.
