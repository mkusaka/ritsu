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

**Result** at `fae190a1`, [times](https://github.com/mkusaka/ritsu/actions/runs/52254902837) with their
[file](../perf/prototype-52254902837.csv), and [samples](https://github.com/mkusaka/ritsu/actions/runs/52255187900). Ratios to
Tokio with two workers, lowest and highest host in brackets:

| Arm | CPU for each reply | p50 | p99 |
| --- | ---: | ---: | ---: |
| Prototype, two workers | 1.02 (1.00-1.07) | 0.99 | 1.01 |
| Prototype, a look once in a second | 0.99 (0.96-1.02) | 1.01 | 0.99 |
| Prototype, two workers on one CPU | 0.79 (0.75-0.88) | 1.06 | 1.02 |
| **Prototype, one worker** | **0.72 (0.67-0.84)** | 1.05 | **0.99** |
| Tokio, one worker | 0.73 (0.67-0.79) | 1.06 | 1.06 |
| Ritsu, all on one of two workers | 0.76 (0.72-0.91) | 1.06 | 1.12 |

- **The second worker is the cost, not the design.** With one worker the prototype takes 0.94 of Ritsu.
- **Neither the CPU nor the thread alone.** Of what the second worker adds, about a quarter remains with both on one CPU, and
  three quarters come with the second CPU. The look each millisecond is 16% of it.
- **It is the same work, done more slowly.** On the Intel host of the samples, two workers take 23,300 instructions for each
  reply and one takes 21,900, but 31,800 cycles against 23,500. Sleeping, waking and switching are 0.4 to 0.7 µs of the
  2.3 to 3.3 µs. The rest is spread over the network code of the kernel.
- **Not known: why it is slower.** The two CPUs here are two threads of one core and share its caches. Running at the same time
  slows both. On whole cores that is gone, but data has to move between their caches. So the gain can differ there.
- **One worker does not cost p99 at this load.** That is the reason why keeping it together is allowed by the goals.

## Proposed design

Not built. It waits for the agreement on the rules, see the [idle protocol](task-core-idle.md).

**Why both workers share a small load today.** A worker that got events leaves the event queue and runs their tasks. If two
are ready it calls the other one at once. That one takes half, runs dry, and sleeps *in the event queue*, because nobody is
there. So the next events go to it, and the two take turns for as long as the load lasts.

| Rule | Change | What it costs |
| --- | --- | --- |
| 1. The role stays | A worker that was called and runs dry sleeps at its bell. It takes the free place in the event queue only if all others sleep, or if it is still free after its limit | Events wait while the only awake worker has a long turn, up to the limit, as they do today after the lazy role |
| 2. The late call | A worker calls for help if its queue has not been empty for a time P, looked at between turns, where the clock is read anyway. A worker that had a turn longer than P lately calls at once | Tasks behind the first long turn wait for the look, about 1 ms, in place of a call. That is inside the promise, but longer than now |
| 3. The alarm that is put off | The watcher sleeps on a timer that others can move. A worker that begins a turn moves it to 1 ms from now, if less than half of that is left | One system call in half a millisecond in place of a wake each millisecond |

Rule 3 in detail, because it must not hide a stuck worker:

- **Who moves it:** a worker between two turns, so one that is not stuck. If others are awake, it first looks whether each of
  them has begun a new turn since its last look, and moves the alarm only then.
- **What stays covered:** a worker that is preempted, blocked or computes. It cannot move the alarm, so that ends at most
  1 ms after its last turn began. The watcher then takes the tasks behind it and the free place in the event queue, which
  covers sockets and timers. A wake from outside goes to a queue and is found in the same way.
- **On Linux** the watcher waits on a timerfd, and ringing it is setting it to now. On macOS the bell is a kqueue already
  and takes a timer.

### How it will be judged

Fixed before it is built. Two runs on GitHub's runners with two workers, six hosts and five rounds each, with Tokio, one
worker and the present prototype in every round. Then 1, 2, 4, 8 and 16 workers on the machines with many cores.

| | Rule |
| --- | --- |
| Gain | CPU at 20,000 requests/s with 64 and 1,000 connections and at 5,000 requests/s: at most 0.90 of Tokio in both runs |
| No loss | p99 and p99.9 in all paced, busy and blocked cells at most 1.03 of the present prototype. Replies/s and p99 of the closed cells at least 0.98 and at most 1.03 of it |
| The promise | A lone task behind a blocked one waits at most 1.1 ms at p99, two behind it as well |
| Each rule alone | Rules 1, 2 and 3 are also measured one by one. One that gains less than 2% of the CPU leaves the code |
| Many workers | The same low rate costs with 16 workers at most 1.10 of that with one |

P is 50 µs. That is the time after which a worker looks for events today. It is not tuned afterwards. If it loses, the
rule loses.

