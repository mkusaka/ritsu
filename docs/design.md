# Ritsu design

## Scope and decisions

On the [replacement rehearsal](task-core-stage2.md), the runtime runs stackless, cooperative Rust futures and can move started Send tasks between workers without moving the futures in memory. The [fixed-core design](stealing.md) moves only unstarted jobs and remains the control until adoption. Keep the local task body pinned, including during registry growth. Only the owner may poll or destroy it. Standard wakers can travel across threads even for a local future. Separate the sendable notification path from the local future and its result. Do not let a queue lock, registry borrow or shared invariant span user poll, wake or destructor code.

Use [async-task](https://github.com/smol-rs/async-task) as the reference for the separation of runnable work, wake handles and completion. Study [async-executor](https://github.com/smol-rs/async-executor) for executor boundaries and [Tokio](https://docs.rs/tokio/latest/tokio/runtime/) for scheduler fairness and shutdown. Start with FIFO and measure wake-to-poll latency before adding LIFO shortcuts. Follow [Monoio](https://github.com/monoio-rs/monoio) for owner-affine execution and [Compio](https://github.com/compio-rs/compio) for completion I/O. These are design references, not dependencies.

## Task protocol

Spawn starts queued. A queue entry is a candidate. Only a successful Begin grants the unique poll permit. Delayed entries for a terminal task must be harmless. Never reuse an identifier while a stale notification could target its replacement. An abort requests cancellation. Dropping the handle requests cancellation unless explicitly detached. A poll already in progress may complete successfully. Cancellation cannot interrupt arbitrary user code.

| State | Input | Next | Obligation |
| --- | --- | --- | --- |
| Idle | Wake | Queued | Publish one runnable |
| Queued | Begin | Running | Grant exclusive poll access |
| Running | Wake | Notified | Remember a later poll |
| Running | Pending | Idle | Release poll access |
| Notified | Pending | Queued | Publish one runnable |
| Running or Notified | Cancel | Cancelling | Wait for the current poll |
| Cancelling | Pending | Terminal | Drop the future once |
| Idle or Queued | Cancel | Terminal | Invalidate runnable and drop once |
| Running, Notified or Cancelling | Ready | Terminal | Resolve the result once |

Other inputs are inert. Publication and wake delivery may take multiple concrete steps. Track the obligation between a state change and insertion, including shutdown, panic and queue pressure. A running task cannot observe a wake that arrives after poll start as already consumed. For each wake epoch, require a later poll covering that epoch or termination, assuming a running executor, terminating polls, eventual notification delivery and service of queued work. Coalescing must preserve the [Waker synchronization guarantee](https://doc.rust-lang.org/std/task/struct.Waker.html). A wake never implies the future must complete.

## Verification architecture

- **verus-async** owns the transition relation, protocol lemmas and progress contracts. Separate unique poll permission from duplicable notification handles. Track result consumption and reclamation separately. Reuse vstd resources and tokenized state machines for linear capabilities. Use [verus-tla](https://github.com/anvil-verifier/verus-tla) for temporal rules. Project each concrete step onto an abstract step or stutter. Rule out infinite internal stuttering with explicit fairness or a decreasing rank. For FIFO, bound the work ahead of a runnable, including remote batches. Assuming fairness of each task would beg the question.
- **verus-memory** owns publication, visibility and reclamation contracts. First use safe Rust locks. Then pin and evaluate the experimental Verus iRC11 backend with positive and negative message-passing examples. Associate release history with an allocation identity and required view. Require matching acquire evidence plus a live lease before access. An exclusive token alone cannot provide synchronization. Separate retirement from reclamation. Account for stale wakers, allocation reuse and counter overflow. See [RustBelt](https://plv.mpi-sws.org/rustbelt/rbrlx/) and [Asterinas](https://arxiv.org/abs/2612.17460).
- **ritsu** composes the two. A migrated runnable must carry both poll permission and a valid memory handoff. Keep non-Send tasks local. Start with owner queues and remote inboxes. Allow work stealing for Send tasks only after measuring skew and proving both obligations.

The Rust toolchain, standard synchronization and pinning, the verifier and its assumptions, external futures, the OS and driver contracts remain explicit boundaries. Keep a ledger of admitted facts, external bodies, unsupported features and which executable paths each proof covers. Never transfer an SC proof to a weaker implementation by changing an ordering. Keep proof-only state out of runtime hot paths.

## I/O and scope contracts

Use a separate operation identity for each in-flight request. Model submission, commit, cancellation request, completion and buffer reclamation independently. Return an owned buffer only after the driver reports no remaining access. Scope exit must drain children or transfer cleanup responsibility. Specify cancellation safety per operation, especially for receive, select and timeout. Use bounded admission with a lossless wake path and a bounded blocking pool for blocking work.
