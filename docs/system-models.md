# System models and Rust replays

Run [System models](../.github/workflows/system-models.yml) manually for the
wider symbolic search. These checks are **not** a proof of the runtime.
TLC explores the reachable finite graph including fair cycles; Apalache
checks the same safety predicates symbolically, by induction or through 5
transitions (12 in CI). The engines share the specification, not a translation from Rust.
Rust replays sample the connection to production. No timing claims.

## Reproduce

Use Python 3.11+, Java 21, the .NET SDK with net8.0 support and stable Rust.
A complete Core run may use 4 GB of heap.
The optional bootstrap checks SHA-256 before unpacking the three archives
under `.tools/models`. Stateright has a separate locked workspace there for
build output; its sources and lock file live under `scripts/models/stream`.
No global verifier installation or additional runtime dependency.

```sh
bash scripts/bootstrap.sh --models
python3 scripts/models/check.py
cargo +stable test --locked -p ritsu-core-proto -p ritsu-http -p ritsu-ws --lib --test client --test system_model system_model
bash scripts/models/delivery.sh 20
cargo +stable test --locked -p ritsu-http --features test-clock --test recovery
cargo +stable run --locked --manifest-path scripts/models/stream/Cargo.toml --target-dir .tools/models/target
```

For one system append its module name, for example `check.py Core`. The other Core
variants run alone, for example `check.py --cut 2-3-true Core` for two publishers,
three workers and own event queues. `TLC_WORKERS=auto` uses all processors.
[The runner](../scripts/models/check.py) checks `Spec`, `Safe` and `Progress`,
then substitutes `Defect` for `Init` and requires **both** an invariant
counterexample and a temporal counterexample in separate TLC runs. The
symbolic control must also violate an invariant. A compiler error, timeout
or unsupported formula does not count. Terminal states stutter; deadlock
reporting is off because termination is intentional. Check termination by
leads-to properties, not by the absence of TLC deadlocks.

The runner creates a second TLC root that restricts `Next` to selected
action sequences, exports its reachable graph and compares post-state fields
against the checked-in `.trace` files. A missing or ambiguous step fails.
Use `--export` only to regenerate the fixtures; inspect their diff and rerun
the Rust tests. Each row is the action followed by the fields named in
`PATHS`; a blank line starts a fresh instance. This is not exhaustive trace
refinement. A model step may stand for a whole critical section, and several
steps may fit inside a single production call.

The `.trace` files need LF line endings, which `.gitattributes` sets. Git once checked them out with
CRLF on Windows. The tests then found no blank line between two paths and panicked on the first
one. macOS failed in the same way with CRLF, so this was the fixture and not Windows.

## What the checks cover

- [Core](../scripts/models/Core.tla): three publishers, three workers, one hot queue
  and one event for its owner A. Insertion, the claim of the sleeper's bit and the token
  are separate steps, and so are A's bit, look, park, wake and departure. A worker can
  stop in user code for ever; one that sleeps is in the sleep gate. `--cut` selects two
  or three of each and either the shared event queue or one queue per worker with one
  lookout, as on the experimental branch `own-queues-adaptive`. Helpers are counted,
  not named, which is the symmetry reduction. A helper parks in one step that ignores
  new work, so its last look can be out of date. The direct call of a helper by
  `Shared::offer` is left out, so only the watcher can help; that makes progress harder
  to show, not easier. Assume that steps in runtime code finish, that repeated chances
  to patrol, steal and look at events are taken, and that the shutdown deadline comes.
  Nothing is promised for tasks while every worker is stopped for good. The
  `acb5f30e` control leaves a stopped owner's driver wait stranded.
- [Descriptor and Worker](core-model-gaps.md): the native re-registration and
  worker startup-to-reap cuts. Each model has three exported paths and its own
  fault control; the native, Loom and Shuttle cases check corresponding cuts
  independently rather than consuming the entire `.trace`.
- [Handoff](../scripts/models/Handoff.tla): one seat, three waiters and two scopes over
  one pool. B and C hold both places of the inner scope while they wait for the seat.
  Holders return or panic, waiters cancel, and the first waiter's replacement waker
  panics or not. Scopes have no parent, so a limit is never inherited. `e59697ab`
  omitted the outer recheck. [P](../scripts/models/Delivery.p) independently samples
  the two message orders, one sender per event, seed 17, at most 100 scheduling steps.
  P does not run Rust or model unwind itself.
