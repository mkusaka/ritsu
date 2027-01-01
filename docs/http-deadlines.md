# HTTP deadlines with ready input

Keep `ritsu::time::timeout` and `timeout_at` unchanged. An operation that
completes in the poll that observes expiry wins. If that poll entered without
budget, the operation gets one final turn. A Ritsu timeout race allows at most
one budget (64 charged units) of cooperative work after expiry; it does not
bound unmetered probes. HTTP/2 checks before each bounded I/O turn instead,
and arms the earliest wire, protocol-stream or shutdown deadline before
parking. These are work bounds, not guarantees of when an OS thread will run.
A poll that never returns cannot be interrupted.

## Where the deadlines live

- HTTP/1.1 client: one absolute deadline from the end of an upload through the
  final response head, including interim replies and all refills. A response
  body read times the whole piece, including any framing needed to produce it;
  its limit starts no earlier than the end of the upload. A ready refill is
  not a completed head or piece. This adds no clock read per refill. The
  upload write limit is still an inactivity limit. A final look for an early
  response precedes a bounded write attempt; interruptions do not grant more
  post-expiry turns.
- HTTP/1.1 server: idle, head, each body piece, each partial write, flush,
  half-close, drain and linger already use whole-operation races. A total body
  or minimum-rate allowance cannot be renewed by starting another piece or
  partial write with no time left. The body stopwatch still excludes handler
  time between reads and includes cancelled reads. Timeout does not trigger
  the extra idle probe used for graceful shutdown. A request can still win
  the idle expiry poll. Connection age remains a persistence policy, not a
  deadline that interrupts an in-flight exchange.
- HTTP/2 server: SETTINGS, header block, frame, idle, stream age, input/output
  pace and grace are checked from a fresh clock sample every bounded turn;
  the parked driver no longer waits for its one-second patrol to notice a
  stream deadline. Drain and cleanup keep their separate limits. There is no
  native HTTP/2 client in `ritsu-http`.
- HTTP pool acquisition/connect and listener setup/shutdown already wrap the
  complete wait. Pool idle age governs reuse, not an in-flight exchange.

### Shared timeout callers

The production callers at the control revision were HTTP/1.1 client duplex
reads and writes, pool acquire and connect, idle/head/body/write/flush,
half-close/linger/drain, listener setup/grace/cleanup, and HTTP/2 cleanup.
TLS has no independent handshake timeout in `ritsu-tls`: the HTTP pool's
connector timeout includes the client handshake; listener setup includes the
server handshake when the setup callback does TLS. WebSocket callers are the
client and server opening handshakes, the HTTP upgrade, connection and pump
probes, and session waits. Outside these protocols the callers are TCP
connect and address staggering, TCP tail discard, Unix datagram send retry,
demo command wait/log/route/hook, and the stress harness. The separate
`Stream::timeout` combinator is not used by these HTTP paths. No shared timer,
TLS handshake or WebSocket semantics changed.

## Independent deadline review

**Do not land `893a3e00..318ce63d` unchanged.** Keep the one-budget response read and exact HTTP/2
protocol-stream alarms, but distinguish buffered completion from a new socket
read, preserve a bounded chance to receive an already available early reply,
and include retained handler seats in the next alarm (or document the patrol
slack for those seats).

| Counterexample | Expected and observed behavior |
| --- | --- |
| `buffered_chunk_end_at_body_deadline_is_not_a_timeout` | A single read returns the last data byte and the complete chunk terminator and trailers at the exact body total deadline. The data byte wins the race. The next call fails with `Timeout("body")` although it needs no socket I/O. That loses a valid request and prevents the next request on the same connection. Try the buffered decoder before refusing a new timed read. |
| `an_already_available_response_wins_despite_one_interrupted_read` | A blocked upload write, a complete early response already available, and one interrupted read. The one-shot read probe gives way; the final bounded attempt only writes, so `write_timeout = 0` returns `Timeout("write")`. Without the interruption the same head wins. Retry the read within the same bounded last turn, not in a new timeout race. |
| `age_alarm_includes_a_flushed_stream_with_a_live_handler` | Both wire halves finish at tick 0, but the handler stays pending after its response receipt. The driver still owns its task and row. Park at tick 299,500; the row expires at 300,000 but no alarm wakes it there. The protocol stream is gone and the next patrol is at 300,500. This gap was already possible with the patrol; the change does not cover that expiry. |

The same tests pass on `893a3e00` for both HTTP/1 counterexamples and fail
there too for the retained handler seat. The control also accepts the over-budget
ready head, misses the 50 ms protocol alarm, and times out the virtual 5 s body
piece early. The reviewed revision passes those last three cases.

### Timeout meanings before and after

The timeout field rustdocs on `ConnectionConfig`, `ServerConfig`,
`ClientConfig` and `ServeConfig` are unchanged. The table compares their
public promises, the README and HTTP/2 contract, and the behavior at the two
revisions. Defaults are unchanged.

