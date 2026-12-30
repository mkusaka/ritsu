# Who owns the work of an accepted connection?

**Recommend a driver guard and one shared, timed scope per accept.** Give the
server a way to end it from outside a blocked driver. Keep the normal call:

```rust
serve(listener, spawner, ServeConfig::default(), shutdown, handler).await?
```

No scope argument, separate request task or new required setting. Ordinary
`spawner.spawn(work)` inside setup or a handler inherits the limit on the new
core. Detaching gives up the result, not the charge. For a recoverable refusal,
`Scope::current().unwrap().try_spawn(work)` in a served handler returns the
unstarted future on failure. This is a proposal for migration, **not** the
contract of today's server or of a manually driven `ServerConnection`.

## Control: what ends today

At `c0fa0319`, [accept_loop](../crates/ritsu-http/src/serve.rs) takes a permit
before accept (default 1,024; zero invalid; excess waits in the backlog). One
accepted socket can wait for runtime space in `JoinSet::spawn_wait`, racing
shutdown. A closed runtime ends serving with an error. The set owns one boxed
driver per accepted and admitted socket. Its `Seat` releases the permit on drop;
the peer key remains until join. Setup including TLS runs inside it (10 s).

[HTTP/1](../crates/ritsu-http/src/server.rs) awaits handlers inline, one
exchange at a time. Defaults include 60 s idle, 10 s headers, 1 MiB body,
30 s body inactivity and writes, 600 s total body, rate checks and 64 KiB/1 s
drain. The one-hour age informs reuse, not a kill timer for user code. The
[opt-in HTTP/2 path](../crates/ritsu-http/src/h2/driver.rs) owns stream tasks
in its own set (up to 100 streams), with refusal/reset and protocol accounting;
`serve_requests` has a shared 512 MiB protocol budget. Neither set registers
arbitrary handler spawns. Driver destruction drops inline work and requests
cancellation of owned tasks, not independent tasks, moved exchanges, upgraded
streams handed off elsewhere or pool jobs. A handler that never returns need
not notice peer EOF. A disconnected socket is not itself a cancellation signal.

Shutdown drops the listener, signals closing, joins for 30 s, then aborts and
allows 5 s for cleanup (abort token cuts grace short). `running` reports
unjoined drivers, not their escaped work. Dropping `serve` cancels without
waiting. Bounds require a polled supervisor independent of stuck workers.

## Proposed lifecycle and refusal rules

1. Keep the permit and create the owner immediately after accept, before setup.
   Move the guard into the driver future **before** admission, not on first
   poll. Use `Scope::spawn_wait` raced against stop and age for this one outer
   wait, then `JoinSet::add` and store the budget beside the key. Stop or expiry
   drops the pending socket and guard; distinguish listener/runtime closure
   from peer timeout. Descendants never wait for space by default.
2. Count **128 live tasks** including driver, reservations and stream handlers.
   Task 129 or a full runtime returns `Full` on ordinary spawn; use `try_spawn`
   plus `add` for protocol children so refusal is visible before dispatch.
   No retry loop. Keep stream-local cancellation on reset; a flat peer scope
   alone does not stop detached grandchildren on a stream reset. Keep shorter
   protocol limits. A new request does not renew the budget.
3. Charge **16 MiB retained capacity** before growing protocol storage, including
   queues and backing buffers, not slice lengths. Carry charges through sharing,
   transfer and last release. Also reserve shared storage, rolling back on either
   failure. Keep control and receive-credit reserves. At 1,024 peers the local
   caps alone allow 16 GiB; retain the shared 512 MiB ceiling for H2. For local
   resource refusal before work starts, send bounded 503 and close only if safe
   on HTTP/1, otherwise close; refuse an unstarted H2 stream, reset a started
   one or close on connection failure. Never imply safe replay after effects.
4. Allow **one queued or running blocking job**. Wire runtime pool entry points
   to try the room then the bounded queue; return the unrun closure and refund
   on refusal. Carry context explicitly into pool callbacks. Skip cancelled
   queued jobs when dequeued; running jobs keep their charge until return.
5. At **900 s from accept**, observed disconnect, driver exit (including unwind
   or drop), or forced shutdown, seal entry before sweeping even detached tasks.
   Cap stage deadlines by remaining age; signal GOAWAY before expiry. Age is a
   new hard cancellation request even during a download or upgrade. Grace still
   permits active work until the earlier cut. At that cut or server drop use
   the peer map to stop scopes directly, not just abort drivers. Make duplicate
   stops harmless, disarm the alarm and distinguish disconnect from expiry in
   reports. Do not change `Scope::close`, which only closes admission.
6. Keep the permit and peer record through **both** driver join and last charge.
   Add a drain notification on sealed plus zero outstanding reservations,
   tasks, jobs and bytes. Reap while waiting for permits too, or a full server
   could deadlock. After cleanup report undrained peers and transfer the permit
   to runtime cleanup until drained. Never block a worker on join. A running
   poll may finish successfully; an infinite poll, destructor or job cannot be
   preempted. The bound is on admission, not time to physical destruction.

