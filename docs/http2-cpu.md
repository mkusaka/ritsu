# HTTP/2 CPU: empty stream reads

**Adopted after review, not a pass of the original rule.** The owner approved
removing redundant receives after seeing the results. Serial CPU/reply fell
3.5% plain and 5.3% under TLS. The predeclared prediction and acceptance
limit was at least 5% on **both**. Plain missed. The reason for the exception
is the repeatable reduction in calls, lower median CPU in both serial and
cell 9 workloads and no aggregate guard breach in the repeat. Neither a gain
on every host nor a complete latency screen follows from these data.

## What was measured

The [hyper pilot](http2-measure.md) is context, not the denominator. In the
`09c6cba2` trace recorded at `4ac30556`, a serial connection had one successful
socket read then three pending polls per plain reply (four under TLS).
The first pending poll tried, subscribed and tried again. Each later poll
tried again even on an output wake. Over 4,096 replies the original Darwin
trace counted 16,384 / 20,480 empty receives, versus zero for Tokio. This
counts calls, not CPU time or the cost of the native HTTP/2 implementation.

The Linux comparison used the archived `reads` experiment (`c6d27390`,
runtime change `784c78f1`) against `4ac30556`, same harness and fixed client,
locked stable 1.101.0 release, one server worker. Alternate order each round;
take medians of seven valid within-round candidate/control ratios per host,
then medians across qualifying hosts. Trace separately from timing. The
[initial ARM screen](https://github.com/mkusaka/ritsu/actions/runs/52554815671)
cut empty receives per reply **4 → 2 plain and 5 → 2 TLS**. Serial CPU ratios
were 0.827 / 0.866, but HTTP/1.1 and echo failed both CPU (1.157 / 1.113)
and p99 (1.039 / 1.047). That host was not pooled into the repeat.

The [four new ARM hosts](https://github.com/mkusaka/ritsu/actions/runs/52556602648)
used the same limits: primary CPU ≤0.950, other CPU ≤1.030, p99 ≤1.030 and
goodput ≥0.970 everywhere. The archived `dissect.yml` inputs were
`group=reads runner=ubuntu-24.04-arm hosts=[1,2,3,4] runtimes=ritsu only=.* rounds=7 workers=1`.
The measurement workflow is not part of this change.

| Workload | Hosts with seven valid pairs | Goodput | CPU/reply | p99 |
| --- | ---: | ---: | ---: | ---: |
| Serial plain | 4 | 1.022 | **0.965** | 0.980 |
| Serial TLS | 4 | 1.033 | 0.947 | 0.947 |
| Cell 9 plain | 4 | 1.000 | 0.883 | 1.000 |
| Cell 9 TLS | 4 | 1.000 | 0.889 | 0.991 |
| Cell 10 plain | 3 | 1.000 | 0.977 | 0.997 |
| Cell 10 TLS | 2 | 1.000 | 0.968 | 1.028 |
| HTTP/1.1 | 4 | 1.004 | 1.016 | 0.987 |
| Echo | 4 | 1.003 | 1.023 | 0.978 |

Serial CPU host medians ranged from 0.840 to 1.013 plain and 0.794 to
1.019 TLS. Cell 10 is incomplete: host 4 plain and hosts 3 and 4 TLS had
six valid pairs, with p99 ratios 1.261, 0.970 and 1.137 respectively.
Even among complete TLS hosts the p99 ratios were 1.059 and 0.997.
Do not interpret the aggregate guards as individual guarantees.

## Scope of reuse

On epoll and kqueue only, TCP and Unix stream `PollRead` can replay one
confirmed `WouldBlock` into the [retry loop](../crates/ritsu/src/io/readiness.rs)
per poll. A retained listener alone is insufficient: interruption can defer
its recheck. Budget deferral still self-wakes and refreshes; an admitted
poll still settles placement and checks failure on the blocked path. Either
the edge selects the refreshed waker or the poll sees selection and retries
with budget. Until delivery a poll can still return pending with data queued.
Another reader may drain it first, so selection never implies a successful
read. EOF and reset are real receive results. Empty buffers still return zero.

Use one state per task and descriptor. Generic `poll_read_with` invalidates
reuse and still invokes a potentially different operation on budgeted polls.
Writes, fallback and async `read_with` are unchanged; the latter already
awaits its listener. The extra flag in `PollState` and reliance on eventual
driver service are costs. The [subscription checks](readiness-loop.md) do
not prove the new flag invariant or kernel delivery.

## Next experiment, not implemented

1. **Remove the post-subscription receive first.** Keep the first real
   `WouldBlock`. Snapshot a read notification generation before the attempt;
   publish every edge even with no listeners. Install the waiter and compare
   under the notification lock. Sleep only on an unchanged generation with
   the same live registration and no failure. Retry on change, relocation or
   ambiguity; disable the shortcut on counter exhaustion. An edge dispatched
   between the miss and subscription otherwise finds nobody. Neither Linux
   `EPOLLET` nor kqueue `EV_CLEAR` owes a second event for persistent input.
   Test both orders, cancellation, concurrent drain, EOF, failure and budget
   deferral, with a negative control omitting the comparison. An extra shared
   update on busy sockets may cost more than the saved call.
2. **Defer skipping the first miss after a short read.** Tokio 1.55.0
   `poll_evented.rs::poll_read_inner` uses readiness state, not just length.
   A TCP short read can coincide with FIN or urgent data; epoll can combine
   input with RDHUP/error and kqueue can report bytes with `EV_EOF`. Clearing
   that last event can hide EOF forever. Unix ancillary data can split a read
   with bytes still queued. Require a generation-checked readiness latch and
   sticky terminal/urgent indications before considering ordinary bounded TCP
   reads only. Never infer drain from TLS plaintext length.

**New core.** [Io::attempt](../crates/ritsu-core-proto/src/source.rs) already
uses `may_try`, conditional `nothing_left(seen)` and a checked wait. Exclusive
`poll_io` can trust a positive short TCP transfer below 1 GiB only with
`trusts_short`; it is not a model for arbitrary closures. [Hand polling](../crates/ritsu-core-proto/src/source/polling.rs)
tries first and rechecks a fresh subscription because the operation may
change. For a separate stream-only trial, route a fixed receive through
`attempt` with the existing multi-reader ticket and checked wait instead of
the unconditional probes. Preserve budget, broken watches and ticket transfer
on home change. Do not use the single-waiter path for shared readers. Count
its own baseline first; do not transfer the two-call estimate to that core.

**Prediction for rank 1:** serial empty receives 2 → 1 on each transport and
2% less CPU/reply on each. Unchanged counts refute the mechanism; less than
2% refutes the size. **Adoption limit:** require CPU/reply ≤0.990 on each
serial transport, ≤1.030 elsewhere, p99 ≤1.030 and goodput ≥0.970 in every
row, no correctness failures or new exclusions. Compare only rank 1 against
this reuse change, same eight rows, stable locked builds, fixed client,
separate traces and untraced alternating pairs as above. Require four complete
hosts of seven valid pairs per row; report all hosts and exclusions. Missing
pairs or a client bottleneck are inconclusive. Repeat separately on kqueue
before enabling it there; never pool platforms or cores.
