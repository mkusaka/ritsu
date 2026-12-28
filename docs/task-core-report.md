# Task core prototype: report for the decision

2026-12-28. The question is whether started tasks that move between workers should replace
the present core. The [prototype](task-core-prototype.md) answers with one event queue for the
runtime and one task queue for each worker. The numbers are those of the variant `proto-lazy`: a worker
that leaves the event queue wakes nobody to replace it. Waking somebody cost 19 to 23% more CPU
than now at 5,000 requests/s, in place of 11 to 13%.

**Recommendation: adopt the design, but not this code as it is.** It removes the three weak
places of the [baseline](baseline.md) and halves the memory of an idle task. It misses two of the
limits that were fixed in advance, and you have to accept those or ask for more work. The
[conditions](#conditions-before-the-core-is-replaced) come first.

## Update after the third round

The tables below are from the first round. Three rounds followed, each with rules fixed before, see the
[results](task-core-prototype.md#results-of-the-third-round).

| Miss | State | Now, as a ratio to Ritsu |
| --- | --- | --- |
| p99, 1,000 connections | **Removed with 16 KiB.** With 64 bytes by a small margin not | 1.02 and 1.02 in both complete runs, 0.94 and 1.07 in the traced one. Even queues came after that and lower it by 4 and 6% |
| CPU at 5,000 requests/s | **Structural.** It is the price of helping within a millisecond | 1.10 on six hosts, 1.04 without that promise, like Tokio |
| p99, 64 connections | Not removed. Tokio is worse | 1.10 and 1.06. It is missed on Intel hosts and met on the AMD hosts of that run |
| Local tasks | Explained: a turn of a task costs more. The second allocation is a small part | 1.58 and 1.30, still faster than Tokio for one task |
| CPU, one worker could carry the load | Not removed. The same as Tokio | 1.41 on six hosts |
| System calls of rare requests and of a wake from outside | Structural with these rules for the helper | 8.0 against 6.2, and 4.2 against 2.1 |

The recommendation does not change: the design, but not yet this code. For unsafe code, typed rights won by the rule:
three unsafe places, and no measurable cost in the server load.

## Limits

Two complete runs, [52134679606](https://github.com/mkusaka/ritsu/actions/runs/52134679606) and
[52134689944](https://github.com/mkusaka/ritsu/actions/runs/52134689944), three hosts for each
group, five rounds, two workers. Cells show the first / the second run, medians of the hosts.
The percentages compare within a round. [First](../perf/prototype-52134679606.csv) and
[second](../perf/prototype-52134689944.csv) file.

### Missed

| Limit | Ritsu now | Prototype | Difference |
| --- | ---: | ---: | --- |
| Even load, at most 5% worse: CPU per reply at 5,000 requests/s | 14.7 / 13.9 µs | 16.0 / 15.8 µs | +11% / +13% |
| The same: p99, 1,000 busy connections, 64 bytes | 4.7 / 3.1 ms | 5.4 / 3.9 ms | +22% / +32% |
| The same: p99, 1,000 busy connections, 16 KiB | 9.0 / 5.0 ms | 9.3 / 7.5 ms | +2% / +44% |
| The same: p99, 64 busy connections, 64 bytes | 293 / 200 µs | 288 / 234 µs | +2% / +14% |
| The same: p99, 64 busy connections, 16 KiB | 402 / 301 µs | 349 / 330 µs | 0% / +11% |
| Driver B against A, p99 at most 15% higher | A: 293 µs | B: 339 µs | +16% with 64 busy connections, in an [earlier run](https://github.com/mkusaka/ritsu/actions/runs/52127402797). B is ahead in most other tests |

- **CPU:** a worker that wakes up keeps another one ready to help. That costs about 0.4 extra wakes
  for each reply at this load and little at 20,000 requests/s (0 to 4%).
- **p99 with 64 busy connections:** the price of one shared event queue, not of moving tasks.
  Tokio is built the same way and has 352 / 238 µs and 428 / 344 µs in these two rows.
- **p99 with 1,000 busy connections: the cause is not known.** Tokio has 5.2 / 3.1 ms and
  8.6 / 4.8 ms, so in the second run the prototype is 20% and 53% behind it as well. Replies/s
  are equal. This has to be explained before the core is replaced.

### Met

| Limit | Ritsu now | Tokio | Prototype |
| --- | ---: | ---: | ---: |
| Histories, Loom, simulation, Miri with both models, 300 repetitions under load | | | All pass |
| At most 1 allocation for a spawn and join | 3 | 1 | 1 |
| At most 256 heap bytes for a sleeping task | 185 | 128 | 113 |
| All connections on one worker, at least 90% of Tokio | 105,000 / 141,000 | 208,000 / 276,000 | 206,000 / 273,000 replies/s |
| p99 beside a worker that is blocked for 50 ms | 48.3 / 48.4 ms | 49.2 / 49.2 ms | 0.06 / 0.07 ms |
| A task that can move waits at most 2 ms at p99 | Until the turn ends | | 1.05 ms |
| A socket just after the waiter left the event queue, at most 2 ms at p99: one byte / last of eight | | | 0.48 / 0.52 ms ([run](https://github.com/mkusaka/ritsu/actions/runs/52140002943)) |
| No atomic operation for limits without a limit | | | By reading: one branch |

### Other numbers

| Test | Ritsu now | Tokio | Prototype |
| --- | ---: | ---: | ---: |
| Spawn and join on a worker, ns | 7,453 / 8,294 | 442 / 543 | 257 / 192 |
| Message from one task to another, ns | 86 / 98 | 97 / 96 | 31 / 18 |
| Replies/s, 1,000 connections, 64 bytes | 242,000 / 356,000 | 258,000 / 400,000 | 258,000 / 396,000 |
| Spawn and join of a local task, ns | 191 / 138 | 443 / 531 | **328 / 192** |
| System calls for a lone request on an idle server | 6.2 | 4.0 | **9.0** |
| System calls for a wake of an idle runtime from outside | 2.1 | 4.0 | **5.1** |
| Smallest program on macOS, built for size, KB | 354 | | 337 |

Bold numbers are worse than now. The second read and the second look for events before a sleep are
gone, but keeping a helper ready costs more system calls than that saves.

## Unsafe code

| Variant | Unsafe for tasks | Server load | Spawn and join on a worker | Allocations |
| --- | --- | --- | --- | ---: |
| Default | 13 blocks, one `Sync`. For local tasks 2 blocks and one `Send` | | 257 / 192 ns | 1 |
| One operation | 1 | CPU and replies within 2% | 339 / 211 ns, +32% / +14% | 1 |
| None | 0 | CPU and replies within 6% | 354 / 222 ns, +37% / +21% | 2 |

- Your rule was: one operation wins if it costs less than 3% in the server load and 10% in spawn
  and join. It passes the first part and **fails the second**. So by the rule the default wins.
- The absolute cost is 19 to 82 ns for each task. I would take one operation anyway: Miri
  found one real memory error in the default variant's code for local tasks. In exchange, local
  tasks then take 3 allocations in place of 1. This is your decision.
- With the checks, a duplicated right ends the process. Without them it would corrupt memory.
- macOS needs one more unsafe call, for kqueue, as today.

## Code and proofs

| | Present core | Prototype |
| --- | ---: | ---: |
| Lines for tasks, scheduler and shutdown | 2,264 | 1,774 |
| Lines for the driver on Linux with timers | 1,393 | 697 |

The prototype still lacks features, see below, so the difference will shrink.

| Proofs | |
| --- | --- |
| Lost | Return handshake, credits and vacancy, the fleet of pinned workers, moves of a registration, watchdog, shutdown |
| Kept in substance | Token of a sleeping worker, registry of sources on a simpler table |
| New and done | The word of a task for any number of threads. Who helps a long turn and who waits for events, for any number of workers |
| New and open | What a worker does between the steps of its sleep, readiness and shutdown |

## Risks

| Risk | State |
| --- | --- |
| The idle protocol | Wrong four times on the way. The rules and the order of their steps are now [proved on the production text](task-core-idle.md). The parts around them are not |
| More than two workers | **Speed with more than two workers is not verified.** There are only counts and simulation, and no claim about scaling |
| The measurements | Shared virtual machines and loopback. p99 of 1,000 connections differs a lot between hosts |
| Libraries that keep thread-local values across an await | They break with tasks that move. Such code needs `spawn_local` |
| Missing parts | JoinSet, waiting for admission, TLS, ring, diagnostics, several receivers of one socket |

## Conditions before the core is replaced

1. Contracts on the production functions for the word of a task. A
   [pilot](task-core-prototype.md#contracts-on-the-production-bodies) worked for one.
2. The steps of the idle protocol as small functions with contracts. **Done**, with assumptions: what is proved on
   the production text, what is assumed and what only tests cover is on [one page](task-core-idle.md).
3. Counts and simulation for 4, 8, 16 and 64 workers: how wakes, moves, looks, locks, handovers and system
   calls grow, and which one would limit first. No times, because no suitable machine is available.
4. The cause of the p99 with 1,000 busy connections.
5. A timer with a resolution below a millisecond on Linux. **Met:** 16 to 128 µs late at the median, see
   the [numbers](task-core-prototype.md#timers).

## Decisions for you

| Question | My suggestion |
| --- | --- |
| Adopt the design? | Yes, after the conditions |
| Accept about 10% more CPU at 5,000 requests/s? | Yes. It is the price of a helper within a millisecond, and without it the prototype is like Tokio |
| Accept a higher p99 with 64 busy connections? | Yes. It is not above Tokio |
| And with 1,000? | Not yet. First find the cause |
| Which variant of unsafe code? | One operation, although it fails the rule for spawn and join |
| The slot for the latest wake? | No. No gain in the server load, and up to 10% more p99 with 64 connections |
