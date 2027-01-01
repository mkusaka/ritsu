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

## Ready-I/O loop audit after round 28

The lists below cover production loops that do transport I/O directly, or
repeat a call that can. A per-piece or inactivity timer does **not** impose a
whole-message or connection age. `Duration::MAX` and deliberately unbounded
application work remain as documented above.

| Path | What ends it even with ready work |
| --- | --- |
| HTTP/1.1 `Core::next_head`, first fill / tolerated blank line | `idle_timeout` for the first byte; at most one skipped blank line per parser and then a fresh idle wait. A complete buffered head has no additional watchdog because it does not refill. |
| `Core::next_head`, partial-head refill | One `header_timeout` around all refills, including a lone CR. The redesign's complete-head bypass cannot enter this loop. |
| `Transport::read_body` decode/refill, `Core::read_piece`, `Exchange::read_to_end` | One `body_timeout` per piece (including framing), plus accumulated `body_total_timeout` and `min_body_rate` across pieces. The guard runs before another read; time in the handler between reads is excluded. |
| `Core::drain` decode/discard/refill | One `drain_timeout` and `max_drain_bytes` for the drain. The new exhausted fixed-body shortcut does not read; a chunked body with trailers still goes through the watchdog. |
| `Transport::send` / `resume`, `write_once` interruption retries and `flush_stream` | `write_timeout` per partial write/flush, shortened by the remaining `min_response_rate` allowance. No new sample per retry beyond the charged write; the merged absolute watchdog starts at the existing blocked-time sample. Ready payload bytes are finite for each call; productive writes do not run down an absolute response age. |
| `Transport::discard_input` / H1 close | Linger's remaining `drain_timeout` around the complete discard loop, independent of the preceding half-close's `write_timeout`. |
| `ServerConnection::run` dispatch loop | The phase deadlines above, plus planned shutdown. `max_connection_age` disables persistence at the next response head, not during a response. The redesigned handoff/`Desk::collect` does no transport I/O and does not have a timer of its own. |
| H1 client `next_head` informational parse / `read_message` refill | One `response_timeout` from request flush to the final head; informational responses are also capped. For body pieces the corresponding whole-piece deadline is `body_timeout`. Before upload completion, use the duplex rules below. |
| H1 client `read_to_end` / pooled `read_to_end` | `body_timeout` per piece and caller byte cap; no total response-body timer. |
| Duplex `receive` / `finish_request`, `push_through` | `write_timeout` with bounded direction slices; interruptions do not renew it. The final interrupted-write attempt has at most one cooperative budget. The app's request source and total duration of a productive upload are not timed; `Upload::check_end` only polls that source, not the wire. |
| H1 `probe` / `attempt` and pooled checkout retry | Two nonblocking polls for reuse, at most 256 turns for the shutdown-only last look. Checkout examines finitely many cached connections; acquisition/open retries and the connector have their own `acquire_timeout` and `connect_timeout`. Redirects are count-limited, not covered by one aggregate timer. |
| H2 `Driver::run` / `input` and the extra rearm read | The same sampled tick checks pending SETTINGS, field block, frame, idle, body pace, stream lifetime and grace before each bounded turn. A pending frame keeps its receipt timestamp across the rearm; two reads cannot start unbounded input work. At park the alarm is no later than the next applicable deadline. |
| H2 `Driver::step` output and nested `select` / `pair` / gather | Per turn: finite stream mask, at most two refilled pieces in `select`, 32 selections and a byte quota. On the next turn, stream age, output pace, transport stall and grace are checked before selecting more work. Cancellation/receipt/grant scans do no transport I/O themselves. |
| H2 endpoint `read` / `read_chunk`, `send_piece` and receipt wait, `body` page loop, API `read_to_end` | Mailbox loops do not drive the socket. Driver body/output pace and the fixed 300 s stream age reset and close the mailbox. Collection has its own byte cap. H2 has no connection age that cuts off a succession of timely streams. |
| H2 `Wire::linger` / `fail` | Linger yields after each read and the enclosing poll checks `drain_timeout` and abort first; failure output only gets one attempt per committed suffix/GOAWAY plus one flush. |
| Listener `accept`, setup, graceful drain and cleanup | No listener lifetime limit while running; administrative stop ends acceptance. Accepted transports have `setup_timeout`, shutdown uses `grace` and `cleanup`. The join/retirement loops do not independently read or write. |
| Upgraded H1 stream | The HTTP exchange ends at upgrade; the new protocol owns all later deadlines. |

