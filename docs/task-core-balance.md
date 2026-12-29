# Keeping a small load together

Work on the [goals of stages 1 and 2](task-core.md): better than Tokio in CPU, p99 and throughput in every scenario, with
help within about 1 ms, and no gain in CPU paid with p99. Rules and rounds are written here before each run starts.

**Which load.** Until run 2, every load with a fixed rate comes from a client whose timer has steps of 1 ms. So it consists of bursts: about 20
requests at once at 20,000/s and 5 at 5,000/s. That holds for run 1, for the samples and for run 2. The second worker then gets a
part of each burst. With requests that arrive one by one there is nothing to share, and the results differ, see
[run 3](#run-3-both-kinds-of-load-not-started).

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
| 1. The role stays | **Tried and dropped, see [run 2](#run-2-the-result).** A worker that was called and runs dry sleeps at its bell. It takes the free place in the event queue only if all others sleep, if it is still free after its limit, or if it was the last that slept there | Events wait while the only awake worker has a long turn, up to the limit, as they do today after the lazy role |
| 2. The late call | A worker calls for help if its queue has not been empty for a time P, looked at between turns, where the clock is read anyway. A worker that had a turn longer than P lately calls at once | Tasks behind the first long turn wait for the look, about 1 ms, in place of a call. That is inside the promise, but longer than now |
| 3. The alarm that is put off | The watcher sleeps on a timer that others can move. A worker that begins a turn moves it if less than half of its time is left | One system call in half a millisecond in place of a wake each millisecond |

**Rule 1, when the load grows quickly.** Whoever has two tasks ready calls for help at once, as now, and the helper takes half.
A helper that finds work stays awake and looks into the event queue itself, every 50 µs or 64 turns. So with enough load
both get events, and the rule has no effect. It acts only when a worker runs dry. The cell with a jumping load shows whether
that is fast enough.

**Rule 1, when the holder of the events has a long turn.** Nobody waits in the queue then. The other worker's limit ends within
1 ms, it takes the place and keeps it, because it is now the last that slept there. So one long turn delays events once by up
to the limit, and an endless task on one worker does so only at its start. "Slept there" matters: a busy worker looks into the
queue between its turns, and if that counted, the helper would lose the place again each time.

A worker that adds a source or a timer is awake, so it never has to call anybody for that. A thread outside calls only if all
workers sleep. A new source can wait for one limit in return.

**Rule 3 in detail,** because it must not hide a stuck worker. Corrected with the partner who owns the proof:

- **Who moves the alarm:** a worker between two turns, so one that is not stuck. There is one shared record of the turn numbers of
  all workers and one mover at a time. It reads the clock, checks that each awake worker has begun a new turn since the
  record, and only then sets the alarm to that time plus the limit.
- **With a record for each mover** a stuck worker would look new once to every mover, and each would put the alarm off.
- **The bound:** if one worker is awake, the limit itself. With more, a worker that gets stuck just after a check is noticed one
  move later, so up to 1.5 limits after its turn began. The limit is then 2/3 ms, so that the promise stays 1 ms.
- **What stays covered:** a worker that is preempted, blocked or computes. The watcher then takes the tasks behind it and the free
  place in the event queue, which covers sockets and timers. A wake from outside goes to a queue and is found in the same way.
- **On Linux** the watcher waits on a timerfd, and ringing it is setting it to now. On macOS the bell is a kqueue already
  and takes a timer.

**Simplified before it was built.** The watcher always sleeps on the alarm, and only a worker that is the only one awake puts it off,
after it has read the time and then seen that it is alone. With two or more awake nobody does, so the alarm is a limit as now.
That needs no shared record and no shorter limit. A second worker that wakes in between began its turn after the time was
read, so the alarm is still at most one limit after that.

**The simplest case it has to get right: one timer and nothing else to do.** Today a pause of 2 ms in an idle process costs 5.7 system calls, 2.2 in the
present core and 1.0 in Tokio without its I/O driver. An accepted connection, a lone request and a blocking job after a pause pay
the same: whoever leaves the idle state wakes the resting watcher before its turn, then several sleeps end by their limit for
nothing. So the resting watcher has to sleep on the alarm as well, and whoever leaves only sets it. Counted before and after:

| One event in an idle process | Now | Goal |
| --- | ---: | --- |
| A pause of 2 ms | 5.7 | At most 2 for sleeping and waking, beside the timer itself |
| An empty blocking job after a pause | 11.1 | At most the 7.4 of Tokio |
| A small file read after a pause | 18.3 | At most the 12.9 of Tokio |

The alarm is only ever set and never stopped. Whoever stops one could be held up before the call and then switch off an alarm that
somebody else has set since. So it goes off once for nothing after work that ends early.

It is built only if moving the alarm is clearly cheaper than waking up: [alarm_cost](../crates/ritsu-core-proto/examples/alarm_cost.rs)
on two hosts has to show that 2,000 moves cost at most half of the CPU time of 1,000 sleeps that end by their limit.

**Met, on AMD closely**, [run](https://github.com/mkusaka/ritsu/actions/runs/52259386297). A move counts as after a pause of 200 µs, when
the caches are colder. Without a pause it takes less than half of that.

| Host | A sleep that ends by its limit | A move | 2,000 moves to 1,000 sleeps |
| --- | ---: | ---: | ---: |
| Xeon 6975P-C | 5.6 µs | 0.65 µs | 0.23 |
| EPYC 9V74 | 6.5 µs | 1.47 µs | 0.45 |

- At 5,000 requests/s that saves 0.7 to 0.9 µs of about 15 for each reply. At 20,000 it is about 0.2 of 12.
- With more than one worker awake, the shorter limit needs 3,000 moves. That is 0.68 on the EPYC and more than half. But then the
  load is not small, and the workers that are awake may look after each other as they do now. This is open.

### Other cells behind Tokio

[Samples](https://github.com/mkusaka/ritsu/actions/runs/52259778427) and [calls of each worker](https://github.com/mkusaka/ritsu/actions/runs/52260161447), two
hosts each, for attribution only.

| Cell | What the prototype does differently | State |
| --- | --- | --- |
| 5,000 busy connections | On the Xeon it asks for events 0.38 times for each reply and gets 3.5, Tokio 0.03 times and gets 43. On the EPYC of that run both are close, 0.17 and 0.34 waits, and the prototype still takes 0.8 µs more. The additional time is mostly in the network code of the kernel, 0.2 to 0.7 of 0.3 to 1.2 µs | Partly explained |
| 1,000 busy connections | 0.11 to 0.13 waits with 6 to 10 events against 0.014 with 75. The CPU is within 6% | The same cause, smaller |
| Beside a worker that blocks | 0.6 sleeps and 0.31 to 0.38 futex calls for each reply against 0.26 to 0.42 and 0.22 to 0.27 | Rule 1 is aimed at this |
| p99.9 beside turns of 100 µs | The busy worker takes 3 to 13% of the events when it looks between its turns. Tokio's takes 5 to 20%. That does not explain waits of 1 ms | **Unknown** |

**Rule 4, look for events less often. Tried and dropped, see [run 2](#run-2-the-result).** A worker with tasks looks for events after 64 turns or 50 µs. With short turns that is after
about ten. Tokio looks after 61 tasks. The change: after 64 turns, or after a turn that itself took longer than 50 µs. So
short turns get larger batches, and long turns still let events in after each one. It has no new constant.

**An idea for rule 4 from a review, not tried:** choose the next look by how many events the last one brought, as network drivers of Linux do (NAPI). A look that brings
many shortens the way to the next one, a look that brings few or none makes it longer, between two limits. **Timers and the look at other workers need limits of their own,** because both hang
on the same clock today: a longer way between looks for events must neither delay a timer nor the help for a stuck worker.

- **What it can cost:** events wait up to 64 short turns longer in the kernel, and then behind the same queue as before.
- **Judged alone,** with the same runs as the others: replies/s with 5,000 connections and 64 bytes at least 1.00 of Tokio, and p99
  and p99.9 of all cells at most 1.03 of the prototype without it.

### How it will be judged

**Added on 2026-12-28, before run 2 was read:** rules 1 and 4 are final only after a cell with 8 busy workers. p99 there is 1.7 to 1.9 of
Tokio's, and rule 4 makes the batches of events larger, which could add to it.

Fixed before it is built. Rules 1 and 3 are judged first, without rule 2. Each judgement is two runs on GitHub's runners with
two workers, six hosts and five rounds each, with Tokio, one worker and the present prototype in every round. Then 1, 2, 4, 8
and 16 workers on machines with whole cores.

| | Rule |
| --- | --- |
| Gain | CPU at 20,000 requests/s with 64 and 1,000 connections and at 5,000 requests/s: at most 0.90 of Tokio in both runs |
| No loss | p99 and p99.9 in all paced, busy and blocked cells at most 1.03 of the present prototype. Replies/s and p99 of the closed cells at least 0.98 and at most 1.03 of it |
| A load that jumps | `jumping-load`: 5,000 and 120,000 requests/s in turn, 50 ms each, 1,000 connections. p50, p99 and p99.9 at most 1.03 of the present prototype |
| Irregular long requests | `one-long-in-200` and `one-long-in-2000`: 20,000 requests/s on 64 connections, where about one in so many computes for 1 to 5 ms. The same limit |
| The promise | A lone task behind a blocked one waits at most 1.1 ms at p99, two behind it as well |
| Each rule alone | One that gains less than 2% of the CPU leaves the code |
| Many workers | The same low rate costs with 16 workers at most 1.10 of that with one |

**Rule 2 is a variant of its own and comes last.** In both cells with irregular long requests, p50, p99 and p99.9 have to stay within
1.03 of the variant without it, and p99 must not be worse than Tokio's. One long request in 2,000 leaves most of them with
no other in the 50 ms before, so that a memory of long turns does not help. If it fails there, it goes, whatever it saves.

- p99.9 is reported for each cell, also where p99 passes. With one long request in 200 it consists of the long ones themselves.
- **No constant is tuned on two threads of one core.** 50 µs for rule 2 is the time after which a worker looks for events today, and
  half of the limit for rule 3 is a first value. Machines with whole cores decide about them.

## Run 2: rules 1 and 4

**Fixed before it started.** Two runs with six hosts and five rounds each. All arms in each round:

| Arm | What it is |
| --- | --- |
| tokio, ritsu | References |
| `proto-lazy+6fa2a78d` | `969bbd0e` with only rule 1 reverted, on the branch `measure-before` |
| `proto-lazy+6fa2a78d@h32` | **The same once more.** The option repeats the default. It shows how far two equal arms differ |
| `proto-lazy+969bbd0e` | Rule 1 alone |
| `proto-lazy` | `969bbd0e` with rule 4 on top, on the branch `measure-rules` |
| `proto-lazy@w1` | One worker, the lowest that keeping together can reach |

All server scenarios of the baseline, and the three with a jumping load and with rare long requests. The limits are those
[above](#how-it-will-be-judged). Rule 1 is compared with the arm before it, rule 4 with rule 1. The goal of 0.90 of Tokio applies to all
rules together, so it is reported here and decided later. A rule stays only if it breaks no limit in either run. The counters of
each arm come from separate runs, among them `settles`, which counts how often the place in the event queue changes its worker.

**What a cell can decide.** Changed before the start, after a look at the older runs: at 5,000 requests/s, p99.9 of two seconds is
that of the ten slowest requests. Beside turns of 100 µs it was between 0.26 and 4.37 of Tokio by host, and the medians were nearly
equal, with 1,048 against 1,077 µs in one run. So that cell is not shown to be behind Tokio.

- Loads with a fixed rate now run for ten seconds in each round.
- If the two equal arms differ by more than 3% in a cell, that value cannot judge a limit of 1.03 in this run. It is reported as
  undecided. If it is undecided in both runs, that cell alone is repeated with four times the rounds, once, and then judged
  against the larger of 1.03 and what the equal arms differ by.
- **All arms of the prototype share one base,** changed before the start. The commit of rule 1 and the one before it fail a test for
  the halves of a stream on Linux, and a version that fails a test is not measured. Between that and the fix, the way in which
  operations wait on a source was rewritten too. In the files of the scheduler, `6fa2a78d` equals the commit before rule 1.

**When a version counts as checked.** An exception, agreed with the coordinator before the start. A complete run of Checks that is started
by hand sets `RITSU_PROOF_FRESH`, and the tests of two scripts of the CI inherited it. So its first job fails for every
commit from before the fix. A version counts as passed if

- every job except `first` succeeded, and
- `first` failed only in `test_token` of `test-ci-run.py` and in seven tests of `test-cached-verus.py`, and both pass on a Mac at that
  commit without the variable.
- For `6fa2a78d` one broken link in `docs/decisions.md` is allowed too. It points to a heading that went with rule 1, and
  that commit never goes to main.

Every other failure stops the run.

| Version | [Checks](https://github.com/mkusaka/ritsu/actions/workflows/ci.yml) | `first`, on GitHub | The same on a Mac, as for a push |
| --- | --- | --- | --- |
| `6fa2a78d` | [52269515188](https://github.com/mkusaka/ritsu/actions/runs/52269515188) | Only the failures above. shear, similar and deny pass | selection, coverage, shear and deny pass |
| `969bbd0e` | [52269619964](https://github.com/mkusaka/ritsu/actions/runs/52269619964) | Only the failures above. decisions, shear, similar and deny pass | selection, coverage, decisions, shear and deny pass |
| `e6ceda56` | [52268521673](https://github.com/mkusaka/ritsu/actions/runs/52268521673) | The same | The same |

With the variable, exactly the seven tests of `test-cached-verus.py` fail on the Mac as well, at all three. `similar` fails there with
thousands of pairs, because the Mac has another build of the tool, so only its result on GitHub counts.

## Run 2: the result

**Rules 1 and 4 both go.** [First part](https://github.com/mkusaka/ritsu/actions/runs/52279050664), [second part](https://github.com/mkusaka/ritsu/actions/runs/52304339773), twelve
hosts, bursts, two workers. Ratios to the version before, median of the hosts, first / second part. In brackets the lowest and highest of all hosts:

| Rule | Cell | Result | Limit |
| --- | --- | --- | --- |
| 1 | CPU in the cells with a fixed rate | 1.00 to 1.05, saved nowhere | At least 2% less |
| 1 | p99 beside a busy worker | **2.03 / 1.52** (1.13-2.47) | 1.03 |
| 1 | p99, one long request in 2,000 | **1.12 / 1.06** (0.88-1.53) | 1.03 |
| 4 | p99, 64 busy connections, 64 bytes | **1.18 / 1.19** (1.01-1.31) | 1.03 |
| 4 | Replies/s, the same | **0.957 / 0.966** (0.91-0.99) | 0.98 |
| 4 | p99, 1,000 busy connections, 64 bytes | 0.89 / 0.89 (0.76-1.00) | 1.03 |
| 4 | p99 and CPU, 5,000 busy connections, 64 bytes | 0.93 / 0.93 and 0.96 / 0.98 | 1.03 |

The two equal arms differed by at most 2% in these cells. p99.9 differed too much between them in many cells and decided nothing.

- **Refuted: that a second worker costs CPU because the place in the event queue changes.** Rule 1 keeps the place, and the CPU stays.
- **Why rule 1 harms p99:** probably that events wait while the one that keeps the place has a turn of 100 µs. Not examined further.
- **Rule 4 helps with many connections and harms with few.** So a fixed number of turns is the wrong form. A next look that depends on how many events came last fits this result, see
  [rule 4](#proposed-design). Not tried.
- **Run 3 is not started,** because it was to test rule 1 with the other kind of load. Its plan stays below. The high p50 of rule 1 on Neoverse-N1 stays unexplained.

### The next question

**One worker needs 0.66 to 0.82 of Tokio's CPU** in most of the cells with a fixed rate, two workers without rule 1 need 1.01 to 1.11. So what counts is how many workers take part in a small load, and not who
holds the place. Candidates, none tried in this form:

| Candidate | Idea |
| --- | --- |
| The lookout | Workers no longer wake for looks. It comes first in any case, see [blocked workers](task-core-blocked.md) |
| A late call, rule 2 | A sleeper is called only when work has really waited |
| As many active workers as the load needs | The number follows the load that was measured shortly before, and the others stay asleep |

## Two workers under a small load

[Harm check](task-core-queues.md#harm-with-two-workers), x64 only, `3950aa20`. CPU per reply of `proto-lazy` divided by the present core's and Tokio's, paired by round, then median within and across six hosts. These are not the spreading ratios or a test of rule 1.

| Arrival | Requests/s | Connections | / present | / Tokio |
| --- | ---: | ---: | ---: | ---: |
| Single | 5,000 | 64 | 1.28 | 1.33 |
| Single | 5,000 | 1,000 | 1.24 | 1.27 |
| Single | 20,000 | 64 | 1.08 | 1.10 |
| Single | 20,000 | 1,000 | 1.06 | 1.08 |
| Bursts | 5,000 | 64 | 1.16 | 1.11 |
| Bursts | 20,000 | 64 | 1.07 | 1.04 |
| Bursts | 20,000 | 1,000 | 1.08 | 1.05 |
| Bursts | 20,000 | 5,000 | 1.05 | 1.01 |
| Bursts, all starts on one worker | 20,000 | 1,000 | 1.36 | 1.04 |

The new core spent more CPU than both in every row. With single requests the gap was widest at 5,000/s. One event queue per worker will replace the shared queue and all its spreading rules; these results do not test that design.

## Run 3: both kinds of load, not started

**Fixed on 2026-12-28, before it started and before run 2 was read.** Run 2 judges the rules for bursts. A rule is adopted only if it also does no harm with
requests that arrive one by one.

| Part | Choice |
| --- | --- |
| Versions | `6fa2a78d` before rule 1, twice, `969bbd0e` with rule 1, `e6ceda56` with rules 1 and 4. The last one only if rule 4 passes run 2 |
| References in the same rounds | tokio, ritsu, and `6fa2a78d` with one worker |
| Single requests | 5,000 and 20,000 requests/s, on 64 and on 1,000 connections |
| Bursts, for comparison | `paced-1000`, `paced-64`, `even-paced` |
| Hosts | Six x64 runners, where both workers share a core, and six arm64 runners of GitHub with four whole cores. Both are free. Each kind is judged alone |
| Size | Two runs, five rounds, ten seconds each |

- **Limit:** with single requests, CPU, p50, p99 and p99.9 at most 1.03 of the version before the rule, in both runs and on both kinds
  of machine. The equal arms decide what a cell can judge, as in run 2.
- **How requests arrive** is measured and shown beside each cell: the share that is sent less than 25 µs after the one before, over all
  connections. A cell with single requests counts only up to 0.1, one with bursts only from 0.5. Both clients report it. A first try gave 0.94 for
  `paced-1000` and 0.77 for `even-paced`, so those are bursts.
- **A late client:** a sample with single requests is refused if the client is more than 100 µs late at p99.
- **If rule 1 wins with bursts and loses with single requests,** a form is looked for that keeps the first without the second. Without one
  it goes.

**Known before the start:** on two Neoverse-N1 machines with single requests, 5,000 requests/s and two whole cores, p50 with rule 1 was 48 to 57 µs in
all twenty rounds, and mostly 36 to 44 without. One worker had 34 to 42. The first guess was one more wake between cores for each request. The counters of both versions with
single requests, on two hosts of each kind, have to show the cause before the rule is judged for good.

**The counters refute that guess,** before run 3 started. [arm64](https://github.com/mkusaka/ritsu/actions/runs/52290434851) and
[x64](https://github.com/mkusaka/ritsu/actions/runs/52291011713), 5,000 single requests in a second, two hosts each: Neoverse-V3 and N2, Xeon 6975P-C and EPYC 7763.

| For each reply | Before rule 1 | With rule 1 |
| --- | ---: | ---: |
| Sleeps | 1.37 to 1.38 | 1.42 to 1.51 |
| Looks at the others | 0.38 | 0.38 |
| Sleeps that end by their limit | 0.19 | 0.21 to 0.26 |
| A sleeper is woken to take a limit | 0.10 to 0.11 | 0.10 to 0.14 |
| Calls, tasks moved | Below 0.01 | Below 0.01 |
| Another worker takes the place in the event queue | Not counted | 0.10 to 0.14 |

- **Only about one request in ten comes with such a wake,** with or without the rule. To explain 12 µs at p50, most would need one. So the cause of
  the slower p50 on the Neoverse-N1 is **still unknown**. None of the four processors here is that one.
- **The place does not stay with single requests.** It changes 500 to 700 times in a second, about as often as a sleeper is woken to take a limit.
  Probably the helper's limit ends while the holder has just begun a turn, and then it takes the free place although nobody is stuck.
- **The look each millisecond does cost sleeps here:** 0.37 to 0.51 for each reply beyond the one that every request needs. That is what
  rule 3 is aimed at.

