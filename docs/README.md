# Reading the Ritsu docs

What is being worked on, open problems and progress: [status](status.md).

For 1.0 proof targets, current evidence and the HTTP/3 choice, see the [proof roadmap](proof-roadmap.md).

For the experimental scheduler, start with the [task core goals, criteria and experiments](task-core.md).

For current behavior, start with the specification:

- [Worker placement, admission and shutdown](runtime.md)
- [Driver and backend defaults](defaults.md)
- [Worker-driven readiness](driver.md)
- [Admission storage and JoinSet keys](storage.md)
- [Checking concurrent operations](checking.md)
- [Runtime and file soak](soak.md)
- [Synchronization and channels](primitives.md)
- [Who can take a channel turn](fair-queue.md)
- [I/O and cancellation](io.md)
- [What the vacancy proofs cover](vacancy-proof.md)
- [Correctness fixes in other async libraries, 2024-12-30 to 2026-12-30](upstream-fixes.md)
- [Known protocol attacks](security-protocols.md)
- [Known bugs of other runtimes, checked against Ritsu](security-runtime.md)
- [Security review of the design: what a program has to do itself, and what planned features need](security-design.md)

A specification says what a caller can rely on, when an operation takes
effect, and what cancellation, failure or shutdown can still change.
State the limits and assumptions next to the guarantee. Link to the code
and its evidence. Say which steps a proof covers, what a test exercises,
and what still depends on the caller, executor or OS.

Keep the history in [record/](record/). Move the original text intact,
including dates, numbers, failed attempts and qualifications. Adjust link
paths for the move. Do not rewrite an old conclusion when the code changes.
Correct it in the specification and link back to the entry. Keep headings
that other pages cite so old links still lead to the evidence.

The entire [progress log](progress.md) is also a record. For the reasons
behind a choice and the alternatives, see the [decision log](decisions.md).
