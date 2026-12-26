# Follow-up notes

## Correctness and evidence

- Connect concrete queue storage, poll leases, join publication and cancellation to the abstract rights trace. Include detached tasks, unwind and worker shutdown. The shared transition function is only one step of that argument.
- Add a proof for the connection between wake delivery and eventual queue publication before applying FIFO progress to an executor. Model replacement wakers explicitly.
- Keep the mutex publication path until an optimized implementation establishes the iRC11 premises, lifetime and reclamation for real allocations. Audit the experimental verifier before making it a release gate.
- Keep submitted operations alive until driver quiescence. The simulator assumes this at teardown. A native completion backend must enforce it. The current OS backend uses readiness.
- Poll panics in remote jobs become cancellation. Consider a distinct panic result and a policy for panicking destructors. A blocking poll still delays shutdown. Groups own static futures. Borrowing scopes would need a separate lifetime argument.

## Performance and usability

- Measure the cost of separate signal, join and boxed future allocations. Try pooling with identity checks and destructor tests before considering unsafe storage.
- Repeat p99.9 measurements on an isolated host. Collect CPU migrations and allocator overhead. Compare open-loop arrivals with the closed-loop remote wake probe.
- Test skew on movable jobs before adding stealing. Preserve explicit worker placement. Evaluate a shared admission path separately from migration of previously polled tasks.
- Extend CI to other operating systems. Cache pinned tools and isolate the optional iRC11 build. The explicit Actions checkout ref can move between dispatch and checkout.
- Review public error types, cooperative budgets, timer overflow behavior and documentation before publication. The crates remain unpublished.
