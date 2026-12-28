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

## Free screen, fixed before running

Two workers, three hosts each on free Ubuntu 24.04 x64 then arm64, one run at a time. Five 10 s rounds per host, all prototype cells including singles, bursts, blocked, skew, 64 B and 16 KiB. Arms: ritsu, tokio, proto-lazy+aa126466, duplicate of that commit with identical defaults, proto-lazy. Judge duplicate first: over 3% apart or fewer than three valid paired rounds is undecided; exclude saturated closed clients (>90%). Median paired ratios within host then median across hosts per architecture. Against main require CPU and p99 ≤1.03, busy replies/s ≥0.98, fixed-rate p50 and p99.9 ≤1.03. Report 5,000-connection p99 separately. Also apply the [owner's conditions](task-core.md#conditions-for-replacing-the-present-core) independently. Count lookout wait returns per completed reply separately from timings. No paid run or default change.
