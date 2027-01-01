# What should end with a connection?

**Trial only: one owner at accept, one shared `Scope`, no waiting for capacity.**
The [default proposal was withdrawn](accept-scope.md): disconnect does not end
independent detached work, and there is no hard connection deadline. In the
opt-in trial, close alone left 128 tasks and 16 MiB charged; the owner's sweep
drained both without runtime shutdown. A running blocking job still held its
place and bytes until it returned. Opening all four limits cost **five extra
allocations, none extra per warm serial submission** (run, below).

## What would rule each design out?

Predictions unless marked run. Require one simple interface; compare safety first,
then healthy p99 and blocked-worker help, then CPU/goodput, then extra machinery.

| Drop it if… | Alternative and trade-off | Proposal |
| --- | --- | --- |
| Work survives a disconnect | Close the existing scope only. Cheap, but all 128 sleepers survived (run); sufficient only if another owner already cancels and drains them. | reject |
| A charge escapes, is reused early or admission waits for capacity | One timed scope with a unique owner. No capacity queue ahead of a healthy peer; one timer and a task index, no scheduler change. Require the CI bounds below. | try next |
| It needs separate heaps or gates for ordinary handlers | Actor or process per peer. Stronger containment for untrusted code, but serial gates can delay unrelated streams and isolation costs memory. Revisit for third-party code. | reject |
| A burst can exceed a hard bound before feedback | Adaptive credits or priorities alone. Could save wasted work but adds feedback and scheduling policy. Revisit above hard caps if useful throughput collapses. | reject |
| We cannot tell what cancelling will free or undo | Cancel the largest holder under pressure. Could rescue neighbours; needs continuous attribution and application semantics. Revisit for explicitly cancellable, side-effect-free work. | reject |

## Trial contract (inference, not defaults)

- At accept, reserve under the server ceiling before TLS. Keep the existing
  backlog policy; after a validated HTTP/1 request use a bounded 503 and close
  if safe, otherwise close. For HTTP/2 refuse before dispatch, not after a
  side effect; preserve control space and already advertised receive credit.
