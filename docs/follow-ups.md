# Follow-up notes

## Correctness and evidence

- Connect concrete queue storage, poll leases, join publication and cancellation to the abstract rights trace. Include detached tasks, unwind and worker shutdown. The shared transition function is only one step of that argument.
- Add a proof for the connection between wake delivery and eventual queue publication before applying FIFO progress to an executor. Model replacement wakers explicitly.
- Keep the mutex publication path until an optimized implementation establishes the iRC11 premises, lifetime and reclamation for real allocations. Audit the experimental verifier before making it a release gate.
- Keep submitted operations alive until driver quiescence. The simulator assumes this at teardown. A native completion backend must enforce it. The current OS backend uses readiness.
- Poll panics in remote jobs become cancellation. Consider a distinct panic result and a policy for panicking destructors. A blocking poll still delays shutdown. Groups own static futures. Borrowing scopes would need a separate lifetime argument.

## Performance and usability

- Measure cold starts, mixed result types, large values and stale-waker cache misses. Local reuse currently retains up to 256 empty pairs. Consider a single-allocation cold path only with a pinning and lifetime argument.
- Repeat p99.9 measurements on an isolated host. Collect CPU migrations and allocator overhead. Compare open-loop arrivals with the closed-loop remote wake probe.
- Measure peer notification and victim scan costs under balanced many-core loads. Consider targeted idle-worker notifications and a lock-free ready queue only with a park protocol and ordering proof. Keep started tasks on their owner.
- Extend CI to other operating systems. Cache pinned tools and isolate the optional iRC11 build. The explicit Actions checkout ref can move between dispatch and checkout.
- Review public error types, cooperative budgets, timer overflow behavior and documentation before publication. The crates remain unpublished.