| Timeout or policy | Before | After |
| --- | --- | --- |
| HTTP/1 client `response_timeout` | Documented as upload end to final head. Each refill got the remaining allowance, including another ready race at zero; interruptions could get extra turns. | A single absolute race after upload end covers all refills and interim responses. A terminal head can still win the expiry poll. The end point now uses the runtime clock, including `TestClock`. |
| HTTP/1 client `body_timeout` | Per returned piece, excluding time before upload end; a refill could get a fresh race at zero. | Still per returned piece, not per download. One race includes chunk framing and trailers, with an absolute start no earlier than upload end; it uses the runtime clock. |
| HTTP/1 client `write_timeout` | No progress in either direction while writing, not application delay in the upload source. Final write and read attempts could continue through interrupted turns. | Same inactivity scope. One unmetered read probe precedes the bounded last write attempt; no final read retry. Its elapsed inactivity still uses `std::time::Instant`, not `TestClock`. |
| HTTP/1 server `idle_timeout` | First-byte race plus a separate final look after either expiry or shutdown. | First-byte race only at expiry; only graceful shutdown keeps the final look. The public crate README now distinguishes the two. |
| HTTP/1 server `body_total_timeout` and `min_body_rate` | Cumulative time in reads, not between them; a read at zero remaining allowance could still win repeatedly. | Same clocks and limits, but an unfinished decoder is rejected before another read once its allowance is spent, including already buffered terminal framing. |
| HTTP/1 server `min_response_rate` | Cumulative time in writes and flushes. Another partial write could still win at zero rate allowance. | Does not start another partial write with spent rate allowance. It does not start a total download timer; handler delays are still excluded. |
| HTTP/1 server `header_timeout`, `body_timeout`, `write_timeout`, `drain_timeout`, `max_connection_age` | Whole head, per body piece, per partial write/flush/half-close, bounded discard/linger, and retirement after a response respectively. | Same individual phases. The cumulative body/rate limits above may prevent starting another phase operation; age still does not interrupt active work. |
| Pool `acquire_timeout`, `connect_timeout`, `idle_timeout`; listener `setup_timeout`, `grace`, `cleanup`, `abort` | Bound the acquire wait, connector, idle reuse, setup, graceful finish and cleanup; abort can start cleanup early. TLS handshakes are covered when part of connector or setup. | Unchanged. No new total request, handler, TLS or pool deadline. |
| HTTP/2 `body_timeout`, `min_body_rate`, `write_timeout`, `min_response_rate`; stream age, field block and SETTINGS | Stall/rate and fixed limits evaluated each turn; no protocol-stream alarm while parked, only wire, grace and the one-second patrol. The existing 300 s stream age already cut long transfers and long polls. | Same predicates and fixed limits. Parked protocol expiries wake at the calculated millisecond instead of waiting for the patrol. A driver row surviving the protocol stream still relies on a later turn. |
| HTTP/2 wire idle, preface and frame; grace, drain and cleanup | Idle/preface/frame are checked before ready input. Grace/drain had a wrapping millisecond conversion above `u64::MAX` milliseconds. Cleanup has a separate limit. | Same pre-input ordering and separate scopes. Grace and drain saturate instead of wrapping; normal durations are unchanged. HTTP/2 still ignores HTTP/1's body total, header limit and connection age. |
| Shared `timeout`, `timeout_at`; `ritsu-compat` with hyper | Operation wins in the expiry poll, with one final turn on entry without budget. Hyper selects its own limits using the same adapters and timer. | No code change. The public time docs clarify the existing race; hyper does not inherit the native HTTP deadlines. |

### What the checks establish

- `client_timeout_is_per_response_piece_and_does_not_age_the_upload` checks a
  20 s application delay during upload and a 15 s download at a 5 s per-piece
  limit, plus rejection of reuse after a later response-head expiry. The
  existing age tests cover a two-hour HTTP/1 long poll and a four-hour event
  stream without introducing any handler or connection-age cutoff. The
  default-body test covers a steady 1 MiB upload below and above the existing
  cumulative limit.
- `ready_framing_cannot_outlive_the_response_deadline` counts scripted refills
  with zero time left: at most one budget for the head and exactly 64 for the
  trailer fixture, with no reuse after either expiry. This does not bound
  unmetered duplex probes, work inside a single adapter poll, or a foreign
  executor that does not install Ritsu's budget.
- `staggered_stream_alarms_rearm_even_when_the_first_expires_during_registration`
  checks two stream deadlines (50 and 70 ms), the same waker both times, and
  an expiry between sampling and arming. It counts one fresh driver clock
  sample per turn in that parked trace. `expired_upload_returns_credit_and_the_connection_serves_another_request`
  checks one CANCEL, seat retention until join, memory return, exact connection
  credit with no stream credit, and a later response on that connection.
