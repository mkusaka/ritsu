# Who owns the work of an accepted connection?

**Keep the current defaults.** The proposal to cancel detached work on disconnect
and cut connections at 900 s was withdrawn. Work a handler detaches can outlive
its connection. `max_connection_age` stays one hour: HTTP/1.1 announces close at
a response boundary; the experimental native HTTP/2 driver sends GOAWAY at that age,
[refuses new streams after one round trip](http2-api.md#limits-that-applications-meet)
and lets admitted streams finish under their existing limits. WebSockets are not subject to this age. This is a retirement policy,
not a deadline for active work.

The trial below remains useful for explicit opt-in limits on tasks, retained
bytes, blocking jobs or lifetime. No default connection scope or public opt-in
API is planned by this decision. The trial used a driver guard and one shared,
timed scope per accept and proposed keeping the normal call:

```rust
serve(listener, spawner, ServeConfig::default(), shutdown, handler).await?
```

No scope argument, separate request task or new required setting. Ordinary
`spawner.spawn(work)` inside setup or a handler inherits the limit on the new
core. Detaching gives up the result, not the charge. For a recoverable refusal,
`Scope::current().unwrap().try_spawn(work)` in a served handler returns the
unstarted future on failure. These are trial semantics, not a migration plan
or a contract of today's server or a manually driven `ServerConnection`.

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
unjoined drivers; `running_handlers` also names unfinished handlers whose H2
driver can already be gone. Neither reports explicitly independent work. Dropping `serve` cancels without
waiting. Bounds require a polled supervisor independent of stuck workers.

## What is bounded today

| Path | What its defaults bound |
| --- | --- |
| Public HTTP/1.1 | [Server phases](../crates/ritsu-http/src/server.rs) and [wait budgets](../crates/ritsu-http/src/server_wait.rs): 60 s awaiting the next request's first byte, 10 s for a partial head, and 30 s per body piece with 600 s cumulative read time and a minimum body rate. The body stopwatch excludes handler time between reads. A running read gets at most one cooperative budget after expiry; later reads do not refill. Partial writes and flushes have 30 s stalls and a minimum response rate charged against write/flush time, not handler time. Drain is bounded separately (64 KiB/1 s). |
| Experimental native HTTP/2 | [Driver](../crates/ritsu-http/src/h2/driver.rs) and [stream machine](../crates/ritsu-http-proto/src/h2/streams/machine.rs): wire idle and fixed 10 s frame, field-block, preface and SETTINGS deadlines, body and write stall/rate checks, and a separate 300 s stream age. Read and write pace use real time while demand is pending; at connection age it sends GOAWAY and, at most 10 s later, admits nothing more. |
| WebSocket after upgrade | The HTTP exchange ends. [WebSocket deadlines](../crates/ritsu-ws/README.md) govern its own I/O, not the total session age. |

**Still open:** HTTP/1.1 has no whole-exchange or handler deadline. A handler
can wait indefinitely without doing I/O, and a productive response with no end
can run indefinitely. An H2 stream gets no time bound from connection age
alone; the HTTP/2 driver's separate stream limit requests cancellation, not
preemption. None of these limits ends forgotten detached work, interrupts a
non-returning poll or running blocking job, or caps an entire upgraded session.
See the [phase audit](http-deadlines.md#where-the-deadlines-live).

## Why not a hard default cutoff?

Source comparison checked 2027-01-01; dates below are commit dates. None of
these defaults combines a hard 900 s connection cutoff with cancellation of
independent work.

| Source | What it does |
| --- | --- |
| Go `net/http` (2026-02-10) | [`Request.Context`](https://github.com/golang/go/blob/d90b98e65320778f3b1f99a6951ab20f04d218b3/src/net/http/request.go#L341-L357) is canceled when the client connection closes, an HTTP/2 request is canceled, or the handler returns. That is a signal, not termination of a [separately started goroutine](https://github.com/golang/go/blob/d90b98e65320778f3b1f99a6951ab20f04d218b3/src/runtime/proc.go#L5290-L5308); it must observe cancellation. [`http.Server`](https://github.com/golang/go/blob/d90b98e65320778f3b1f99a6951ab20f04d218b3/src/net/http/server.go#L2964-L3075) has phase/idle timeouts but no maximum connection age. |
| Tokio (2026-12-20) | Dropping the [`JoinHandle`](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/task/join.rs#L12-L36) detaches a spawned task; the handle is not its lifetime owner. |
| grpc-go (2026-02-13) | [Age and grace](https://github.com/grpc/grpc-go/blob/782f2de44f597af18a120527e7682a6670d84289/keepalive/keepalive.go#L60-L82) default to infinity. A configured age starts [drain](https://github.com/grpc/grpc-go/blob/782f2de44f597af18a120527e7682a6670d84289/internal/transport/http2_server.go#L1217-L1229); the separate grace can force close. |
| Tonic (2026-12-15) | [Age and grace are unset](https://github.com/hyperium/tonic/blob/37c6ece9efcdd3b3c6caf2f8ecad502c2ca0b2b9/tonic/src/transport/server/mod.rs#L146-L170). In this revision, [age alone starts graceful shutdown](https://github.com/hyperium/tonic/blob/37c6ece9efcdd3b3c6caf2f8ecad502c2ca0b2b9/tonic/src/transport/server/mod.rs#L974-L990); with grace set, the age timer instead force-closes at age plus grace without itself starting drain at age ([dispatch](https://github.com/hyperium/tonic/blob/37c6ece9efcdd3b3c6caf2f8ecad502c2ca0b2b9/tonic/src/transport/server/mod.rs#L1034-L1047)). |
| Envoy (2026-01-13) | [`max_connection_duration`](https://github.com/envoyproxy/envoy/blob/6d9bb7d9a85d616b220d1f8fe67b61f82bbdb8d3/api/envoy/config/core/v3/protocol.proto#L323-L328) is unset by default. On an HTTP/2 connection, configured expiry [starts drain](https://github.com/envoyproxy/envoy/blob/6d9bb7d9a85d616b220d1f8fe67b61f82bbdb8d3/source/common/http/conn_manager_impl.cc#L779-L805), with a [shutdown notice before the final GOAWAY](https://github.com/envoyproxy/envoy/blob/6d9bb7d9a85d616b220d1f8fe67b61f82bbdb8d3/source/common/http/conn_manager_impl.cc#L1676-L1682). |
| nginx (2026-02-04) | [`keepalive_time`](https://github.com/nginx/nginx/blob/1f57d8dc9d386b46ba7e156e25345b70843e7f55/src/http/ngx_http_core_module.c#L3894-L3895) defaults to one hour. Its [HTTP/1 check disables reuse](https://github.com/nginx/nginx/blob/1f57d8dc9d386b46ba7e156e25345b70843e7f55/src/http/ngx_http_core_module.c#L1354-L1364); HTTP/2 [checks while admitting a new stream](https://github.com/nginx/nginx/blob/1f57d8dc9d386b46ba7e156e25345b70843e7f55/src/http/v2/ngx_http_v2.c#L1323-L1361) and sends GOAWAY after admitting that stream, rather than timing out transfers. |

## Trial lifecycle and refusal rules (not defaults)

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

If an opt-in form is pursued, implement and test the outer wait, drain/permit
transfer, protocol and job hooks it needs on the migrated server. Race admission against
expiry and shutdown, check charge conservation and no post-seal entry, and
exercise long transfers, reset, upgrade and reconnect under saturation. Reject
on escaped work, early refund or starvation even if the performance gates pass.
