# Can one clock cover sleeping workers?

Experiment only. Compare `lazy-role` with the same build plus `lookout-watch`.
No change to default policy. These are design estimates before counts, for two
workers and one persistent stall, not guarantees about scheduling.

| Form | Periodic wake budget per active second | Movable child / unattended socket |
| --- | --- | --- |
| Control (0106, 0160) | about 1,000 worker + 100 lookout | about 1 ms / 1 ms |
| A: confirm unchanged turn twice | 100 lookout | up to 20 ms / 20 ms |
| B: signal on first at-risk enqueue or abandonment of event role, check every 1 ms until clear | 0 extra when clear, up to 1,000 fast ticks plus arm signals; keep 100 rescue ticks when all awake | about 1 ms / 1 ms after arming |
| C: offer on first observation, check event role too | 100 lookout plus calls for work or missing waiter | up to 10 ms / 10 ms |

All rest at zero after quiet; startup and leaving rest add a signal and a
1 ms baseline. Counts exclude genuine traffic and spurious wakes. With all
workers stuck, all forms still need two observations for socket/timer rescue;
none can poll a child. B must cover a newly queued singleton **and** a busy
worker losing its event role. A registered socket need not be ready. Arming
on each such transition could signal 5,000 times/s for 5k serial traffic;
arming on registration alone never rests with open sockets. This also needs
a new registration/recheck proof. See [rest costs](decisions.md) 0133 and
[Go 1.24 and Tokio 1.55](task-core-blocked.md#what-others-do): we have no
system-call marker. Like [latches](research-light-load.md#which-work-can-disappear),
reuse existing pending work and coalesced calls. Choose C over A: no extra
clock, possibly one unnecessary call for a progressing owner, but halve the
sampling delay. Keep 0186's leave before callbacks and busy patrol for
workers that never sleep.

**For users.** With a free sleeping worker, one blocking task can now leave
a movable task or an unattended socket waiting roughly 10 ms instead of
roughly 1 ms before help is requested. An existing socket waiter need not
wait for that check. These are normal sampling intervals, not deadlines:
thread starvation, repeated races or a blocking callback on the lookout can
delay help indefinitely. Pinned tasks still wait for their own worker.

## Counts, not timings

Stable 1.101.0 debug, macOS arm64, one run per arm on the lane from
`87f2c5bc`. Two workers, one local TCP connection after rest, 1,000
checked one-byte echoes per cell. Serial waits for each reply; paced also
sleeps 200 µs before sending (not a fixed arrival rate); busy pipelines
100 at once. The separate CI busy-worker case competes with computation.

| Load / arm | Worker looks/reply | Limited sleeps/reply | Lookout wakes/reply | Queue locks/reply | Gate locks/reply |
| --- | ---: | ---: | ---: | ---: | ---: |
| Serial control | .074 | .719 | .005 | 7.117 | 3.288 |
| Serial C | 0 | 0 | .004 | 5.986 | 3.986 |
| Paced control | .634 | 1.054 | .031 | 9.741 | 4.000 |
| Paced C | 0 | 0 | .030 | 6.000 | 4.000 |
| Busy control | .008 | .068 | .002 | .277 | .130 |
| Busy C | 0 | 0 | .002 | .244 | .170 |

Both arms: **0 worker looks, 0 worker re-parks and 0 lookout wakes**
in a settled idle second with an open connection. `limited_sleeps` counts
all waits with a patrol deadline: `sleep_look` alone misses event waits,
and `limits` counts ended limits. Gate locks count worker entry/exit, not
condition-variable reacquisition. Burst batching changes polls/reply. No
CPU or latency conclusion follows from these samples.

```sh
for features in counters,lazy-role counters,lazy-role,lookout-watch; do
  cargo +stable test --locked -p ritsu-core-proto --features "$features" --test counters -- --nocapture
done
```

## What the proof does not cover

No gate transition, seat operation or ordering changed. C selects the
existing unwatched `Duty` path only at the standard interval outside
models; `watch(None)` and other intervals keep their meanings. On a
nonquiet `Wait` sample the lookout releases the gate, calls `attend` for
an unclaimed event role and offers even a single movable task via the
usual search protocol. A stale hint grants no poll right: the thief
rechecks the queue under lock. Only `Collect` with zero sleepers can
rescue events, as before. The [gate proof](core-park-proof.md#rest-and-rescue-on-the-shared-event-queue)
does not establish progress for C. Still to prove: mixed activity cannot
rest through an outstanding need, repeated samples eventually observe a
persistent queue or missing role, a sampled hint can issue an offer debt,
and calls, role acquisition and steals make progress despite races and
shutdown. This needs scheduling and visibility assumptions and a lookout
that returns from foreign wakers. The new child and socket regressions are
real-thread tests, not a liveness proof. A blocked rescue callback now
also risks suppressing help after a worker goes back to sleep.

## CI screen fixed before measurement

After integration on the experiment ref, run both architectures separately:

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref exp/lookout-watches -f runner="$runner" -f groups='["any"]' \
    -f only='single-5000(-64)?|single-20000(-64)?|even-paced|paced-64|busy-worker|blocked-worker|closed-64-64' \
    -f runtimes=ritsu,tokio,proto-lazy,proto-lazy@w2,proto-lazy-watch \
    -f workers=2 -f hosts='[1,2,3]' -f rounds=8 -f window=10000 -f checks=true
done
```

Official stable 1.101.0, no counters for the traffic comparison, 500 ms
warmup, 10 s fixed-rate windows and 2 s closed. The separate rescue probe
requires one move per child and ≥98% rounds with calls, ≤2% with patrols
for C (the reverse for control); report child and socket-gap p99. Pair equal
completed fixed-rate loads (within 1%) by host, scenario and round; median paired ratios per host then
median of three hosts, report ranges. Failed checks, missing replies, fewer
than three valid pairs per host, single launch lag p99 above 100 µs or
control duplicate CPU/reply outside ±3% on any host: inconclusive.
Predict >3% lower CPU/reply vs lazy on both 5k singles. Separately require
light CPU/reply within 3% of the better of present and Tokio, no more than
3% CPU or throughput regression vs lazy elsewhere, p99 ≤1.03× lazy on
ordinary traffic, blocked-worker p99 ≤2× lazy and ≤20 ms. Require zero
settled idle wakes and all-blocked socket/timer checks within 20 ms. A
passing screen only warrants more study, not replacement.
