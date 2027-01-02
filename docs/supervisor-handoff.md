# What costs CPU when the listener waits on its caller?

## Before timing

[Design and hostile schedules](supervisor-design.md). Use the round-four
`b49c2505` runtime sources and successful-service [binding](fresh-lifecycle.md#which-thread-accepts)
for direct comparability. Exercise the same transformations on the pinned
client-isolation source separately. This is not a claim that the moving
stream already implements its socket-lifetime contract.

- Isolate first: compare one and two workers, same two server CPUs, caller
  versus worker scheduler CPU from `/proc/.../schedstat`, plus separate
  thread CPU clock probes of the listener polls, the signal back to the
  caller, seat, accept, reap, spawn and child polls. Record an empty probe.
  These scopes can nest; never sum parent and child. Count in another
  rebuilt sysroot with wake stacks, lock retries, role wins and futex
  outcomes. No wall gaps, no timing the counted build. Predict the extra
  worker dominates and reaping is below the saving required to match Tokio.
- Then at most two screens, C before B. Each uses five free GitHub hosts
  per architecture, official Rust 1.101.0, present, moving, Tokio and one
  trial, separate client CPU, paired reversed/rotated A/B labels, five
  rounds per label. H1 64 B in/out, 16 lanes, 500/s, two seconds, both
  fresh and reused. Checked counts including closes, no errors, client CPU
  ≤90%, launch p99 ≤100 µs. Pair only common valid rounds (≥3 per label
  on every host). Average label medians per host, median paired ratios
  separately per architecture. No repeats to recover a miss.
- On **both** architectures require fresh CPU ≤1.03× present and ≤1.00×
  Tokio, p99 no higher than either or unchanged moving. Reused CPU and
  p99 must not regress beyond the moving duplicate spread (median absolute
  A/B difference relative to their mean). Require zero lost help, held
  p99 ≤3 ms on each host, no-help median ≥25 ms, and passing shutdown,
  drain, admission and proof controls with detected faults. Missing evidence
  cannot pass. No production change or new round on a miss.