This covers cooperative application code using the managed paths, not a
sandbox. Raw threads, deliberate fresh scopes, uncharged heap, OS buffers,
external executors and irreversible effects need separate controls. A saved
spawner used outside the polling context does not carry the peer. Audit every
handoff, including upgrades, before enabling this; genuinely independent work
must have another explicit, bounded owner. Reconnects need aggregate limits.

## Alternatives and costs

Costs below are **scope work**, not total HTTP costs. Compare to the control
above (zero scope allocations or atomics). Keep the [prior art and adoption
gates](research-isolation.md#next-cost-and-gate-proposal): like-for-like
keep-alive, churn and overload on multiple hosts, including help latency.

| Design | Per connection | Per request | Why or why not |
| --- | --- | --- | --- |
| Shared timed owner | One open plus driver entry and stop below | Inline: zero new scope opens, task entries or timer operations; add polls, charges and children as below | One aggregate cap across concurrent streams and successive requests |
| Alternative 1: timed owner per request instead | No scope cost for setup or idle time | One open, root entry and stop per request, even on keep-alive | Leaves setup outside and multiplies limits by concurrency; 100 streams could admit 12,800 tasks. Nesting needs parent accounting too |
| Alternative 2: server tracks direct handles only | Reuse existing set, zero scope opens or scope atomics | Inline zero; each tracked child needs a set entry (amortized storage) and an abort reference (one Arc increment/decrement pair if retained separately) | Cannot see ordinary detached descendants or bound their jobs and bytes; explicit registration changes every caller |

**Allocation observation.** Stable 1.101.0, macOS arm64 debug, `test-clock`, one
run of `task_cost::connection_request_allocations` on this base plus tests.
Submitter allocator calls/requested bytes: all four limits **7/840 open**, first
16 KiB charge and tiny task **7/696**, 128 serial repeats **128/12,288**,
128 held **155/22,760**, full **0/0**. Task-only control respectively 2/336,
4/288, 128/12,288, 137/18,176, 0/0. First submit models driver admission,
not its actual size. The guard moves inline. No per-request allocation for
reusing a scope or a charge itself. Index growth, worker cleanup, timer delivery,
HTTP storage and real driver sizes are not predicted by the serial sample.

**Atomic accounting by inspection**, successful uncontended path, not instruction
counts. Count an Arc clone and matching drop as two reference-count RMWs.
Exclude allocator, lock internals, scheduler, timer backend and last-drop fences:

- Open: one spawner clone for `Time`, one weak increment for `Bell`, two Arc
  clones for the server's `Scope` copy (homes and limit): four increments and
  corresponding releases, plus acquiring the initial spawner if cloned. One
  alarm. Stop: one `Term::end` atomic store, a limit clone/drop for `Rest`, a
  task reference pair per swept member and state-dependent abort traffic.
  At most 64 members per pass; more work can allocate a cleanup task.
- Driver or spawned child: two end loads (`refuses`, `Term::enter`), one limit
  and one membership reference pair (four RMWs), task room and index each
  locked on entry and exit. Each scoped poll adds one limit pair, including
  polls spanning multiple inline requests. A request served within an existing
  poll with no new charge or child adds **zero** scope atomics. A stream task
  adds the child cost. `Scope::current()` adds two reference pairs if called.
- Each successful `try_charge` on an existing budget adds one end load, one
  room pair and two room lock sections through release. A trial job adds two
  end loads (admission and execution), room and limit pairs plus pool costs.
  Thus costs scale with retained allocations and work, not just request count.

## Evidence and remaining gate

[Five test-only cases](../crates/ritsu-core-proto/src/scope.rs) passed with
real prototype workers. `accepted` substitutes a future for the socket driver,
uses immediate admission, and returns the server's scope copy and handle.
Repeated spawns hit `Full` 128 times after 127 detached children; normal return
released a running child's 4 KiB; abort left a blocked child overdue until its
poll yielded; the external grace cut stopped a child despite a blocked driver;
runtime shutdown drained both. The fixture maps disconnect to `Late` and polls
counters in tests. These are not wire tests, proofs or speed measurements.

```sh
cargo +stable test --locked -p ritsu-http --lib serve::tests
cargo +stable test --locked -p ritsu-core-proto --lib accepted_
cargo +stable test --locked -p ritsu-core-proto --features test-clock --lib --test task_cost connection_ -- --nocapture
```

Before adoption implement and test the outer wait, drain/permit transfer,
protocol and job hooks above on the migrated server. Race admission against
expiry and shutdown, check charge conservation and no post-seal entry, and
exercise long transfers, reset, upgrade and reconnect under saturation. Reject
on escaped work, early refund or starvation even if the performance gates pass.
