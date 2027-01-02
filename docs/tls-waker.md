# Borrow the TLS sender's waker

The [cached-waker experiment](https://github.com/mkusaka/ritsu/blob/ee9d3e743b2b98a60439cc1170c47c7de943bba0a4f7adb4981f7d3fd017a7bf/docs/copy-lints.md#fixed-window-trials)
cut 6.44–8.67% of RMWs in the established-record cell, but added a stored
waker. That result does not price construction or memory retained at idle.

Borrow the sender's existing fanout through `futures_task::waker_ref`
(0.3.34) rather than adding a field or retaining another strong reference.
This is the same borrowed-waker API used by the prior Ritsu worker-task
pilot. A transport that clones the borrowed waker still gets an owning
handle to the fanout. No task waker becomes part of the transport's waker:
on every poll the fanout registers the caller for that half, and detach
still clears both slots before delivery. No runtime struct fields change.

The executable handoff model runs the transport wake on either side of a
move between tasks, using the transport's original retained waker. It
requires a post-move wake to reach the new task only, and neither task
nor the transport callback to remain owned by an idle sender. A plant
registers the stale task at the move and must deliver to that stale task
instead. The [TLS proof links](tls-proof.md) still pin registration,
polling, detach and completion order. The conversion of escaped clones
from the borrowed adapter to owning wakers trusts `futures-task`.

## Acceptance screen

[CI](../.github/workflows/cost-map.yml) (`tls_waker=true`) compares `4297a1fc` and this branch
with the exact same pinned `e3da1d81` costgate workload and release compiler
on hosted x86-64 and ARM64. Three interleaved rounds include a same-binary
base duplicate. The established-record cell must retain a measurable RMW
saving. No cell may add instructions; disagreement between base and
base duplicate is inconclusive, not a widened threshold.

`tls-setup` performs and verifies 16 independent pairs of TLS handshakes
with configuration and the first warm-up outside the cost window. Keep
the remainders open and quiescent, and record live requested heap bytes
and inline pair size separately. The counted build tracks allocation and
free sizes, including reallocations; never use it to price instructions.
Neither retained memory column may grow. Pipe endpoints and both TLS
peers are included; this is not process RSS, allocator slack or socket
memory. Record all receipts, including misses, before selecting the
candidate for main. The historical cached result is not a result for
this borrowed implementation.

[Run 53296051131](https://github.com/mkusaka/ritsu/actions/runs/53296051131)
failed before producing paired counts: the saved release image was named
`ordinary`, but the pinned Callgrind reader matches linked addresses only
for `cost-work`. Keep the two builds in separate directories and preserve
that basename. All four cells used the same broken path, so retry the
entire matrix without changing the workloads or acceptance bars.
