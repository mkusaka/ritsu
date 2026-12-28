# Measuring with many workers

GitHub's runners have two physical cores with two threads each. The
[baseline](baseline.md) therefore says nothing about more than two workers, and
its two workers share one core. This harness compares Ritsu, the new
[task core](task-core.md), Tokio and Go with 1 to 16 workers.

There are no results yet. The first runs only show what the machines offer.

## The rule

[measure.py](../perf/multicore/measure.py) holds the rule and the list of
cells, and prints both before a paid machine starts:

```sh
python3 perf/multicore/measure.py plan
```

They are on main before the first set starts, and a set names its commit. A
change of the rule needs a new set.

## Use

```sh
gh workflow run multicore.yml                 # rehearse on free runners after every change
gh workflow run multicore.yml -f work=probe   # what the machines offer, a few minutes
gh workflow run multicore.yml -f work=test    # one round, says nothing about the runtimes
gh workflow run multicore.yml -f work=second  # what a second worker costs, see second.py
gh workflow run multicore.yml -f work=early -f machines=arm64   # fewer cells, 1, 8 and 16 workers
gh workflow run multicore.yml -f work=early -f commit=HASH   # a commit with green Checks, not the newest
gh workflow run multicore.yml -f work=set     # three jobs for each architecture
```

The script also runs on any idle machine with Ubuntu 24.04:

```sh
perf/multicore/setup.sh
python3 perf/multicore/measure.py run --out results/one --commit "$(git rev-parse HEAD)"
python3 perf/multicore/measure.py report results/*
```

Setup changes limits of the network stack and stops automatic updates, so use a
machine that you can throw away. W workers need W cores for the server, one for
the system and about 1.1 W for the client in closed loops.

## Machines

The workflow asks Ubicloud for 30 virtual CPUs. The first probe found:

| | arm64 | x64 |
| --- | --- | --- |
| Machine | Neoverse-N1 | Amazon m8i.8xlarge, Xeon 6975P-C |
| Cores | 30 with one thread | 16 with two threads |
| A fixed loop on each CPU alone, slowest to fastest | 1.004 | 1.17 |
| Two loops at once show hidden shared cores | none beside CPU 0 | only the sibling that lscpu names |
| Stolen time under full load | 0, but the kernel may not see it | 0 |
| perf counters | cycles, instructions and cache misses | not known yet |
| bpftrace | works | works |

Ubicloud's documentation promises an AMD EPYC with 15 cores for x64. The test
got a third machine, a Ryzen 9 7950X3D under Cloud Hypervisor, for the same
label. There 3.75% of the time was stolen under full load, and CPU 0 shared a
core with CPU 20 instead of CPU 1 as the kernel says. Cores cannot be chosen on
such a machine.

On arm64 the test showed no stolen time, but a loop on all CPUs was up to 1.28
times slower than alone. With 16 workers and 5,000 requests/s every runtime had
a p99 of milliseconds, and threads of the client woke up 0.5 ms late. So the
kernel does not see everything that the host takes. Since then a machine is
judged by its own loops before a set starts, and paced clients never sleep.

With the premium processors turned off, both labels gave Amazon machines that
passed: m8i.8xlarge again for x64, and m9g.8xlarge with 32 cores of Neoverse-V3
for arm64. A loop on all CPUs lost 0.01% of the time on the median CPU.

The report keeps processors apart. x64 stops at 8
workers. With 16 workers on arm64 the client has 13 cores, which is enough for
paced loads and small tests only.

## What each run decides

A paid run starts only with a question here, and with what each answer changes.

**Second worker** (`second`). On GitHub's runners a second worker makes a small
load more expensive, and both workers share one core there.

| Two whole cores against one worker | Then |
| --- | --- |
| Clearly more CPU | Rule 1 of the [balance page](task-core-balance.md), which keeps a small load together, pays on real cores and stays |
| About the same CPU | Most of its gain comes from hardware threads. Its target of 0.90 of Tokio has to change, and p99 decides whether it stays |

Rule 1 landed before this could run. So a commit that only takes it back
(6fa2a78d) answers the question, and the commit below that one (969bbd0e) shows
in the same rounds what the rule saves.
x64 also has the arm with two threads of one core, which shows how much of the
old result it explains.

**Early set** (`early`, arm64). It asks whether the present core scales at all,
before more rules are built on it.

| Result with 8 and 16 workers | Then |
| --- | --- |
| Level with or better than Tokio | The rules go on as planned |
| Clearly worse than Tokio, with waits for locks | The queues or the table of sources are split before any other rule |
| The shared word of offers is written for many replies while all are busy | It gets a rule of its own, because its author expects almost no writes |
| No verdict with 16 workers | These machines cannot answer, and dedicated ones are needed |

The complete set waits until the new rules are in the core.

## Runs and cost

The price is $0.01875 a minute for both machines, and $0.03 if an x64 job gets
the premium processor. The jobs on GitHub's runners are free.

| Run | Work | Paid minutes | Cost, about |
| --- | --- | ---: | ---: |
| [52258792791](https://github.com/mkusaka/ritsu/actions/runs/52258792791) | Probe of both machines | 4 | $0.08 |
| [52260088285](https://github.com/mkusaka/ritsu/actions/runs/52260088285) | Test, one round | 20 | $0.49 |
| [52272060247](https://github.com/mkusaka/ritsu/actions/runs/52272060247) | Probe of both machines, premium off | 4 | $0.08 |
