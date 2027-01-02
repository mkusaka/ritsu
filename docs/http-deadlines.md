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
  post-expiry turns. Inactivity and the wait slices use the same runtime clock.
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
| `Transport::read_body` decode/refill, `Core::read_piece`, `Exchange::read_to_end` | One `body_timeout` per piece (including framing), plus accumulated `body_total_timeout` and `min_body_rate` across pieces. A running read may finish within the one budget after expiry; a later read does not refill; time in the handler between reads is excluded. |
| `Core::drain` decode/discard/refill | One `drain_timeout` and `max_drain_bytes` for the drain. The new exhausted fixed-body shortcut does not read; a chunked body with trailers still goes through the watchdog. |
| `Transport::send` / `resume`, `write_once` interruption retries and `flush_stream` | `write_timeout` per partial write/flush, shortened by the remaining `min_response_rate` allowance. No new sample per retry beyond the charged write; the merged absolute watchdog starts at the existing blocked-time sample. Ready payload bytes are finite for each call; productive writes do not run down an absolute response age. |
| `Transport::discard_input` / H1 close | Linger's remaining `drain_timeout` around the complete discard loop, independent of the preceding half-close's `write_timeout`. |
| `ServerConnection::run` dispatch loop | The phase deadlines above, plus planned shutdown. `max_connection_age` disables persistence at the next response head, not during a response. The redesigned handoff/`Desk::collect` does no transport I/O and does not have a timer of its own. |
| H1 client `next_head` informational parse / `read_message` refill | One `response_timeout` from request flush to the final head; informational responses are also capped. For body pieces the corresponding whole-piece deadline is `body_timeout`. Before upload completion, use the duplex rules below. |
| H1 client `read_to_end` / pooled `read_to_end` | `body_timeout` per piece and caller byte cap; no total response-body timer. |
| Duplex `receive` / `finish_request`, `push_through` | `write_stall_timeout` with bounded direction slices; neither interruptions nor input of an incomplete head renew it, and after it one more look at input is the last. Each body `read` starts it anew. The final interrupted-write attempt has at most one cooperative budget. The app's request source and total duration of a productive upload are not timed; `Upload::check_end` only polls that source, not the wire. |
| H1 `probe` / `attempt` and pooled checkout retry | Two nonblocking polls for reuse, at most 256 turns for the shutdown-only last look. Checkout examines finitely many cached connections; acquisition/open retries and the connector have their own `acquire_timeout` and `connect_timeout`. Redirects are count-limited, not covered by one aggregate timer. |
| H2 `Driver::run` / `input` and the extra rearm read | The same sampled tick checks pending SETTINGS, field block, frame, idle, body pace, stream lifetime and grace before each bounded turn. A pending frame keeps its receipt timestamp across the rearm; two reads cannot start unbounded input work. At park the alarm is no later than the next applicable deadline. |
| H2 `Driver::step` output and nested `select` / `pair` / gather | Per turn: finite stream mask, at most two refilled pieces in `select`, 32 selections and a byte quota. On the next turn, stream age, output pace, transport stall and grace are checked before selecting more work. Cancellation/receipt/grant scans do no transport I/O themselves. |
| H2 endpoint `read` / `read_chunk`, `send_piece` and receipt wait, `body` page loop, API `read_to_end` | Mailbox loops do not drive the socket. Driver body/output pace and the fixed 300 s stream age reset and close the mailbox. Collection has its own byte cap. H2 connection age ends the succession of streams, not a running one. |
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
`ClientConfig` and `ServeConfig` were unchanged by the original deadline
repair. This table records the behavior reviewed at `318ce63d`, not the
corrections in the [follow-up](#review-follow-up). Defaults are unchanged.

| Timeout or policy | Before | After |
| --- | --- | --- |
| HTTP/1 client `response_timeout` | Documented as upload end to final head. Each refill got the remaining allowance, including another ready race at zero; interruptions could get extra turns. | A single absolute race after upload end covers all refills and interim responses. A terminal head can still win the expiry poll. The end point now uses the runtime clock, including `TestClock`. |
| HTTP/1 client `body_timeout` | Per returned piece, excluding time before upload end; a refill could get a fresh race at zero. | Still per returned piece, not per download. One race includes chunk framing and trailers, with an absolute start no earlier than upload end; it uses the runtime clock. |
| HTTP/1 client `write_stall_timeout` (then `write_timeout`) | No progress in either direction while writing, not application delay in the upload source. Final write and read attempts could continue through interrupted turns. | Same inactivity scope. One unmetered read probe precedes the bounded last write attempt; no final read retry. Its elapsed inactivity still uses `std::time::Instant`, not `TestClock`. |
| HTTP/1 server `idle_timeout` | First-byte race plus a separate final look after either expiry or shutdown. | First-byte race only at expiry; only graceful shutdown keeps the final look. The public crate README now distinguishes the two. |
| HTTP/1 server `body_total_timeout` and `min_body_rate` | Cumulative time in reads, not between them; a read at zero remaining allowance could still win repeatedly. | Same clocks and limits, but an unfinished decoder is rejected before another read once its allowance is spent, including already buffered terminal framing. |
| HTTP/1 server `min_response_rate` | Cumulative time in writes and flushes. Another partial write could still win at zero rate allowance. | Does not start another partial write with spent rate allowance. It does not start a total download timer; handler delays are still excluded. |
| HTTP/1 server `header_timeout`, `body_timeout`, `write_timeout`, `drain_timeout`, `max_connection_age` | Whole head, per body piece, per partial write/flush/half-close, bounded discard/linger, and retirement after a response respectively. | Same individual phases. The cumulative body/rate limits above may prevent starting another phase operation; age still does not interrupt active work. |
| Pool `acquire_timeout`, `connect_timeout`, `idle_timeout`; listener `setup_timeout`, `grace`, `cleanup`, `abort` | Bound the acquire wait, connector, idle reuse, setup, graceful finish and cleanup; abort can start cleanup early. TLS handshakes are covered when part of connector or setup. | Unchanged. No new total request, handler, TLS or pool deadline. |
| HTTP/2 `body_timeout`, `min_body_rate`, `write_timeout`, `min_response_rate`; stream age, field block and SETTINGS | Stall/rate and fixed limits evaluated each turn; no protocol-stream alarm while parked, only wire, grace and the one-second patrol. The existing 300 s stream age already cut long transfers and long polls. | Same predicates and fixed limits. Parked protocol expiries wake at the calculated millisecond instead of waiting for the patrol. A driver row surviving the protocol stream still relies on a later turn. |
| HTTP/2 wire idle, preface and frame; grace, drain and cleanup | Idle/preface/frame are checked before ready input. Grace/drain had a wrapping millisecond conversion above `u64::MAX` milliseconds. Cleanup has a separate limit. | Same pre-input ordering and separate scopes. Grace and drain saturate instead of wrapping; normal durations are unchanged. HTTP/2 still ignores HTTP/1's body total and header limit. |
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

The three counterexamples exited 101 on `318ce63d` and were opt-in in the
review. The follow-up runs them as ordinary tests:

```sh
cargo +stable test --locked -p ritsu-http --features test-clock --test age \
  buffered_chunk_end_at_body_deadline_is_not_a_timeout
cargo +stable test --locked -p ritsu-http --test duplex \
  an_already_available_response_wins_despite_one_interrupted_read
cargo +stable test --locked -p ritsu-http --lib \
  age_alarm_includes_a_flushed_stream_with_a_live_handler
```

These are replays, not a proof of timer delivery for every interleaving or a
measurement of either clock's cost. The review itself did not measure costs.

## Interaction with HTTP/1.1 connection reuse

A native HTTP/1.1 direct send or pool checkout requires a separate idle probe
before a used connection can send again. It accepts only a confirmed absence of
input, not EOF, unsolicited input, an error or a poll that could not check the
stream. `FromTokio` can check TCP and Unix-domain sockets on Unix, and Tokio
duplex streams everywhere, including beneath Ritsu TLS. Other `FromTokio` streams and all
`FromFutures` streams cannot certify emptiness. The probe neither grants a
new response timeout nor makes a connection with a failed exchange reusable.
The server's final look on graceful shutdown uses the same stream contract,
but an idle timeout does not run that shutdown look.

HTTP/2 does not ask whether the wire is empty before starting another stream.
Its connection driver must keep reading: DATA for another stream and connection
control frames may legitimately be pending. Responses are matched to streams,
and the driver and peer's GOAWAY govern whether a new stream can start. The
native HTTP/2 deadline changes apply to the experimental server driver; the HTTP/2
clients used through `ritsu-compat` run their own drivers and do not use the
HTTP/1.1 pool's idle probe.

## HTTP/1 client deadline replay

The failed [macOS job](https://github.com/mkusaka/ritsu/actions/runs/53289094902/job/165029188709)
asserted that the first client poll must wait. Its scripted peer only delayed
for 2 ms of wall time, which can pass inside that first poll. On ARM64 macOS
with stable Rust 1.101.0, the unmodified test passed 160/160 under 40 concurrent
replays and 20 CPU burners. A scratch fixture slept on the test thread after
creating the scripted pause timer but before polling it: with no added delay,
all initial polls were pending; with 5 ms or 15 ms added, the first poll
returned 200 and failed the pending assertion (exit 101). The 5 ms case did
not need to cross the 10 ms response deadline. This reproduces the fixture's
failure, not the hosted runner's exact schedule.

`a_ready_response_can_win_the_expiry_poll_but_not_a_later_turn` now stops the
clock during the first poll and resumes polling at 10 ms minus 1 ns, 10 ms,
and 10 ms plus 1 ns. A ready head wins in a single poll at all three cuts;
1,000 interruptions require another turn, so they only succeed before
expiry. `an_unready_response_loses_at_the_deadline` stays pending 1 ns before
the deadline and times out on it when input would arrive 1 ns later. The
replay does not change response-head arbitration.

The sibling write checks exposed a clock mismatch: advancing the wait slices'
clock did not advance the inactivity stopwatch. `blocked_writes_time_out_but_a_slow_source_does_not`
and `interrupted_output_does_not_restart_the_write_timeout` both failed at the
20 ms virtual cut before sharing the clock (exit 101), then passed (exit 0).
Without a test clock, `ritsu::time::now()` still reads the system monotonic
clock. The flush, interrupted write and cancellation fixtures no longer depend
on wall time apart from their outer watchdogs.

## Review follow-up

- At the HTTP/1 server's accumulated body or minimum-rate deadline, run the
  buffered decoder with no refill. It can return remaining payload, EOF, or
  a parse error; if it needs input, the result is a timeout. Tests cover
  content-length, plain chunk termination, trailers, incomplete buffered
  framing and reuse after a valid end. The client already parses its buffer
  before waiting. HTTP/2 already stops upload pacing at decoded END_STREAM;
  a test verifies that DATA and trailers remain readable afterwards.
- Before the final HTTP/1 client write attempt, retry the nonblocking read
  once if the first probe did not produce an answer. Neither probe waits or
  grants another timeout turn. The test checks both a single interruption
  that exposes the reply and repeated interruptions that still time out.
- A live handler whose HTTP/2 protocol stream has retired uses the existing
  patrol, not another stream scan on the parking path. The alarm can lag the
  300 s cap by at most one second, apart from scheduler service; the test
  observes both the bounded wake and the handler's cancellation. A trial
  that folded retained rows into the alarm cost +0.28% median on the H2
  one-header serial GET (all three pairs rose, +0.10% to +0.29%), so the
  exact alarm is not free on the parking path.
- A body read already running when the allowance is spent follows the rule
  for every timeout race: at most one budget of cooperative work after expiry.
  If chunk framing arrives at the limit and data is ready behind it, that read
  refills and returns; the next one is refused without a transport read.
  `a_running_body_read_ends_within_one_budget_after_expiry` checks both, and
  that endless ready framing stops at the budget. The earlier wording, that
  expiry prevents another transport read, was too strong. A clock read before
  each refill was not added.

### Review follow-up instruction counts

The control is the pre-review repair `0bfbbc4c`. The ARM64 Linux Callgrind
fixtures and pairing are the same as for [round 28](#round-28-instruction-counts).
The H2 client column measures the Hyper/Tokio peer, not a native H2 client.
The [raw H2 pairs](../perf/http-deadline-review.csv) include scheduling noise;
no fixture median regressed by more than 1%. The H1 retry runs only after an
expired blocked write; neither the shared timeout nor the H2 production
alarm behavior changed in this follow-up.

| Protocol / side | Fixture | Before Ir/request | After Ir/request | Change |
| --- | --- | ---: | ---: | ---: |
| H1 server | GET | 5,719 | 5,719 | 0.00% |
| H1 server | Pipeline | 5,725 | 5,725 | 0.00% |
| H1 server | Chunked | 6,813 | 6,813 | 0.00% |
| H1 server | Fixed body | 138,762 | 138,762 | 0.00% |
| H1 client | GET | 13,199 | 13,211 | +0.09% |
| H2 server | `get1-serial` | 34,845 | 34,965 | +0.36% |
| H2 server | `get30-serial` | 57,472 | 57,458 | −0.09% |
| H2 server | `reply1k-serial` | 39,048 | 39,049 | +0.09% |
| H2 server | `post16k-serial` | 49,267 | 49,242 | +0.18% |
| H2 server | `get1-train` | 27,457 | 27,401 | −0.25% |
| H2 server | `burst100-window` | 30,790 | 30,796 | +0.08% |
| H2 client | `get1-serial` | 43,462 | 43,283 | −0.41% |
| H2 client | `get30-serial` | 123,324 | 124,264 | +0.76% |
| H2 client | `reply1k-serial` | 48,155 | 48,166 | −0.01% |
| H2 client | `post16k-serial` | 56,090 | 56,163 | −0.04% |
| H2 client | `get1-train` | 35,987 | 36,002 | +0.52% |
| H2 client | `burst100-window` | 36,611 | 36,378 | −0.47% |

A second direct comparison to the original round 28 control `b92c78ea`
put the highest increases at +0.03% for H1 (pipeline) and +0.35% for H2
(one-header serial server GET); H1 client GET fell 1.99%. The later round 28
adapter cleanup does not change the native socket paths or the Tokio peer
used here. See the [round 28 H2 pairs](../perf/http-deadline-review-round28.csv).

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
