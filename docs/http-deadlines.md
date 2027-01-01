# HTTP deadlines with ready input

Keep `ritsu::time::timeout` and `timeout_at` unchanged. An operation that
completes in the poll that observes expiry wins. If that poll entered without
budget, the operation gets one final turn. On Ritsu, cooperative I/O can do at
most one budget (64 units) of work after expiry. HTTP/2 checks before each
bounded I/O turn instead, and arms the earliest deadline before parking. These
are work bounds, not guarantees of when an OS thread will run. A poll that
never returns cannot be interrupted.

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

## Evidence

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
