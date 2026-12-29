# One event queue per worker, one lookout

Replacement in `ritsu-core-proto` only. Compare the shared queue by commit, not by a switch. The [tail](task-core-tail.md) remained 200 / 175 µs above present even after equalizing runnable queues. Instead distribute registrations once, before delivery.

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
