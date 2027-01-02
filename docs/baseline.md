# Baseline against Tokio, smol and Go

Measured on 2026-12-27, before the [task core](task-core.md) is replaced. The
[driver](../perf/baseline.py), the [programs](../perf/baseline) and the
[workflow](../.github/workflows/baseline.yml) can repeat it.

**In short.** With evenly spread connections, Ritsu serves about as many replies as
Tokio, and at a fixed rate it uses less CPU than smol and Go. It loses most where
work lands on the wrong worker and cannot move:

| Weak place | Ritsu | Others |
| --- | --- | --- |
| Spawn one task from a worker and join it | 8 to 11 µs, because it goes to another worker that has to wake up | 0.3 to 0.8 µs |
| 1,000 busy connections, all on one worker | 43 to 60% of Tokio's replies on each host | They spread the connections |
| p99 while one worker is blocked for 50 ms | 48 ms | About 0.1 ms in smol and Go, 49 ms in Tokio |

## Method

- Two complete runs, [52106627796](https://github.com/mkusaka/ritsu/actions/runs/52106627796)
  and [52108589843](https://github.com/mkusaka/ritsu/actions/runs/52108589843). Each has
  three hosts for each group and five rounds. The hosts were AMD EPYC 7763, 9V74 and
  9V45 and Intel Xeon 6975P-C and 8370C, all shared virtual machines.
- Rust 1.101.0, Tokio 1.55.0, smol 2.0.2, async-executor 1.14.1 and Go 1.24.3, release
  builds with default settings.
- Two worker threads for everyone, on the two hardware threads of one core. The client
  is the same Tokio program for all and has two other CPUs.
- The order of the runtimes rotates. Each sample is a new process.
- Scenarios and rules were fixed before the first run. Ritsu **wins** or **loses** if the
  median ratio within a round is at least 5% to one side and 4 of 5 rounds agree, on
  every host of a run. Anything else is unclear.
- Cells show the median of the hosts, first run / second run. `~` marks a cell where the
  quartiles of a host are more than 10% apart.
- CPUs in use and sleeps of threads were added after the first run, to explain it. They
  have no verdict.

No verdict changed from win to loss between the runs. Host medians with quartiles are in
[the first](../perf/baseline-52106627796.csv) and [the second](../perf/baseline-52108589843.csv)
file. The raw samples are artifacts of the runs.

## Results

The last column names the runtimes that Ritsu beats (+) or loses to (-) in both runs.

### Tasks and channels

| Test | Ritsu | Tokio | smol | Go | Both runs |
| --- | ---: | ---: | ---: | ---: | --- |
| Spawn and join from outside, one, ns | 15,929~ / 21,267 | 8,152 / 13,527 | 14,069 / 1,222~ |  | - Tokio, smol |
| The same, 1,000 in flight, ns each | 454~ / 617~ | 278 / 347 | 170 / 232 |  | - Tokio, smol |
| Spawn and join from a worker, one, ns | 8,241 / 10,979 | 496 / 838 | 454~ / 566~ | 314 / 458 | - all |
| The same, 1,000 in flight, ns each | 254 / 287 | 352 / 459 | 146 / 219 | 162 / 225 | - smol, Go |
| Spawn and join on a local executor, one, ns | 136 / 160 | 524 / 577 | 1,912 / 2,311~ | 305 / 427 | + all |
| The same, 1,000 in flight, ns each | 127 / 153 | 148 / 188 | 94.12 / 114 | 184 / 247 | + Go |
| Yield, one task, ns | 44.24 / 55.13 | 509 / 551 | 42 / 54.36 | 50.22 / 67.38 | + Tokio |
| Yield, 64 tasks, ns | 45 / 55.83 | 49.14 / 59.4 | 44.74 / 57.31 | 48.19 / 63.48 |  |
| Ping-pong round trip, one worker, ns | 306 / 363 | 166 / 200 | 263 / 308 | 277 / 324 | - Tokio |
| The same, two workers, ns | 147 / 178 | 505 / 858 | 529~ / 698 | 269 / 327 | + all |
| Channel, 1 to 1, ns per message | 98.21 / 136 | 95.56 / 126 | 70.27~ / 94.28~ | 34.5 / 46.4 | - Go |
| Channel, 8 to 1, ns per message | 73.64 / 106 | 84.88 / 123 | 50.2~ / 60.63 | 36.38 / 52.35 | - Go |
| Channel, 8 to 8, ns per message | 81.67 / 109 | 61.01 / 76.02 | 60.87 / 71.98 | 53.35 / 73.87 | - Go |
| Idle trivial task, resident bytes | 229 / 226 | 256 / 256 | 113 / 113 | 2,572 / 2,572 | + Tokio, Go - smol |
| Task with a far timer, resident bytes | 410 / 408 | 384 / 384 | 265 / 266 | 2,681 / 2,682 | + Go - smol |

### Echo server over TCP on loopback

| Test | Ritsu | Tokio | smol | Go | Both runs |
| --- | ---: | ---: | ---: | ---: | --- |
| 64 connections, 64 bytes, replies/s | 176,612 / 222,176 | 182,561 / 229,147 | 165,661 / 213,595 | 169,590 / 208,965 |  |
| CPU per reply, µs | 11.29 / 8.96 | 10.72 / 8.57 | 11.72 / 9.16 | 11.73 / 9.52 |  |
| p99, µs | 423 / 336 | 516 / 395 | 575 / 447 | 974 / 800 | + all |
| 1,000 connections, 64 bytes, replies/s | 168,068 / 203,220 | 178,708 / 214,502 | 146,681 / 191,047~ | 162,938 / 184,741~ | + smol |
| CPU per reply, µs | 11.88 / 9.81 | 11.08 / 9.14 | 13.63 / 10.46~ | 12.29 / 10.8~ | + smol |
| p99, µs | 6,980~ / 6,093~ | 6,740 / 5,763~ | 8,703 / 7,714~ | 7,864 / 7,662~ | + smol, Go |
| 5,000 connections, 64 bytes, replies/s | 142,073 / 161,973 | 151,425 / 166,302 | 135,632~ / 149,412 | 132,814 / 140,557 |  |
| CPU per reply, µs | 14.06 / 12.29 | 12.56 / 11.16 | 14.44~ / 13.4 | 15.03 / 14.21 | - Tokio |
| p99, µs | 40,515~ / 35,300~ | 40,948 / 37,665~ | 53,748~ / 37,629~ | 44,545~ / 41,143 |  |
| 64 connections, 16 KiB, replies/s | 134,442 / 171,912 | 133,178 / 175,220 | 130,271 / 164,164 | 130,594 / 164,318 |  |
| p99, µs | 545~ / 425 | 601 / 542 | 730 / 580 | 1,196 / 1,004 | + all |
| 1,000 connections, 16 KiB, replies/s | 103,180 / 119,565 | 107,621 / 121,164 | 99,141~ / 114,760 | 95,203 / 108,196 | + Go |
| p99, µs | 11,067~ / 9,867~ | 10,514 / 9,789~ | 14,282 / 13,822~ | 13,255~ / 11,619 | + smol |
| 5,000 connections, 16 KiB, replies/s | 93,440 / 113,770 | 91,038 / 108,866 | 84,912 / 101,302 | 92,212 / 105,120 | + smol |
| p99, µs | 63,514 / 54,040~ | 101,814 / 81,090~ | 70,324 / 79,782~ | 67,755~ / 62,985 | + Tokio |
| 20,000 requests/s on 64 connections, p50, µs | 64.3~ / 57.8 | 60.9~ / 56.5~ | 119 / 81.1 | 71.1~ / 47.3~ | + smol |
| p99, µs | 181~ / 148~ | 175 / 146 | 258 / 178 | 171~ / 121~ |  |
| p99.9, µs | 260~ / 233~ | 209~ / 168~ | 350~ / 282~ | 264~ / 234~ |  |
| CPU per reply, µs | 14.25 / 10.71 | 15.25 / 11.37 | 19.41 / 14.31 | 18.55 / 13.65 | + smol, Go |
| 20,000 requests/s on 1,000 connections, p50, µs | 86.9~ / 83.9~ | 84.3~ / 85.8~ | 128 / 89.8~ | 113~ / 95.2~ |  |
| p99, µs | 184~ / 180 | 202~ / 192~ | 277 / 208 | 333~ / 254~ | + smol, Go |
| p99.9, µs | 228~ / 234~ | 280~ / 225~ | 400~ / 367~ | 496~ / 357~ | + Go |
| CPU per reply, µs | 15.27 / 11.91 | 16.48 / 12.38 | 20.26 / 15.93 | 19.53 / 14.61 | + smol, Go |
| 20,000 requests/s on 5,000 connections, p50, µs | 81.1~ / 74~ | 73.1~ / 73.6~ | 108~ / 106 | 122 / 105 | + smol, Go |
| p99, µs | 212 / 175~ | 184~ / 187~ | 335 / 274 | 426 / 351~ | + smol, Go |
| p99.9, µs | 267~ / 275~ | 257~ / 218~ | 448~ / 460~ | 667 / 484 | + smol, Go |
| CPU per reply, µs | 20.49 / 15.43 | 21.72 / 15.95 | 26.39 / 19.35 | 24.93 / 18.28 | + smol, Go |

### Uneven load, 64 connections and 5,000 requests/s unless stated

| Test | Ritsu | Tokio | smol | Go | Both runs |
| --- | ---: | ---: | ---: | ---: | --- |
| Even load, p50, µs | 42.7 / 32.4 | 48.7 / 38.8 | 66.5 / 49.7 | 59.7~ / 45.9 | + all |
| p99, µs | 73.5~ / 59.1 | 91.3~ / 64.8~ | 186~ / 147 | 118~ / 88.5~ | + Tokio, smol |
| One task computes, p50, µs | 51.8 / 44.4 | 40.7 / 31.9 | 43.4 / 33.6 | 48.4 / 36.1 | - Tokio, smol |
| p99, µs | 127~ / 123 | 89.3~ / 71.4~ | 82.6~ / 62.3 | 514~ / 521~ | - smol |
| One task blocks for 50 ms, p50, µs | 44.7 / 35.2 | 60.2 / 42.6~ | 53.8 / 42.2 | 59.8 / 46.2 | + smol, Go |
| p99, µs | 48,396 / 48,590 | 49,196 / 49,165~ | 129~ / 115~ | 133~ / 87.2 | - smol, Go |
| 1,000 connections on one worker, replies/s | 99,298~ / 108,645 | 176,674 / 201,466 | 143,892 / 190,670 | 157,958~ / 186,209 | - all |
| p99, µs | 11,399 / 10,373~ | 7,104~ / 6,232~ | 8,988~ / 7,579 | 8,211~ / 7,506 | - smol, Go |
| The same at 20,000 requests/s, p99, µs | 249~ / 206~ | 211~ / 186~ | 270~ / 257~ | 329 / 254~ |  |
| CPU per reply, µs | 10.91 / 10.38 | 15.74 / 12.93 | 19.61 / 15.99 | 18.47 / 15.86 | + all |

## Counts

These do not depend on the load. CI repeats them on Linux x86_64 and fails when a
Ritsu number passes its [limit](../perf/baseline/limits.csv). Values are from
[Checks 52107955344](https://github.com/mkusaka/ritsu/actions/runs/52107955344).
Allocations, bytes and connections are the lowest of five repetitions. A queue grows
when a worker falls further behind than before, and that is not a cost of each task.
Sleeping tasks start in groups of 1,000 for the same reason.
[Room for optimization](optimization.md) has the allocations on macOS, which differ.
Four legacy instruction limits remain qualified only on Linux x86-64. When
running `counts` on Linux ARM64, the instruction readings are shown for
comparison and the other limits still apply. Checks also runs a separate
[fixed-window operation suite](zero-cost-checks.md#fixed-window-operation-costs)
with architecture-specific policies.

| Count | Ritsu | Tokio | smol | Go |
| --- | ---: | ---: | ---: | ---: |
| Allocations per spawn and join on a worker | 3 | 1 | 1.03 to 1.06 | 2 |
| Allocations per message, receiver waits | 0 | 0 | 1.02 | 0 |
| Heap bytes of an idle trivial task | 185 | 128 | 105 | 2,511 with its stack |
| Bytes of the future of an echo task | 576 | 136 | 296 | |
| Allocations per HTTP request, 1 and 10 fields | 15, 35 | | | |
| Heap bytes of an HTTP connection before its first request | about 14,830 | | | |
| System calls per echo request on an idle connection | 6.2 | 4.0 | 15.0 | 9.0 |
| System calls per HTTP request on an idle connection | 6.2 | | | |
| System calls per accepted connection, with its close | 12.8 | 7.0 | 22.6 | 23.0 |
| System calls per sleep of 1 ms | 2.1 | 3.0 | 16.5 | 3.5 |
| System calls per wake of an idle runtime from outside | 2.1 | 4.0 | 6.2 | |
| Smallest program, release profile, stripped, KB | 587 | 603 | 592 | |
| Smallest program, built for size, KB | 404 | 418 | 403 | |

- Before it sleeps, Ritsu reads twice without data and calls epoll twice. Tokio does
  each once. That is the difference per request.
- An accepted connection costs Ritsu one accept4, two fcntl, about two epoll_wait and
  one futex call more than Tokio.

## Where Ritsu wins

- **p99 of 64 busy connections** is 9 to 20% below Tokio and less than half of Go's.
- **CPU per reply at a fixed rate** is 20 to 30% below smol and 16 to 29% below Go.
  Against Tokio it is 3 to 10% lower, which the rule calls unclear.
- **p99 with 5,000 connections and 16 KiB messages** is 33 to 43% below Tokio.
- **Local executor.** Spawning and joining one task takes 25 to 48% of the time
  of Tokio and 35 to 55% of that of Go.
- **Ping-pong on two workers**, with a caveat. The two workers run in step and each
  answer arrives before the other side goes to sleep. It uses 1.98 CPUs and threads
  hardly ever sleep. The two hardware threads of one core probably make this possible.
  Other placements were not measured, so do not expect it on other machines or beside
  other work.

## Where Ritsu loses

- **The three weak places above.** The new task core addresses them. Tasks that can
  move help with the last two. The first needs a spawn that stays on its worker.
- **Spawn from outside** takes 1.3 to 3.2 times as long as in Tokio.
- **Ping-pong on one worker** takes 1.7 to 1.9 times as long as in Tokio.
- **Channels** take 1.2 to 3 times as long as in Go. Against Tokio and smol the
  hosts disagree.
- **CPU per reply with 5,000 busy connections** is 6 to 12% above Tokio.
- **Memory of an idle task** is twice that of smol.
- **One task that computes in slices of 100 µs** raises the p50 of all connections by
  14 to 56% over Tokio, because half of them share its worker.

## What is not comparable

| Test | Difference |
| --- | --- |
| Threads | smol has a third thread for its reactor beside its two workers. Go starts threads for blocked system calls. Both have only the two CPUs |
| Spawn from outside | Go has no outside, so it takes no part |
| Joining | Go returns one result over a channel and waits for many with a WaitGroup. The others await a handle |
| Local executor | Go has none. It runs with GOMAXPROCS=1, but keeps locks and preemption |
| Yield | Tokio looks at its driver when a lone task yields. That is fairness for sockets, not waste |
| Channels | All are bounded to 128 values. Tokio uses its mpsc, and async-channel for 8 to 8, as it has no channel with several receivers. Ritsu uses mpsc even for 1 to 1, although it also has spsc |
| Memory | A goroutine starts with a stack of 2 KB, which deeper calls grow. A Rust task has the size of its future. Resident bytes include what the allocator rounds up |
| Garbage collection | Go keeps its default GOGC. The echo loop makes no garbage, spawning does |
| Echo | Go uses the net package, not net/http. A goroutine and a task both read a whole message, then write it |
| One worker | Only Ritsu can place tasks. The others spread the same connections as usual. This shows the cost of bad placement, not equal work |
| One task blocks | Go's runtime sees a blocking system call and lets another thread go on. The Rust runtimes see nothing. Computing for 50 ms would look different in Go |

## Limits of this baseline

- Shared virtual machines with four CPUs. **Speed with more than two workers is not
  verified**, for any of these runtimes.
- **A load with a fixed rate is one of bursts here.** The timer of the client has steps of 1 ms, so 20,000 requests/s are about 20
  at once each millisecond. Noticed on 2026-12-28, after the runs. Requests that arrive one by one can give other results.
- Loopback TCP. Most of the CPU per reply is spent in the kernel, which hides
  differences between runtimes.
- For closed-loop client limits and fixed-rate latency, see the
  [performance guide](performance-guide.md#patterns-worth-checking-first).
- p99.9 is noisy in most cells.
- There is no HTTP comparison, because only Ritsu's HTTP crate is measured.