- [HTTP/2](../scripts/models/Http2.tla): two streams fill the stream limit, the window
  and the control queue hold two, a turn reads three frames and each rate class has
  one token (native: 100 streams, 128 replies, 32 frames; PING 16, SETTINGS 8,
  RST_STREAM 64, own resets 64, empty or late DATA 4096). The peer can flood each
  class, open too many streams before or after its SETTINGS ACK, never read, and go on
  after GOAWAY. An error closes at once. Assume that a stopped connection's streams
  end, by the handler or their time limit, and that a blocked socket meets the write
  deadline. The turn writes its replies before it reads again, unless the socket is
  blocked; without that cut a peer could keep a stopped connection open. `4e0658e5`
  needed shutdown grace to close an empty stopped connection. Not modeled: the PRIORITY
  class, header blocks, the SETTINGS ACK deadline, fractional refill and fairness
  between streams.
- [Pool](../scripts/models/Pool.tla): two sockets and two requests, reused without end.
  A complete unsolicited response can arrive at every point and any look can be
  interrupted; the second interruption gives up. A response never reaches the other
  request, and bytes that were there before the checkout was decided reach none.
  Bytes that come **after** the decision do: HTTP/1.1 has no tag to tell them from the
  answer. `NoUnsolicited` states the stronger claim, and the check requires it to
  fail. `580800b8` forgot the rest of an upload.
- [Upgrade](../scripts/models/Upgrade.tla): one response and one flush in either order,
  two messages that arrive together with the 101, close from both sides, timeout, and
  loss of the task at any point. The connection counts until its task is gone.
  `1f08d75b` let an early answer bypass the flush.
