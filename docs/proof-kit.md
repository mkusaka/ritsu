# Proving a poll or a work limit

Use these proof-only modules by `#[path]`, not through Cargo. Start with a
production step and a bad edit that must fail. Neither rule needs fairness.

## What did this poll establish?

[Poll](../crates/verus-async/proofs/shared/poll.rs) separates the source's
`Sample` from the caller's `Outcome`. Prove `checked(current,sample,report)`
from the result **and** the post-state. Call `safety` before acting. Input
is not empty. Both kinds of Pending mean **Unknown**: neither a wait nor a
budget interruption permits reuse, idle or end. If the contract of a source says
that Pending without a wake has looked and found nothing, its adapter may project
that case to `ConfirmedEmpty`. It must name the contract as an assumption, as the
[idle probe](tcb.md#http-idle-probe) does; `checked` cannot establish it. Show the current observer
is stored or its wake already committed. `permits` is necessary, not
sufficient: even confirmed TLS EOF does not make a connection reusable.
The idle probe of the HTTP client is not a client of this rule. It takes a
wait without a wake as leave to try the connection, which input arriving just
after the probe can still spoil, and it refuses repeated interruption.

At each suspension, project every outstanding resource by identity. Prove
`returned` at cancellation from the actual receipt and remaining ownership.
`drop_all` lifts this to equal inventories with nothing retained. Use the
inventory at drop, not at the last poll: selection may have transferred a
permit meanwhile. The [environment](../crates/verus-async/temporal/poll_progress.rs)
allows arbitrary repolls, interruptions, spurious wakes, arrivals and drop.
Only `progress` assumes weakly fair uninterrupted service and that a durable
arrival suffices when serviced. Its conclusion includes cancellation.

## How much work can repeat?

Define a [Meter](../crates/verus-async/proofs/shared/work.rs) with coefficients
`a, b, c`, remaining potential and two projections from the same production
call. Count each operation once, including every failed retry. Classify grants
as `Find` or `Elapsed(delta)`; `Other` earns zero. Bound the initial potential
by `c`. Prove `step` for one arbitrary transition. `bound` then gives, for
every prefix, `work + left <= a * finds + b * elapsed + c`. There is no
separate refill operation. You supply the local accounting, not induction,
trace sums or distributivity. Both examples use `a = 1, b = 0`.

| Client and new guarantee | Proof lines before → after | Verus seconds before → after |
| --- | ---: | ---: |
| [TLS read](../crates/verus-async/proofs/tls_poll.rs): current wake on Pending, fresh confirmation for zero on a nonempty buffer, sender loan and descriptor registration returned at their respective cuts | 122 → 176 | 4.451 → 4.234 |
| [Acquire](../crates/verus-async/proofs/acquire_poll.rs): distinguish self-wake with available credit from queued wait; refund or forward a raced grant on drop | 251 → 316 | 1.573 → 1.204 |
| [HTTP/2](../crates/ritsu-http-proto/proofs/h2_streams.rs): PING and SETTINGS acknowledgements plus all RST_STREAM actions ≤ `control_sent` calls + 128, including probe and NO_ERROR exceptions | 1305 → 1338 | 69.285 → 24.585 |
| [Task wake](../crates/verus-async/proofs/wake_work.rs): enqueue decisions including idle cancellation ≤ successful Begin calls + 1 | 41 → 73 | 1.665 → 0.898 |

Stronger, **not shorter**. `wc -l` on the client proof files from `952b045c`
(`transport`, `credit`, `h2_streams`, `lifecycle`) plus new roots, counting
included roots once. Separately: 10 net TLS contract lines and 225 shared
lines including temporal logic. One `verus --time --triggers-mode silent`
verification-time sample per root on shared arm64 macOS, Verus
`0.2026.12.27.fb52791`. After: the linked roots, plus `transport` for TLS.
Different obligations and load; no speed inference.

## What remains trusted

- Verus, vstd, verus-tla, Rust lowering, locks and normal callback return.
  `Source` supplies truthful plaintext, close, current waker and suspension
  observations. Gate and listener identities, complete resource inventories,
  implicit Drop calls and wake delivery are adapter obligations. The locked
  queue operations are verified; `scripts/fair-queue.py` checks wrapper text,
  not compiler-generated futures, panics or the OS.
- Map every real operation, grant and elapsed interval exactly once. Count
  HTTP/2 actions, not socket writes; a driver must retire only actual completed
  controls. Count `apply` decisions, not arbitrary user waker calls or queue
  delivery. No bound on wall time, total external input or thread scheduling.

Run `bash scripts/check.sh affected` and `bash scripts/proof-kit-control.sh`.
The latter changes the TLS loop to report empty after two interrupted checks.
A source limited to one interruption accepts that bug; the real contract
rejects it. `scripts/temporal.sh` also rejects forbidding consecutive interrupts.
