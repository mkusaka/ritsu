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
gh workflow run multicore.yml -f work=probe   # what the machines offer, a few minutes
gh workflow run multicore.yml -f work=test    # one round, says nothing about the runtimes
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

The workflow uses 30 virtual CPUs of Ubicloud. By their documentation these are
15 cores with two threads on x64 and 30 cores on arm64. So x64 stops at 8
workers. With 16 workers on arm64 the client has 13 cores, which is enough for
paced loads and small tests only.

## Runs and cost

The price is $0.01875 a minute for both machines, and $0.03 if an x64 job gets
the premium processor. The jobs on GitHub's runners are free.

| Run | Work | Paid minutes | Cost |
| --- | --- | ---: | ---: |
