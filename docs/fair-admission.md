# Can one busy client take every place?

**Recommendation for `ritsu-http`: keep the shared connection ceiling and
protocol deadlines. Do not guess an IP quota or a tenant split by default.**
For services with known tenants, use one persistent task cap per authenticated
tenant under a server ceiling. In this two-client CPU test that served 1,000
of 1,000 probes instead of 3, at 0.27% lower flood goodput. It needs no
new scheduler queue. The prototype is not today's HTTP runtime. Whether to
expose a key and budget in HTTP, and what to reserve before authentication,
are owner decisions. The measurement below changed no API. Since then
`ritsu-http` has [an optional limit for each address](#a-limit-for-each-address),
off by default.

## A limit for each address

Two things let one client take every connection place. Nothing counted the
connections of an address, and a socket left `max_connections` once its
handler handed it on, so upgrades were free. What has to hold now, each as a
test: a client over its limit is refused while a neighbour is served, every end
of a connection gives the count back, and a handed-out WebSocket, split or
taken back as a stream, keeps its place until it is dropped.

**The count moves with the socket.** Accept registers the socket with the
server's release, and the connection task keeps that registration. The place
goes back when both the socket and the task are gone. A TLS stream, a WebSocket
and split halves own the `TcpStream`, so no handler has to carry a permit.
`into_std` leaves the count. This changes what `max_connections` counts also
where no new setting is used: a program that keeps more than 1,024 sockets has to
raise it. The server says so with `Event::ConnectionLimit`, once each time it
fills up.

The seam is `TcpListener::accept_held` of `ritsu`, hidden and outside the stable
promise. The release is one thin pointer inside the registration, shared by all
sockets of a server (of one address with that limit), so a connection allocates
nothing more and `TcpStream` keeps its size. With the limit for each address
set, the first socket of an address allocates its map entry and release. That
case is not measured.

**`max_connections_per_peer`, default `None`.** The key is the address of the TCP
peer, IPv6 cut to /64 and an IPv4-mapped address read as IPv4. An excess
connection is closed right after accept, without a wait and without a reply, and
counted in `Stats::peer_limit_rejections`. The map of addresses holds no entry
without an open connection, so it is no larger than `max_connections`.

| Server | Connections of one address | Default | After an upgrade |
| --- | --- | --- | --- |
| nginx 1.28.0 | [`limit_conn`](https://github.com/nginx/nginx/blob/release-1.28.0/src/http/modules/ngx_http_limit_conn_module.c), by a configured key, from the first request head on | Off | Counted until the request that became the tunnel ends (read, not run) |
| HAProxy 3.2.0 | [`conn_cur`](https://github.com/haproxy/haproxy/blob/v3.2.0/doc/configuration.txt) of a stick table, by `src`, IPv6 by prefix with `ipmask` | Off | Counted while the session is tracked |
| Envoy 1.36.0 | The [connection limit filter](https://github.com/envoyproxy/envoy/blob/v1.36.0/source/extensions/filters/network/connection_limit/connection_limit.cc) counts a filter chain, not an address | Off | Counted until the connection closes |
| Go 1.25.0 | No limit; [`netutil.LimitListener`](https://github.com/golang/net/blob/v0.43.0/netutil/listen.go) (x/net 0.43.0) counts all | None | The server [stops tracking a hijacked connection](https://github.com/golang/go/blob/go1.25.0/src/net/http/server.go), the listener wrapper counts until `Close` |
| hyper 1.13.1 | No accept loop, so no limit | None | [`Upgraded`](https://github.com/hyperium/hyper/blob/v1.13.1/src/upgrade.rs) goes to the caller, and so does its accounting |

No server compared turns on a limit for each address by itself, and an address
is no identity: one NAT or proxy stands for many users. So the default stays off.

**Input of a peer.** The TCP handshake has validated the address before it is
counted. The map uses the standard library's seeded hasher and has at most
`max_connections` entries. A refusal closes and never waits. No counter shows
how many places handed-out sockets hold: `Stats::connections` counts tasks.

**What it does not do.**

* Behind a reverse proxy every client has the address of the proxy. Ritsu reads
  no forwarding header and no PROXY protocol, so limit at the proxy.
* A client with many IPv4 addresses, or more than one /64, gets a limit for each.
* It counts connections. The shared `protocol_budget` is bounded only through
  them: one HTTP/2 connection may charge 16 MiB, so to keep one address from
  using up 512 MiB the limit has to stay below 32. Handlers, their tasks,
  WebSocket buffers and the rate of new connections are not counted.

**What it costs.** [Checks of
`bd52a907`](https://github.com/mkusaka/ritsu/actions/runs/53281158444) on Linux
x64, with the limit for each address unset, against a run of `45a486bc`
[without the change](https://github.com/mkusaka/ritsu/actions/runs/53262524113).
All are within [their limits](../perf/baseline/limits.csv).

| Count per connection or future | Without | With |
| --- | ---: | ---: |
| `http_connection/open/allocations` | 10.32 | 10.32 |
| `http_connection/open/bytes` | 3,115 | 3,115 |
| `http_connection/idle_new/bytes` | 2,834 | 2,818 |
| `http_connection/idle_used/bytes` | 3,354 | 3,338 |
| `websocket_connection/idle/bytes` | 2,492 | 2,508 |
| `future/echo/bytes` | 576 | 576 |

The registration of a socket grew by 16 bytes, from 272 to 288 on Linux. The
connection task now holds the peer address once, not twice, which is 32 bytes.
Accepting, serving one request and closing took 39,667 instructions against
40,230 without the change (callgrind on arm64, median of five
[runs](https://github.com/mkusaka/ritsu/actions/runs/53272025119); ranges
39,620 to 39,738 and 40,132 to 40,352). It is a count, not a time.

A first form held the place in a field of `TcpStream`, as a shared allocation
for each connection. That added 16 bytes to the stream, 32 to the echo future
(which holds the stream twice) and one allocation, and broke seven limits.

**The counting is proved.** [proofs/seats.rs](../crates/ritsu-http/proofs/seats.rs)
composes the [production steps](../crates/ritsu-http/src/seat_steps.rs) with the
pool's `reserve` and `release`: the count of an address never passes its limit,
each admitted socket has one serial and one permit, a release retires the serial
so that it cannot give back twice, and a refused connection changes nothing.
[Planted faults](../scripts/http-links.py) that give back twice, forget a place or
admit one over the limit are rejected, and source cuts pin the calls.

Assumed, not proved: the release runs once, after the last owner of the
registration (the stream wherever it moved, and the task) is gone, also after a
panic, a cancellation or a hand-over to a WebSocket. That is Rust ownership; the
cuts pin who holds the registration and the tests named in the proof run it. The
locks serialize the steps, the `Semaphore` of `max_connections` has
[conserved permits](../crates/ritsu/proofs/permits.rs), and the atomic counter of
refusals adds the value it is given.

## Where the probe disappears

The loss happens **before the first poll**. In [`offer`](../perf/multicore/overload_cpu.rs)
one dispatcher merges absolute due times (flood first on ties). It sleeps
until a due time plus 80 µs, then catches up in order. At 10 C, about one
flood request is due every 5 µs, but a worker returns roughly one place
every 50 µs. A batch can therefore start with several free places and many
more requests. The first few flood submissions refill them one at a time.
A probe later in that same batch sees full. It has no claim on the next
place. Periodic probes need not sample the average acceptance fraction.

* New checks one runtime [room](../crates/ritsu-core-proto/src/room.rs).
  The worker can cache units in its part, but a spawn takes one unit,
  not a block reserved by a client. `State::serve` assigns returns to
  waiting calls in order; these callers **never join that line**.
* Present tries the one worker's capacity. Tokio here uses an application
  semaphore and `try_acquire_owned`, not a limit built into Tokio spawn.
  No arm retries. `Job::drop` marks an unpolled job busy. Reordering
  runnable tasks cannot rescue it.

### TCP is exposed, but not to this exact schedule

`test_capacity_cancellation_and_shutdown` in [the socket checks](../perf/multicore/test_overload.py)
opens real loopback connections sequentially. Hold eight admitted peers
before their request byte: `A A A A A A A A B` in all three arms. The ninth
is refused on an established socket **before any return**, without a batched
CPU dispatcher. These peers are not classified by identity. This demonstrates
how one sender can occupy all seats, not a TCP loss rate for two clients.

[`ritsu-http::serve_with`](../crates/ritsu-http/src/serve.rs) instead
acquires a shared permit **before accept**, then waits on `tasks.spawn_wait`.
Each connection holds the permit through setup, requests and idle time.
With all 1,024 default places occupied, new arrivals wait in the listen
backlog, not in a per-client queue. Even a healthy peer can time out there.
The [defaults](../crates/ritsu-http/src/server.rs) of 10 s for heads,
60 s idle and 1 MiB per request body do not bound how many connections
one principal can hold. A handler limit cannot recover a socket still
outside accept. Do not translate the CPU probe fraction to HTTP errors.

## Rules fixed before the run

Use the [CPU protocol](overload.md#cpu-protocol-fixed-before-measurement),
including its calibration, phases, lag, accounting and void rules. One free
x64 job, one worker, in order: new, present, Tokio, scoped. No retries of
poor outcomes. The fourth arm is new with the same 64 runtime places and
two persistent, equal 32-task scopes, one per known client. The sum fits
without borrowing. Use `try_spawn`, not a waiting queue. Identification is
one array index, not authentication. Keep the same work iterations, 50/s
probe and per-arm capacity calibration. Trace the 32 flood submissions
before the first high probe and the probe itself from recorded samples
after drain, not by logging in the timed loop.

Primary question at 10 C: do all 1,000 probes finish, and does flood
goodput stay at least 90% of scoped C? Compare flood successes/s and mean
refused submit ns against unscoped new on the same host. Show the two
lower loads too. A single run cannot rank runtimes or set an HTTP limit.
Reproduce with `prototype.yml` on `ubuntu-24.04`, `groups=["overload"]`,
`hosts=[1]`, `checks=false`, `rounds=1`, `workers=1`, `only=fair`, or use
`--fair` instead of `--cpu` in the [local instructions](overload.md#reproducing-the-run).

## One free x64 round, 29 December 2026

[Run 52479879937](https://github.com/mkusaka/ritsu/actions/runs/52479879937),
`19530df1`, EPYC 9V45, server CPU 0, dispatcher CPU 2. All twelve trials
valid. The same 51,664 iterations took 49.683 / 49.200 / 51.855 / 50.313 µs
at startup in arm order. Minimum high worker utilization 99.96%; maximum
dispatcher CPU 7.10%, p99 launch lag 3.33 ms, maximum lag 5.15 ms (bounds).

**Trace.** In new at 10 C the last flood refusal before a gap came at
7,079,727 ns from high start. The next two submits at 7,199,949 and
7,200,219 ns succeeded. Eight flood submits from 7,200,379 through
7,201,571 ns failed, then the probe due at 7,130,000 failed at 7,201,741.
Two successes in 270 ns are consistent with places accumulating during
the gap. These are submit starts and final outcomes, not timestamps of
returns. In scoped the last flood submit at 7,130,111 ns failed but the
probe at 7,130,211 succeeded. See `submit ns` in the measurement job log.

C and goodput are flood successes/s. Refusal is mean dispatcher wall ns
through synchronous drop, not CPU time or a reply. Successful p99 is ms
from schedule, separately for flood and probe. Probe counts are out of
1,000; p99 of three replies is just the maximum. Recovery is in seconds.

| Arm (C) | Load | Goodput | Busy | Refused ns | Flood p99 | Probe ok / p99 | Recovery |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| new (19997) | 1.2 | 20202.65 | 75867 | 143 | 3.32 | 919 / 3.34 | 2 |
| new | 2 | 19910.35 | 401673 | 122 | 3.94 | 654 / 3.61 | 3 |
| new | 10 | 19923.45 | 3600931 | 119 | 3.40 | 3 / 3.33 | 2 |
| present (19984) | 1.2 | 19518.90 | 89242 | 83 | 3.37 | 969 / 3.38 | 2 |
| present | 2 | 19618.05 | 406999 | 61 | 3.43 | 614 / 3.44 | 3 |
| present | 10 | 19727.60 | 3602248 | 58 | 3.49 | 3 / 3.38 | 2 |
| Tokio (19647) | 1.2 | 20043.85 | 70643 | 75 | 4.69 | 360 / 4.68 | 2 |
| Tokio | 2 | 19549.55 | 394889 | 52 | 4.86 | 374 / 4.91 | 2 |
| Tokio | 10 | 19926.85 | 3530863 | 47 | 4.82 | 22 / 4.73 | 5 |
| scoped (19586) | 1.2 | 19796.15 | 74137 | 85 | 1.72 | 1000 / 1.74 | 2 |
| scoped | 2 | 19990.25 | 383635 | 60 | 1.96 | 1000 / 2.17 | 2 |
| scoped | 10 | 19869.45 | 3519811 | 50 | 1.81 | 1000 / 1.98 | 2 |

At 10 C scoped kept 101.45% of its calibration. Against new, flood
lost 54/s while probes gained 49.85/s. Refusal was 69 ns cheaper here:
a full scope can return the future before runtime admission. This compares
two complete paths, not the isolated cost of a lock. Thirty-two places
still keep one CPU busy; the shorter backlog also reduces successful tails.
The [earlier run](overload.md#cpu-rehearsal-29-december-2026) saw 6, 3 and
1 probes through at 10 C. The counts change, not the lack of protection.

## How to apply the cap

In the [prototype](../crates/ritsu-core-proto/src/scope.rs) the outer
limit is the runtime, **not** a second `Scope` wrapped around the first.
Use a dedicated runtime or subtract unrelated work from the budget. For
two authenticated clients, create this once and reuse it across connections:

```rust
use ritsu_core_proto::{runtime::Builder, scope::{Limits, Scope}};
let server = Builder::new(1).limit(64).build().unwrap();
let clients = [0, 1].map(|_| Scope::new(server.spawner(), Limits {
    tasks: Some(32), ..Limits::default()
}));
// For each decoded request, after checking its identity:
match clients[tenant_index].try_spawn(work) {
    Ok(task) => task.detach(), // benchmark; retain the handle to join a response
    Err(rejected) => drop(rejected), // shed; do not retry on the accept loop
}
```

The scope takes its place first. On runtime refusal the place comes back.
On success it remains charged through future destruction, including after
`detach`. Keep refusal handling cheap and bounded; a returned future was
never polled. A real server should track completion and cancellation. Do not
wait on one client's `reserve()` in the only dispatcher. A client scope is
not a CPU budget, a rate limit or protection against a blocking poll.

**Memory.** With Rust 1.101.0, native arm64 macOS, debug, `proto`, the
`client_places` test after warm-up counted 640 requested heap bytes in
four allocations for two empty task-only scopes (`Arc<Limit>` and
`Arc<Room>` each), plus 24 inline bytes per handle. That is **344 bytes
per client**, 344 KiB for 1,024, excluding allocator rounding, keys, map,
tasks, waiters and timers. This is not RSS or an ABI promise. Reproduce
with `cargo +1.101.0 test --locked --manifest-path perf/baseline/Cargo.toml
--features proto --bin overload client_places -- --nocapture` in isolation;
the allocator counter is process-wide, compiled only for tests.

| Key | Where it helps | Where it fails |
| --- | --- | --- |
| Connection | Known at accept, bounds fan-out and follows disconnect | Opening more connections buys more shares. HTTP/1 already runs exchanges in sequence. |
| Peer IP without port | Available before TLS or headers | NAT and proxies combine unrelated peers; rotating addresses split one client. Never trust arbitrary forwarding headers. |
| Authenticated tenant | Can span connections and addresses | Too late to protect handshake or authentication. Multiple accounts split shares; a shared account combines users. |

Bound the identity table itself. Prefer provisioned tenants, with a separate
bounded anonymous budget before authentication. Do not evict an active
entry: recreating its scope doubles its allowance while detached work lives.
The arithmetic matters: two independent flooding keys at 32 can still fill
64 and exclude a third. For guaranteed headroom, the sum of caps on all
other work must leave it. Fixed caps also leave capacity idle for a lone
client with long waits.

## What other servers count

* [Tower concurrency](https://github.com/tower-rs/tower/blob/52469796236b/tower/src/limit/concurrency/service.rs)
  acquires a [Tokio semaphore](https://github.com/tokio-rs/tokio/blob/5b726c6fd0b0/tokio/src/sync/semaphore.rs)
  permit in `poll_ready`; [load shedding](https://github.com/tower-rs/tower/blob/52469796236b/tower/src/load_shed/mod.rs)
  can reject instead of waiting. A shared semaphore orders waiters, not tenants.
* [Hyper HTTP/2](https://github.com/hyperium/hyper/blob/d08c097f4f2a/src/proto/h2/server.rs)
  configures concurrent streams per connection (200 in this revision).
  [Go net/http](https://github.com/golang/go/blob/96d8ff00c2d6/src/net/http/server.go)
  starts `go c.serve` per accept. Neither loop groups peers by tenant.
* [nginx limit_conn](https://github.com/nginx/nginx/blob/a6e4d98bcac5/src/http/modules/ngx_http_limit_conn_module.c)
  checks configured keys in shared memory at HTTP preaccess and decrements
  on pool cleanup. This is not a cap on sockets waiting for a first header.
* [Envoy local rate limiting](https://github.com/envoyproxy/envoy/blob/b94485bc2919/source/extensions/filters/http/local_ratelimit/local_ratelimit.cc)
  uses descriptors and token buckets with bounded dynamic descriptors.
  Refill controls arrivals, unlike returning a place on completion.