- Trial **128 live tasks including the driver, 16 MiB retained protocol capacity,
  one queued or running blocking job, 15 minutes absolute age**. The first two
  fit [100 streams plus helpers](http2-design.md#proposed-defaults-and-boundary-tests),
  not a promise that every stream fits. One job leaves seven of eight resolver
  threads for others if that pool is otherwise idle. Age is a trial of three
  five-minute request windows, not a measured optimum. Keep shorter stage,
  idle and request deadlines; cap each by remaining age, send GOAWAY before
  expiry. The hard cutoff was not kept as a default; long downloads and
  upgrades would still need separate coverage for an opt-in form.
- Take bytes **before** growth, transfer the charge with the backing storage
  through replies and cleanup. Reject on any failed try; unwind earlier charges.
  Do not count a slice length, a body hint, arbitrary user heap or TLS as covered.
  At 1,024 connections the sum could be 16 GiB: keep the 512 MiB protocol
  ceiling too (at most 32 full shares, fewer after reserves). Limit runtime tasks
  and pool queues independently. A connection is not a principal: keep a bounded
  anonymous reserve and [authenticated budgets](fair-admission.md#how-to-apply-the-cap)
  across reconnects. No IP key or eviction of still-charged identities.
- Reset cancels that stream's subtree, not its siblings. On EOF, panic or expiry,
  seal the connection and cancel even detached descendants. Transfer cleanup to
  the runtime; only declare drained when futures, buffers and jobs are gone.
  Never block a worker joining a closure. A stuck poll or job may never drain;
  hold its server charge, report it, never count the timeout as a refund.

## What ran

[Owner and job tests](../crates/ritsu-core-proto/src/scope.rs) use the real core,
not sockets. `Connection` owns a timed `Scope`; drop calls the private expiry
path and disarms the timer even if a job retains the scope. This trial reports
disconnect as `Late`; production must distinguish it from expiry. [Term](../crates/ritsu-core-proto/src/term.rs)
serializes task entry with end; the sweep aborts up to 64 per turn (read).
One child detached before its parent returned. With 127 more pending, the next
spawn and excess byte failed. After close alone: 128 and 16,777,216; after
owner drop and drain: 0 and 0. These are reservations, not allocated payloads.

`Scope::block` waits (read). Instead the trial tries the job room and a bounded
pool submission. A full pool returned the place; an expired scope refused all
three resources. A queued closure skipped its body after disconnect; one past
the start check ran on, holding one job and 4,096 bytes even without a receiver.
After pool shutdown both counters were zero. No forced interruption or rollback.

[Allocation test](../crates/ritsu-core-proto/tests/task_cost.rs), stable 1.101.0,
debug macOS arm64, three runs, each arm a fresh one-worker runtime, one warm-up
open/drop. Same 16 KiB charge call and future (no byte cap in control). Calls /
requested bytes on the submitter only, ranges across runs (base `633ff09d`
plus these tests):

| Operation | Task cap only | All four |
| --- | ---: | ---: |
| Open | 2 / 320 | 7 / 824 |
| First submit | 4 / 288 | 7–8 / 696–760 |
| Each of 128 subsequent serial submits | 1 / 96 | 1 / 96 |
| 128 held at once, total | 137–138 / 18,176–20,224 | 155–158 / 22,528–26,112 |
| One more while full | 0 / 0 | 0 / 0 |

Held batches in order: 138/20224, 137/18176, 138/20224 versus 156/23040,
155/22528, 158/26112. The refused future returned its charge; abort and join
returned the other 128. Queue growth can vary. No worker, join, job, payload or wire costs in the counts;
no inference of equal CPU or latency. Reproduce from the root:

```sh
cargo +stable test --locked -p ritsu-core-proto --lib --test task_cost connection_ -- --nocapture
```

## What transfers from other systems (read, not run)

- [workerd IoContext](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/io-context.h#L190) separates background drain from cancellation. Hibernation cancels reentry but keeps abort watchers: draining would wait for shutdown itself. Take the lifetime owner, like [KJ TaskSet](https://github.com/capnproto/capnproto/blob/98457486a862a5c3c5220566995370a2468ebc5f/c++/src/kj/async.h#L1048), not actor handoff.
  [Isolate and request limits](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/limit-enforcer.h#L31) are distinct interfaces, not evidence of hard Rust heap limits. [Input and output gates](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/io-gate.h#L13) serialize delivery and hide unfinished writes; neither bounds retained bytes.
- [celld](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/logic/isolate.rs#L160) counts queued plus running turns for placement, affiliated requests for node admission, then maps refusal to 503 after accept. Refusing all ingress under pressure also stopped routing. Keep refusal capacity separate; borrow the [pure policy / effects split](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/Cargo.toml#L1), not another crate.
- PostgreSQL [ResourceOwner](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/backend/utils/resowner/resowner.c#L637) releases children first in phases; [memory contexts](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/backend/utils/mmgr/mcxt.c#L406) reset whole trees. Use that order, not bulk free across live I/O.
  [Statement timeout](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/doc/src/sgml/config.sgml#L10856) is per statement and off by default. Raising [connection slots](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/doc/src/sgml/config.sgml#L715) costs shared memory; [transaction pooling](https://github.com/pgbouncer/pgbouncer/blob/edbf639307eaa27dcf1ae38363f7032baaaed920/doc/config.md#L83) reuses backends instead. Pool jobs, not peer identity.
- Chromium [site isolation](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/docs/process_model_and_site_isolation.md#L27) contains renderer failure. Its [rule of two](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/docs/security/rule-of-2.md) rules out unsafe, privileged handling of untrusted input together. Stay in safe Rust; a scope is no sandbox.
  [Blink](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/third_party/blink/renderer/platform/scheduler/main_thread/main_thread_scheduler_impl.cc#L2808) ranks input high; [SequenceManager](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/base/task/sequence_manager/task_queue_selector.cc#L172) picks pending priorities. Neither can rescue a refused task.
- Erlang checks [heap size at collection](https://github.com/erlang/otp/blob/1e6efc923178b325414e23094f1a87053c28c5a1/erts/preloaded/src/erlang.erl#L8305); charge before allocation instead. Use [temporary child](https://github.com/erlang/otp/blob/1e6efc923178b325414e23094f1a87053c28c5a1/lib/stdlib/src/supervisor.erl#L214) semantics, not [restart](../crates/ritsu-core-proto/src/supervise.rs) after a possibly committed request.
- [Java](https://github.com/openjdk/jdk/blob/c52c4f88544f73fc7be1a87ea964603bcba28a73/src/java.base/share/classes/java/util/concurrent/StructuredTaskScopeImpl.java#L281) cancels on incomplete join at close; [Swift](https://github.com/swiftlang/swift/blob/6228f6664b2322eb531f7f50b416650618600585/stdlib/public/Concurrency/TaskGroup.swift#L190) cancels then awaits remaining children on error. [Trio](https://github.com/python-trio/trio/blob/793f2671244b31ceec3c9159dba9545c275e493c/src/trio/_core/_run.py#L1243) includes pending starts in nursery exit. Count reservations too, not just running children.

**Authors' claims only.** [DAGOR](https://arxiv.org/pdf/1806.04075) sheds by inherited priorities using queue delay; [Breakwater](https://www.usenix.org/system/files/osdi20-cho.pdf) grants server credits and speculates about demand. Neither signal counts idle buffers.
[Protego](https://www.usenix.org/system/files/nsdi23-cho-inho.pdf) uses marginal throughput and aborts at contended locks; [Aequitas](https://www.mosharaf.com/wp-content/uploads/aequitas-sigcomm22.pdf) downgrades excess traffic under weighted fair queuing. Downgrading still consumes space.
[Atropos](https://yigonghu.github.io/paper/sosp25-atropos.pdf) estimates relief per task and invokes application cancellation. As in [inbound versus outbound cancellation](https://arxiv.org/pdf/2608.21489), abandoning a wait need not stop the computation. Do not promise instant relief.

## Rust cross-check (read, not run)

Pins from [Cargo.lock](../Cargo.lock) and [the baseline](../perf/baseline/Cargo.lock), except the linked WebSocket adapter. What to keep and what still needs testing:

- Tokio 1.55 [JoinSet](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/task/join_set.rs#L381) aborts then joins. tokio-util 0.7.20 [TaskTracker](https://github.com/tokio-rs/tokio/blob/5ec9e6b8d5a7111fe9cd35a637bd8b4e4eb1e483/tokio-util/src/task/task_tracker.rs#L328) can signal closed and empty without keeping outputs, simpler for drain, but close still allows spawning. Keep our admission seal.
  Add the [permit conservation race](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/sync/tests/loom_semaphore_batch.rs#L245) (Tokio fix #8935) across **both** budgets; exercise reentrant descendant wakes outside locks (tokio-util fix #8556) during simultaneous disconnect and expiry.
- smol 2.0.2 delegates to async-executor 1.14.1, which [removes active entries on drop](https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L246). async-task 4.8 [fixed detached leaks](https://github.com/smol-rs/async-task/blob/30e54256c86ab7b31b56072c930e3a9898ec23e0/CHANGELOG.md); count the detached child above, not handles.
  Take async-channel 2.5's `try_send` ownership return. Avoid an admission waiter and event-listener 5.4.2's need to forward abandoned notifications. Preserve async-io 2.7 / polling 3.12 delete-before-drop and mio 1.2.6's ordering requirement on deregistration; test a late event after reconnect.
- Hyper 1.13.1 sets [200 streams](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h2/server.rs#L69), not a job limit. h2 0.4.21 [fixed reset eviction](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/CHANGELOG.md): test oldest versus newest with retained jobs and refused streams. Keep protocol reset accounting separate from live work.
  httparse 1.10.1 bounds header slots; http-body 1.1 offers a size hint, not a capacity charge. rustls 0.23.49 limits plaintext and TLS queues separately; [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite/blob/76e10f08c488eb0032f136c7c56a437cd30164c2/src/lib.rs#L346) can accept a write yet need a later flush. Keep charges through buffered writes, not just `send`.

## Next cost and gate (proposal)

If an [opt-in form](accept-scope.md) is pursued after replacement, keep
`Scope::close` intact. The trial design uses a private owner, fallible job
submission returning the unrun closure, and a drain signal wired to the driver,
stream resets and buffer owners. One timer and three rooms per opted-in
connection, no timer per spawn. No new public knob in this trial. Prove no entry after end and conservation
across reservation, rejection, cancellation and last drop; model concurrent expiry,
disconnect and pool refusal. Timer service, terminating user code and kernel
completion remain assumptions. The tests above are not proofs.

CI only: `python3 perf/multicore/overload.py --workers 1 --fair --out fair.jsonl`
replays the task-only baseline. Add a matched four-limit arm and a disconnect
storm first; the existing command does **not** time this trial. Require every
reserved probe, no residual charges, healthy p99 and CPU/reply within 3%, help
within about 1 ms and ≥90% of calibrated goodput at 10× load. Use the
[overload validity rules](overload.md#cpu-protocol-fixed-before-measurement)
and a separate blocked-worker run. Missing samples or mismatched work do not decide.