- [Recovery](../scripts/models/Recovery.tla): one HTTP/1 connection with an integer clock,
  from the backlog to the return of its seat, and the other seats as a number. The peer
  picks the next event and its time freely, also at the limit and after an interrupted
  poll, with a full and a free table. The runner derives these cases from the search and
  requires all 266. `Safe` contains the [bound B](overload.md#how-long-a-connection-keeps-its-seat)
  on the time that a seat is held. `Slack` claims one tick less and must fail, as must
  the bound without a response rate, a last byte, a body limit, an age or an end of an
  upgrade, and for HTTP/2. The limits are one to three ticks; the general case is
  [proved](http-server-proof.md#longest-hold). Assume that time goes on, that a task runs
  when its limit ends, that handlers end and that the other connections leave.
  The defect lets an interrupted write start its limit again (decision 0244).

Wrong variants change one line each and TLC must reject all of them; they are listed
in `MUTANTS` of the runner. The states below come from complete searches.

| Model | Distinct states | Actions | Replay paths / post-states | Rejected, besides the historical control |
| --- | ---: | ---: | ---: | --- |
| Core, 3 publishers, 3 workers, shared queue | 168,780 | 26 | 9 / 104 | park over a set token; no look after the bit; claim without a token |
| Descriptor | 20 | 8 | 3 / 21 | — |
| Worker | 21 | 9 | 3 / 28 | — |
| Handoff | 160 | 16 | 9 / 68 | forget the third waiter; keep the inner place |
| HTTP/2 | 19,283 | 28 | 15 / 56 | read with a full queue; lose unread bytes on reset; no frame limit in a turn |
| Pool | 718 | 11 | 8 / 34 | take an interruption for silence |
| Upgrade | 50 | 11 | 5 / 40 | return the seat at the 101; drop bytes read with the 101 |
| Recovery | 160,051 | 22 | 13 / 175 | restart the write limit at each byte; no limit in a phase; return the seat twice; keep the charge of a lost peer |

With own event queues the same three lines are rejected, and two more that leave
no bad state but a fair cycle: help only when every worker is stopped, and look at
events only when every worker is stopped.

Core in all eight variants, as publishers-workers, shared queue / own queues: 2-2
24,264 / 23,736, 2-3 53,628 / 52,044, 3-2 76,032 / 74,784, 3-3 168,780 / 165,036 states.
There is no fair cycle in which queued work waits for ever unless every worker is
stopped for good, and no insertion whose wake is lost. This answers the question the
first version left open, within these bounds and assumptions.

Pool and Upgrade have inductive invariants: Apalache shows that `Init` implies
`Inductive` and that one step from **any** state in `Inductive` stays there. Their
safety therefore has no bound on the number of steps, only on sockets, requests and
messages. Core, Descriptor, Worker, Handoff and HTTP/2 are checked symbolically
to a depth and by TLC completely, Recovery by TLC alone.

## What each action stands for

Every action must fire, or the check fails. The Rust replays are
[Core and Handoff](../crates/ritsu-core-proto/src/runtime/model_tests.rs),
[HTTP/2](../crates/ritsu-http/src/h2/acceptance.rs), [Pool](../crates/ritsu-http/tests/client.rs),
[Upgrade](../crates/ritsu-ws/tests/system_model.rs) and
[Recovery](../crates/ritsu-http/tests/recovery.rs), which also compares every time. They drive components, not OS
waits, live races or the memory model.

| Model | Action | Production |
| --- | --- | --- |
| Core | Publish, Queue | `Shared::schedule` or `give` up to the lock; `Queue::enqueue` |
| | Tell, SetToken | `Marks::tell` after the unlock; `Marks::wake` |
| | Arm, Check, Found | `Lookout::enter` with `Marks::set_asleep`; `has_work` in `Duty::sleep` |
| | ParkA, Refused, WakeA, Spurious | `Marks::try_park` and `take_token` in `Duty::park` |
| | LeaveA, WakeB | `Duty::leave`, then `Lookout::leave` |
| | ParkB, Patrol, Steal, Poll | `Duty::sleep`; `Shared::patrol`; `Shared::steal`; `Queue::pop` |
| | StopA, StopB, ResumeA, ResumeB | user code in a poll, no runtime call |
| | Ready, WorkerIO, Look | `Driver::alarm`; `Driver::deliver`; `State::look` and `Driver::rescue` |
| | Shutdown, Deadline | `Phase::raise`; `Lookout::stop` and `Driver::close` |
| Handoff | Join, Nest, Replace | `Scope::reserve`, first and later polls |
| | ObserverDrop, Panic, Delivered | release of the seat in the old waker's destructor; the new waker's `wake` |
| | Recheck, PollA | the look after the observer; the next poll |
| | Return, Panic, Cancel, Release | drop of the reservation, also in unwind |
| HTTP/2 | Open, Second, Refuse, Overflow, FloodRefused | `Streams::head` and `reject`; `Driver::reset` |
| | Data, LateData, Empty, FloodEmpty | `Streams::data` |
| | Consume, Grant | `Streams::consume`; the connection WINDOW_UPDATE of the driver |
| | Reset, FloodReset | `Streams::stream_control` |
| | Ping, Pong, FloodPing | `Streams::receive` with `ping_cost` |
| | Settings, Ack, FloodSettings | `settings_frame`; `SettingsAck` in `Streams::receive` |
| | FloodQueue | the 128 replies in `Wire::read_into` and `Wire::next` |
| | Refill, Turn, Write, Block, Expire | `Rates::pay`; `Driver::step`; `Wire::write`; the socket; `Streams::tick_with` |
| | Shutdown, Drain, Finish | `Driver::stop`; end of the streams; the exit test in `Driver::run` |
| Pool | Checkout, Interrupt, Stray, End, Exhaust, Borrow | `Pool::take`; `check_idle` with `Transport::probe` |
| | Inject, HalfClose | the server |
| | Finish, Reuse, Displace | `Checked::attempt` and the response; return to the pool |
| Upgrade | Reply, Coalesced, Flush, Switch | `ClientConnection::upgrade`, `Upgraded::into_parts` |
| | ReadEarly, Local, Peer, Send, Complete, Timeout | `WebSocket::recv`, `start_close`, `flush` |
| | Drop | drop of the `Seat` in `serve`, and of the socket for the place; [checked over TCP](../crates/ritsu-http/tests/upgrade.rs) |
| Recovery | Admit, Leave, Ready | `accept_loop`; drop of its `Seat`; `prepare` |
| | First, Blank, Parsed, Upload, Malformed | `Core::next_head` and `prepare` |
| | Answer, Respond, Upgrade | the handler with `Exchange::start`, `respond` or `upgrade` |
| | Piece, Drained, Trickle | `Transport::read_body`, `Core::drain`, `discard_input` |
| | Take, Flushed, Closed | `write_once` with `Pace`, `resume`, `close_write` |
| | Tick, Expire, Interrupt | the limits from `server_wait::limit`; a poll without an answer |
| | HalfClose, Disconnect | the client |

Two actions have no trace replay. Consume is covered by
`half_window_grants_never_precede_consumption_or_follow_stream_end` and Drain by
`d13_one_goaway_before_settings_ack_and_finish_admitted_requests`. The runner prints
this list on every run. Upgrade in Recovery is in the
model of that name, and seats and setup are checked over TCP in `serve.rs`, not in the
replay. The own-queue variant has no replay, because its code is not
on this branch.

[Stateright](../scripts/models/stream/src/main.rs) explores a separate
competing-receiver cut on production futures. After a ready element in an
ordered or unordered buffer of size 1–3, register a peer and send one value,
optionally dropping the buffer before or after registration. Rebuild the
futures for each send history. Demand a wake **and** a successful poll. Raw
polling without `Next`'s release reproduces the lost place (`ddb2b526`).
This is exhaustive for that finite action tree, not concurrent polling.