- Two source-level limits are unchanged. With 65 simultaneous expiries, the
  first 64 use the local reset bucket and the next can close the connection
  instead of getting a per-stream reset. Also, a turn sampled at 40 ms that
  actually accepts DATA at 55 ms records progress at 40 ms: a 50 ms stall can
  then fire at 90 ms rather than 105 ms. This can happen if the worker is
  descheduled inside a turn. The clock count is not a bound on that difference
  or on the cost of scanning all open streams every time the driver parks.
- `expired_http_response_cannot_reuse_a_prototype_socket` exercises the same
  HTTP/1 source with a `ritsu-core-proto` worker and socket through the compat
  test crate. That is not a rehearsal of a replaced runtime: the private
  HTTP/2 driver still takes the present core's `Spawner`. The compat HTTP/2
  harness also compiles the native driver independently and checks hyper with
  its own timeout policy.

The three counterexamples exit 101 on `318ce63d` and are ignored by default
in the review. To run them explicitly:

```sh
cargo +stable test --locked -p ritsu-http --features test-clock --test age \
  buffered_chunk_end_at_body_deadline_is_not_a_timeout -- --ignored
cargo +stable test --locked -p ritsu-http --test duplex \
  an_already_available_response_wins_despite_one_interrupted_read -- --ignored
cargo +stable test --locked -p ritsu-http --lib \
  age_alarm_includes_a_flushed_stream_with_a_live_handler -- --ignored
```

These are replays, not a proof of timer delivery for every interleaving or a
measurement of either clock's cost. No long timing work or Linux follow-up
was run here.

## Evidence from the original change

The control is `0186303c`. The regressions require already-ready head and
chunk-trailer fragments to lose when they need another budget, a body made
of ready pieces to stop at its cumulative limit, and a parked HTTP/2 upload
with a 50 ms limit to wake at tick 50, not the next patrol. The first result
must still win if it completes in the expiry poll. These are executable
checks; the existing protocol proofs check transition decisions, not OS
scheduling, adapter cooperation or the wall-clock bound.

For the socket observation, use the same unrestricted sender and 512 MiB
body for both arms. Request a 50 ms cumulative read limit, read in one-byte
pieces to keep the receiver slower than the sender, and record bytes returned
and wall time from the handler's first read. A separate 500 ms watchdog ends
an inconclusive or overlong run; it does not count as a body timeout. Handler
overhead between reads is not charged, so wall time can exceed 50 ms even
with a working limit. Three release runs per arm on Apple ARM64, and three
per arm in its Linux ARM64 VM, all ended with `Timeout("body")`, not the
watchdog. The continuously ready bypass did not persist on these sockets:
the control eventually ran out of ready input as well. The scripted tests,
not these wall times, distinguish the two behaviors.

| Loopback | Control wall time | Fixed wall time | Bytes returned, control → fixed |
| --- | ---: | ---: | ---: |
| macOS | 90.7–99.7 ms | 86.1–97.7 ms | 1,032,192–1,048,572 → 933,416–983,150 |
| Linux VM | 90.9–100.8 ms | 79.4–199.5 ms | 491,520–745,472 → 439,810–622,965 |

These are loaded-host observations, not a latency comparison or a claim that
any kernel guarantees a gap in ready input.

```sh
cargo +stable test --locked --release -p ritsu-http --test server \
  loopback_ready_upload_hits_the_body_total_timeout -- --ignored --nocapture
```

For instruction counts, use official stable 1.101.0, uninstrumented release
builds, identical fixtures, Linux ARM64 Callgrind and `instructions` from
[`perf/h1cost.py`](../perf/h1cost.py). Count `get`, `client`, `body` and
`chunked` with `N = 1,000`: `(Ir(2N) - Ir(N)) / N`. These are userspace
instructions per request, not elapsed time. Rounded to the nearest instruction:

| Fixture | Before | After | Change |
| --- | ---: | ---: | ---: |
| GET (server) | 5,869 | 5,869 | 0 |
| Client | 13,262 | 13,097 | −165 (−1.24%) |
| Fixed body | 138,564 | 138,564 | 0 |
| Chunked | 6,601 | 6,599 | −2 (−0.03%) |

In a clean checkout:

```sh
cp perf/h1cost.rs crates/ritsu-tls/examples/h1cost.rs
cargo +stable rustc --locked --release -p ritsu-tls --example h1cost -- \
  '--check-cfg=cfg(counts,pipe_counts)'
python3 - <<'PY'
from pathlib import Path
import sys
sys.path.insert(0, 'perf')
from h1cost import instructions
for case in ('get', 'client', 'body', 'chunked'):
    print(case, instructions('target/release/examples/h1cost', case, 1000, Path('/tmp/ritsu-h1.Ir')))
PY
```