The parser's in-buffer loops and H2 DATA page/cursor loops only process finite
already-admitted bytes; they do not add an untimed socket refill or write.

## Round 28 instruction counts

Control: the read-only integration snapshot `b92c78ea`. Candidate: the merge
plus the parked-path alarm change. The gate is at most +1% per fixture, using
paired medians for the socket replay. The exploratory server-only H2 scan
before checking immediate readiness had a +1.40% late slope in the 30-field
GET and substantial run-to-run scheduling noise. The final scan runs only
when the driver is about to park. The earlier alarm or patrol deadline also
caps the search, so an already later rate grace needs no division.

All counts use official Rust 1.101.0 release builds, separate build directories,
and Linux ARM64 Callgrind. H1 uses the recipe below (`N = 1,000`, with eight
requests per `pipeline` round); H2 uses `sample` in
[`perf/h2_count.py`](../perf/h2_count.py), with both binaries pinned to one
Linux CPU using `taskset`. The H2 depth-specific `N` is `ceil(768 / depth)`.
Use `N` and `3N`, subtract setup by dividing the difference by `2N × depth`,
and take three pairs in base-first, fix-first, base-first order per case.
Count only one process at a time; when counting the Hyper/Tokio H2 client,
the native Ritsu server runs outside the counter. There is no native Ritsu
HTTP/2 client in this tree.

| Protocol / counted side | Fixture | Base Ir/request | Fixed Ir/request | Change |
| --- | --- | ---: | ---: | ---: |
| H1 server | GET | 5,719 | 5,719 | 0.00% |
| H1 server | Pipeline | 5,723 | 5,725 | +0.03% |
| H1 server | Chunked | 6,815 | 6,813 | −0.03% |
| H1 server | Fixed body | 138,762 | 138,762 | 0.00% |
| H1 client | GET | 13,475 | 13,199 | −2.05% |
| H2 server | `get1-serial` | 34,741 | 34,870 | +0.37% |
| H2 server | `get30-serial` | 57,349 | 57,357 | −0.02% |
| H2 server | `reply1k-serial` | 38,888 | 39,015 | +0.33% |
| H2 server | `post16k-serial` | 49,021 | 49,142 | −0.11% |
| H2 server | `get1-train` | 27,429 | 27,448 | +0.07% |
| H2 server | `burst100-window` | 30,637 | 30,580 | −0.29% |
| H2 client | `get1-serial` | 43,281 | 43,303 | +0.05% |
| H2 client | `get30-serial` | 123,159 | 124,335 | +0.68% |
| H2 client | `reply1k-serial` | 48,243 | 48,179 | −0.23% |
| H2 client | `post16k-serial` | 56,192 | 55,976 | −0.30% |
| H2 client | `get1-train` | 36,055 | 36,074 | +0.20% |
| H2 client | `burst100-window` | 36,428 | 36,383 | −0.12% |

H2 counts are medians of each arm; changes are medians of the paired ratios,
not ratios of the displayed medians. The [raw pairs](../perf/http-deadline-round28.csv)
show scheduler variation (the largest individual increase was +1.56%); an
identical-binary control reached +1.40% in one server burst pair. No fixture
median rose more than +0.68%.

### Merged regression controls

All nine one-at-a-time defects compiled but failed their intended regression
on the merged sources. The tests passed with the guards restored:

| Disabled guard | Failing check |
| --- | --- |
| Client's whole-operation `timeout_at` | Ready head and trailer both succeeded instead of timing out. |
| Server's spent-body gate | The next ready piece was accepted instead of returning a body timeout. |
| Server's idle expiry exit | The shutdown-style retry admitted a request after the idle expiry poll. |
| Client's final write timeout and retry budget | The write survived 1,000 interruptions after expiry. |
| Server's spent write-rate gate | A ready writer got more credit after exhausting its allowance. |
| H2 parked stream alarm | No wake at the 50 ms upload deadline. |
| H2 pre-I/O `tick_with` | A ready final DATA frame escaped the expired stream's reset. |
| H1 partial-head timeout (unbounded mutant) | A ready fragmented head completed instead of returning 408. |
| H1 drain timeout (unbounded mutant) | Ready trailer fragments let a second pipelined request through. |

## Evidence before round 28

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
