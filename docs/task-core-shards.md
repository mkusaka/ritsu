# One event queue per worker, one lookout

Replacement in `ritsu-core-proto` only. Compare the shared queue by commit, not by a switch. The [tail](task-core-tail.md) remained 200 / 175 µs above present even after equalizing runnable queues. Instead distribute registrations once, before delivery.

## Decision after the free runs, 2026-12-29

**Keep the present core. Do not buy a larger run yet.** The sharded candidate repairs the blocked-worker notification gap, but misses the small-load CPU condition against both references. It also loses some tail comparisons against the shared prototype. None of the three diagnostics is a replacement. The 8/12-worker gates, a shutdown proof and a long soak remain open. The next experiment should reduce periodic lookout returns without delaying rescue, not reorder ordinary steals. Qualify the 16 KiB client separately before using that cell to attribute server costs.

### Checks and bounds

- Full Linux and Windows [52423306240](https://github.com/mkusaka/ritsu/actions/runs/52423306240) passed at `fbf94c51`; [macOS 52416810042](https://github.com/mkusaka/ritsu/actions/runs/52416810042) passed at `1040f266`. Earlier failures: a native target check outside the macOS selection paths, then Cargo Shear's unlinked historical `duty.rs`. The worker watcher moved to `proofs/historical`; the unchanged historical proof and its 41 negative controls do not prove the replacement. Placement likewise has no production client.
- [52417531272](https://github.com/mkusaka/ritsu/actions/runs/52417531272) passed all five Linux test configurations and both counter configurations. The 90-minute limit stopped the busy-CPU repeat after three configurations. [52432197379](https://github.com/mkusaka/ritsu/actions/runs/52432197379) finished `lazy-role,spread-home`: 300 rounds each of net and runtime in **each** of four configurations, with the workflow's existing long-waker cadence. Miri rejected observing epoll from epoll. `f21d6a4d` keeps scan service there without nesting; [52434876890](https://github.com/mkusaka/ritsu/actions/runs/52434876890) passed both Miri modes. No Miri coverage of nested descriptors. The timed-out job's standalone syscall-count step was not repeated.
- Dedicated Linux job 162197646197: 500 lone-child starts, help p50/p99/max **626/834/861 µs**. For 1/2/8 blocked workers, 200 observations each: socket maxima **696/779/614 µs**, lateness maxima for 5 ms timers **80/49/42 µs**. Measured to the callback, not a resumed poll. Run explicitly with `cargo +1.101.0 test --locked --release -p ritsu-core-proto --test lookout -- --include-ignored --test-threads 1 --nocapture`. The original untimed progress tests still run normally.
- After measurement, three local macOS tests at `bc344862` distinguished the swaps listed at `a6fb7b86`. Returning before join left the thread-local destructor unfinished (`Err(Empty)`). There is no longer a watcher handoff on retirement; delivering before clearing the sleep bit instead hid the worker while a waker blocked. Finally a failed replacement clone retains the previous waker in the disarmed cell: if the task then finishes, detach owns both destructors. The output observed the old waker already destroyed only with the swap. The test supplies the clone error at `Cells::wait` without a raw waker. All three swaps failed, all three originals passed. These checks are not a proof or a rerun of the OS suites on the reporting commit.

### Equal arms first

The protocol below was committed at `474d7581`. Timing and count windows are separate. Three free hosts per architecture, no paid runs. x64 [52438932340](https://github.com/mkusaka/ritsu/actions/runs/52438932340) returned all three artifacts but its summary importer read `help.csv` as timing data. Reproduced `KeyError: runtime`, skipped that file and regenerated the report locally. Only the importer changed for arm64 [52453911151](https://github.com/mkusaka/ritsu/actions/runs/52453911151). Of 77 scenario/metric combinations, **28 x64 and 33 arm64** passed the duplicate gate. Saturated comparison arms can reduce this further. A missing verdict is not a pass.

All decided screen misses below are candidate/reference, with `cpu` in CPU time per reply. For each reference use the screen's 1.03 ceiling and 0.98 busy throughput floor; no decided throughput miss. For the owner's small-load condition select the lower median-of-host-medians reference before reading candidate ratios, except `one-worker` uses Tokio. For example, at 64 connections the 5k singles miss Tokio on x64 and the 20k bursts miss present Ritsu on arm64. At 1,000 connections x64 single-5000 CPU observed 1.245 vs present and 1.257 vs Tokio, **undecided** (duplicates 1.006/1.037/1.067).

| Architecture and reference | CPU misses by scenario | Latency misses by scenario |
| --- | --- | --- |
| x64, present | paced-64 1.0573; paced-1000 1.0568; busy-worker 1.0402; blocked-worker 1.5229; one-worker-paced 1.3514; jumping-load 1.1008; one-long-in-200 1.0658; one-long-in-2000 1.0726; single-20000 1.0760; single-5000-64 1.2487; single-20000-64 1.0835 | single-20000 p99 1.0520 |
| x64, Tokio | paced-64 1.0566; blocked-worker 1.4384; jumping-load 1.0920; one-long-in-200 1.0354; one-long-in-2000 1.0557; single-20000 1.1142; single-5000-64 1.3164; single-20000-64 1.1409 | busy-worker p50 1.1790; one-long-in-200 p99 1.1399 and p99.9 1.0567 |
| x64, shared prototype | blocked-worker 1.3852; jumping-load 1.0537 | busy-worker p50 1.1371; blocked-worker p99 1.1399; one-long-in-200 p99 1.1535 and p99.9 1.0461 |
| arm64, present | paced-64 1.2554; paced-5000 1.0708; even-paced 1.1144; busy-worker 1.0350; one-worker-paced 1.3409; jumping-load 1.0942; one-long-in-200 1.0879; one-long-in-2000 1.1304; single-5000 1.03016 | one-worker-paced p50 1.0312 |
| arm64, Tokio | paced-64 1.0701; paced-5000 1.0450; even-paced 1.1394; one-worker-paced 1.0511; jumping-load 1.0941; one-long-in-200 1.0345; one-long-in-2000 1.0366; single-5000 1.0770; single-20000 1.0372 | one-worker-paced p99 1.0426; one-long-in-200 p50 1.0347; one-long-in-2000 p99 1.4630; single-20000 p99 1.0765 |
| arm64, shared prototype | even-paced 1.0343 | blocked-worker p99 1.1734; one-worker-paced p99 1.0795; one-long-in-200 p50 1.0448 and p99 1.1483; one-long-in-2000 p99 1.6633 |

Blocked-worker p99 vs present/Tokio was 0.00190/0.00186 x64 and 0.00180/0.00176 arm64. For 5,000 busy connections (report only), x64 64 B p99 was 0.9582 of present and 0.7700 of shared; arm64 16 KiB observed 1.0491 and 0.8348 respectively but missed the duplicate gate. Other 5,000 p99 comparisons, including Tokio, lacked valid pairs. At 1,000 and 16 KiB, x64 had 5/0/0 valid duplicate rounds, so there is no x64 throughput verdict.

### What costs CPU?

Ablations [x64 52470164738](https://github.com/mkusaka/ritsu/actions/runs/52470164738) and [arm64 52480928237](https://github.com/mkusaka/ritsu/actions/runs/52480928237) passed the duplicate gate for **8/29 and 6/29** metrics. CPU ratios to unchanged below, in order even-paced, paced-1000, single-5000, single-20000. A `?` is descriptive only.

| Revision | x64 | arm64 |
| --- | --- | --- |
| `30a9b74c` no ordinary steals | .989 / 1.011 / 1.001 / .993 | .950? / 1.113? / 1.012? / .997 |
| `3aeb5ac6` local look first | 1.012 / 1.024 / 1.010 / 1.029 | 1.009? / .981? / 1.019? / 1.028 |
| `c576e947` no lookout or delivery threads | .809 / .926 / .817 / .929 | .927? / .937? / .913? / .972 |

Only removing the auxiliary threads saved substantial CPU on x64. This measures the whole intervention, not CPU in the lookout thread alone. **No cross-architecture cause passed the preregistered rule.** The 16 KiB ablation also lacked valid client pairs. Removing recovery is not viable: the blocked-worker p99 ratios observed without it were 313 and 601 (both undecided). No ordinary steals raised arm64 paced-1000 p99 to 1.114. No evidence supports changing the steal order.

Other decided ablation misses versus unchanged: no ordinary steals raised even-paced p50 to 1.091 x64 and paced-1000 p50 to 1.066 arm64, blocked-worker p50 to 1.037 on both. No lookout raised x64 even-paced/blocked-worker p50 to 1.03042/1.057. Against present, x64 no ordinary steals and local-first respectively missed CPU at even-paced 1.190/1.208, paced-1000 1.065/1.090, single-5000 1.141/1.203 and single-20000 1.052/1.071. No ordinary steals also missed p50 vs present at x64 even-paced 1.067, arm64 paced-1000 1.040 and arm64 blocked-worker 1.045. No other decided intervention misses; no Tokio arm in these diagnostics.

Screen counts summed across 63 windows per architecture: x64 **4,441 requests, 3,058 attempts, 225 already resumed, 1,444 resumed moves out of 907,104 total moves**; arm64 **3,092 / 2,043 / 105 / 902 of 1,035,959**. Coalescing means these are not one-to-one. At 1,000 and 16 KiB, median assisted moves/reply were only .00006/.00002. At 5k singles lookout returns/reply were .485/.493, moves/reply .00016/.00090. The loaded Mac's high assistance counts did not reproduce on Linux.

## Rights and progress

- First registration takes the next shard in rotation regardless of who accepted. Its key identifies the shard and a never-reused local entry. A moving task does not move the registration. Each worker waits on its own queue including its interrupt, and checks it after 64 turns or 50 µs under load so runnable work cannot starve I/O. Each timer stays in its original store; an earlier remote deadline interrupts its owner.
- Owner and lookout serialize fetch through publication on each shard. Only the owner can wait there; the lookout tries without waiting. Publish the whole batch of detached socket and timer wakers before calling any. Remove one at a time; neither a lock nor fetch permission crosses a callback. A stuck callback owns just that call. Cancellation cannot retract a claimed call.
- Keep the sleep bit and recheck after publishing it (no lost enqueue), FIFO and bounded half steals (skew), pinned alternation (local progress) and turn counters (detect blocking). A steal transfers runnable entries, never a running or pinned task. Only Begin gives poll permission. Keep offers for parallel work until skew counts justify removing them.
- One lookout compares **all** awake turn counters every 400 µs. Two identical observations start help (nominally within 800 µs, not an OS scheduling bound). Wake a sleeper for stranded runnable work; busy workers also take a share. Watch only stalled event descriptors in an outer queue and honor their timer heads. Further arrivals need not wait for a scan. Drop the subscription on progress or sleep; a stale observation cannot take a sleeping owner's bell. Before indefinite rest publish intent and recheck all asleep; the first worker out must rearm before calling user code.
- Even with all workers blocked, deliver notifications (target 20 ms), not polls. Keep arbitrary callbacks off the lookout; two delivery threads consume rescued calls, not watches. If both block, further callbacks need a returning thread. Shutdown closes admission, interrupts all queues and delivery waits, accounts for auxiliary threads within the same deadline and reports stuck calls. No forced interruption of user code.

## Removed and unproved

No shared role race, lazy/eager waiter, attendance transfer, private fallback bell, global timer scan, batch recovery for placement, Shortest, Surplus, Stay, Home, neighbour levelling, worker watcher, relief or limited sleeps. No second watchdog. The old idle and placement proofs do not establish this protocol. Outstanding: sleep/rearm and offers, nested wait and return races, unique fetch and callback accounting, timer interrupt, help progress and shutdown including thread creation failure. Task rights are unchanged; that is not a composition proof.

## Regression checks

The two-worker trial at 1,000 busy connections moved p99 from 1.53–1.74 to 0.90–1.07 of the better reference, not a measurement of this implementation. The old `only_a_spread_batch_goes_to_other_workers` assertion goes with the spread settings: there is no batch push to select. Its timer load now checks zero pushes. The historical placement and duty sources are proof fixtures, not scheduler code. The two former expected failures about lost watches and serial stall detection are now positive obligations.

- With the scope tests running in parallel, `metrics::observations` saw 40,991 polls instead of 40,000. A private registry exercises the same retirement and summation without including other runtimes.
- The blocked-waker Shuttle case exceeded one million steps at seed 155 here. In 62,475 iterations the lookout saw shard zero as both subscribed and asleep, with an expired timer and 200 µs left to the next scan. It could not take the gate but still waited on that past deadline. On a missed gate or sleep, remove both the subscription and deadline until the next scan. All 300 seeds × 15 orders passed. This reproduces the mechanism, not the exact schedule of the earlier trial's seed 7.

## Counter experiment, fixed before collecting

No wall-clock or CPU comparison on the shared Mac. Two workers; every `perf/baseline.py` `EVERY` cell. Three 2 s count windows after 500 ms warmup per arm: immediate rest (the `refactor(proto)` commit before quiet scans), its identical repeat and rest only after 25 consecutive unchanged all-asleep scans. Use `defaults_client` for bursts and `multicore_client` for singles. Report median outer wait returns per completed reply, worker fetches, migrations and steals separately. The diagnostic target for the new arm is at most 0.55 lookout returns per reply at 5k and 0.15 at 20k without blocking, and zero continuing scans at idle. A busy or blocked cell is descriptive. Nothing here judges speed, tails or CPU. Require free Linux runs for those.

### Mac counts (not a speed comparison)

`server proto 2` with `proto-lazy,proto-counters`, client protocol of `prototype_work`, three rounds, rotating arm order. One connection setup failed with `AddrNotAvailable`; kept completed windows and spaced subsequent starts to avoid exhausting local ports. Each entry below is a median of three ratios. Returns include scans, interrupts and real arrivals at assisted shards. Fetches include nonblocking and assisted fetches, moves count stolen entries (possibly repeatedly), migrations count changes of poll worker. The last five columns are for quiet rest only.

| Cell | Lookout returns per reply: immediate / equal / quiet | Fetches | Migrations | Moves | Assisted event batches | Sleeps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| closed-64-64 | .078 / .096 / .080 | .431 | .150 | .212 | .034 | .187 |
| closed-1000-64 | .069 / .067 / .083 | .275 | .305 | .428 | .046 | .009 |
| closed-5000-64 | .050 / .056 / .046 | .185 | .438 | .342 | .028 | .004 |
| closed-64-16384 | .151 / .123 / .136 | .581 | .079 | .166 | .080 | .252 |
| closed-1000-16384 | .180 / .160 / .134 | .512 | .442 | .576 | .095 | .044 |
| closed-5000-16384 | .170 / .160 / .133 | .379 | .440 | .749 | .088 | .000 |
| paced-64 | .115 / .120 / .106 | .562 | .150 | .210 | .042 | .346 |
| paced-1000 | .071 / .087 / .100 | .336 | .373 | .420 | .061 | .088 |
| paced-5000 | .103 / .110 / .093 | .344 | .512 | .415 | .058 | .120 |
| even-paced | .351 / .362 / .290 | 1.159 | .269 | .239 | .028 | .756 |
| busy-worker | .381 / .279 / .327 | 1.063 | .142 | .304 | .163 | .059 |
| blocked-worker | .500 / .501 / .475 | 1.379 | .238 | .245 | .269 | .622 |
| one-worker-closed | .093 / .079 / .081 | .278 | .281 | .351 | .044 | .046 |
| one-worker-paced | .122 / .135 / .100 | .453 | .378 | .358 | .033 | .176 |
| jumping-load | .208 / .201 / .187 | .615 | .382 | .332 | .021 | .362 |
| one-long-in-200 | .180 / .168 / .183 | .587 | .162 | .292 | .072 | .137 |
| one-long-in-2000 | .113 / .112 / .102 | .461 | .137 | .231 | .044 | .224 |
| single-5000 | .402 / .435 / .279 | 1.114 | .320 | .253 | .023 | .884 |
| single-20000 | .077 / .113 / .073 | .322 | .353 | .371 | .035 | .104 |
| single-5000-64 | .307 / .328 / .225 | .845 | .226 | .360 | .029 | .493 |
| single-20000-64 | .120 / .116 / .111 | .512 | .165 | .279 | .031 | .259 |

The plain 5k and 20k cells meet the count targets; `one-long-in-200` does not if included at 20k. `an_idle_runtime_with_a_socket_rests` observed zero further scans. Equal runs vary substantially; do not infer CPU parity with no lookout. Quiet rest checks turns even for sleeping workers, so an entire request between looks resets the idle count. It still scans for about 10 ms after activity ends.

**What the counts cannot settle.** The present core never steals a started connection. Here `paced-1000` has .420 moves and .373 migrations, but `single-20000` also has .371 and .353. They do not identify stealing immediately after a burst as the CPU cause. At 1,000 busy connections, 16 KiB has .512 fetches and .576 moves versus .275 and .428 at 64 B. This is neither x64 nor a breakdown of CPU. Do not change steal order on this evidence. The discriminating comparison needs separate free arm64 runs with and without stealing and a local look before stealing, plus singles and skew controls, before attributing CPU. No such ablation is in the runtime.

### Follow-up counters, fixed before collecting

Same Mac count protocol, two identical instrumented arms in alternating order for three rounds. `even-paced`, `paced-1000`, `single-5000`, `single-20000`, `closed-1000-64`, `closed-1000-16384`, `blocked-worker`. Split foreign queue lock attempts and moved entries between lookout-directed help and ordinary searches. Count the first ordinary search after a turn separately (there may be a driver look in between). If those searches do not account for at least half the moves on both burst cells in both arms, reject them as the dominant source of transfers here. This cannot measure Linux CPU or cache misses.

| Cell | Search locks/reply | All moves/reply | Help moves/reply | First search share of moves |
| --- | ---: | ---: | ---: | ---: |
| even-paced | .186 / .174 | .231 / .243 | .039 / .048 | .561 / .415 |
| paced-1000 | .041 / .034 | .404 / .364 | .223 / .212 | .374 / .375 |
| single-5000 | .029 / .043 | .234 / .248 | .113 / .125 | .467 / .469 |
| single-20000 | .022 / .029 | .298 / .296 | .223 / .165 | .224 / .325 |
| closed-1000-64 | .011 / .011 | .384 / .382 | .307 / .303 | .183 / .174 |
| closed-1000-16384 | .007 / .005 | .689 / .592 | .633 / .535 | .078 / .088 |
| blocked-worker | .162 / .178 | .275 / .266 | .068 / .064 | .520 / .525 |

**Reject immediate search as the dominant source here.** Medians taken independently, including the within-window share. The present core does not migrate started tasks. On this loaded Mac the lookout prompted most moves in the large busy cell. A preempted worker can look blocked and can already be running again by the steal. Separate stale help requests from true stalls on free runners before changing policy.

**Earlier x64 data, not this code.** In trial run 52393059726, five paired rounds per host at 1,000 connections and 16 KiB, `@a1` CPU/reply over `@a5` was 1.102 / 1.117 / 1.010; `@a1` replies/s over shared `@a0` were .902 / .907 / .973. Without lookout, replies/s over present were 1.075 / 1.061 / 1.061. The busiest client medians were .909 / .858 / .893 for `@a1`, so treat this only as a clue. The artifact has no per-thread CPU or help counts. The difference includes effects on workers, not just CPU spent on the lookout thread.

## Free-run diagnostics, fixed before running

Use `any` (21 cells) for the screen below, with a multicore closed client on the two non-server CPUs. Reject a closed pair if either client's busiest thread exceeds 90%. Independently gate each metric on each host by the median paired equal-arm ratio in [0.97, 1.03] and three valid rounds or more. Require all three hosts for a verdict. Report uncertain ratios as observations only. The benchmark's `one` mode constrains only present Ritsu. Do not interpret it as matching queue placement. One separate instrumented 10 s window per host after timing: count requests, attempts and moves, and attempts and moves where the target's turn had advanced since the most recently published request. A refresh may hide progress. Do not equate an empty steal with a resumed worker.

For ablations use the same machines, order of architectures, host count, windows, rounds, pairing and gates. Eight cells: even-paced, paced-1000, single-5000, single-20000, one-worker-closed, closed-1000-64, closed-1000-16384 and blocked-worker. In order: present Ritsu, unmodified candidate, duplicate candidate at default haul 32, no ordinary steal (including the park check), local driver look before ordinary search, and no lookout. Only measurement commits, no new options. Disabling the lookout removes callback threads too and is not an eligible fix. Attribute a cost to an intervention only for a repeatable CPU drop of more than 3% versus unchanged on both architectures, or on x64 alone for the x64 large-payload question. Require throughput to rise by more than 2% there to explain lost throughput. Count a tradeoff, not a solution, if p99 rises. Do not infer causation from stale counts alone.

## Free screen, fixed before running

Two workers, three hosts each on free Ubuntu 24.04 x64 then arm64, one run at a time. Five 10 s rounds per host, all prototype cells including singles, bursts, blocked, skew, 64 B and 16 KiB. Arms: `ritsu,tokio,proto-lazy+9969686a,proto-lazy+9969686a@h32,proto-lazy`. The two controls have the same default haul of 32. `9969686a` has the unchanged core of `b7f21f26` and the same benchmark sources as the candidate. If rebased, use the commit `test(proto): use a common harness for the shared and sharded revisions` and check `git diff --exit-code CONTROL HEAD -- perf/baseline/src` before dispatch. Judge duplicate first: over 3% apart or fewer than three valid paired rounds is undecided; exclude saturated closed clients (>90%). Median paired ratios within host then median across hosts per architecture. Against main require CPU and p99 ≤1.03, busy replies/s ≥0.98, fixed-rate p50 and p99.9 ≤1.03. Report 5,000-connection p99 separately. Also apply the [owner's conditions](task-core.md#conditions-for-replacing-the-present-core) independently. Count lookout wait returns per completed reply separately from timings. No paid run or default change.
