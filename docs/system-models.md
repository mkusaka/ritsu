# System models and Rust replays

Run [System models](../.github/workflows/system-models.yml) manually for the
wider symbolic search. These checks are **not** a proof of the runtime.
TLC explores the reachable finite graph including fair cycles; Apalache
checks the same safety predicates symbolically through 5 transitions (12
in CI). The engines share the specification, not a translation from Rust.
Rust replays sample the connection to production. No timing claims.

## Reproduce

Use Python 3.11+, Java 21, the .NET SDK with net8.0 support and stable Rust.
The optional bootstrap checks SHA-256 before unpacking the three archives
under `.tools/models`. Stateright has a separate locked workspace there for
build output; its sources and lock file live under `scripts/models/stream`.
No global verifier installation or additional runtime dependency.

```sh
bash scripts/bootstrap.sh --models
python3 scripts/models/check.py
cargo +stable test --locked -p ritsu-core-proto -p ritsu-http -p ritsu-ws --lib --test client --test system_model system_model
bash scripts/models/delivery.sh 20
cargo +stable run --locked --manifest-path scripts/models/stream/Cargo.toml --target-dir .tools/models/target
```

For one system append its module name, for example `check.py Core`.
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

## What the checks cover

- [Core](../scripts/models/Core.tla): two workers, one movable admission and
  one event for A. Split publication from enqueue, combine insertion and the
  sleeper claim, then model bell receipt, patrol, steal and service. A worker
  can stop and resume repeatedly. A parked worker is in the sleep gate; one
  stopped in user code is not. `WorkerIO` abstracts shared queue service by
  any non-stalled worker. Under total stall the dedicated lookout samples at
  1 then 10 ms; two all-asleep looks allow rest. These are labels, not wall
  time. Assume eventual publication, bell receipt, timer ticks and shutdown
  deadline, and fair search and I/O turns when repeatedly available. No task
  poll is promised if both workers stay stopped. Shutdown ends by service or
  cancellation and retires outstanding driver waits, not by preempting user
  code. The `acb5f30e` control leaves a stopped owner's driver wait stranded.
  [Replay](../crates/ritsu-core-proto/src/runtime/model_tests.rs) uses the
  real queue, marks, arming gate, phase, due timer, rescue and driver close.
  It drives these components directly, not `Shared::keep_watch`, OS wake
  delivery, the memory model, timer accuracy or actual thread joining.
- [Handoff](../scripts/models/Handoff.tla): one held seat, the scope observer
  and at most one successor. A panicking replacement can refund the grant
  while the outer poll is running. Require a live binding or a claimed seat,
  exclusive allocation and eventual release, assuming callbacks finish or
  unwind and notified holders poll and return seats. `e59697ab` omitted the
  outer recheck. The same Rust replay uses `Scope::reserve`, a last-clone
  destructor, a real panicking `Wake`, cancellation and a successor returning
  before or after recheck. [P](../scripts/models/Delivery.p) independently
  samples these two message orders, one sender per event, seed 17, at most
  100 scheduling steps. It checks the seat after both deliveries and must
  reject the old rule. P does not run Rust or model unwind itself.
- [HTTP/2](../scripts/models/Http2.tla): one stream, two units per receive
  window, two queued control replies, two tokens each for PING and SETTINGS.
  Check conservation across DATA, consumption, reset and late DATA; account
  for replies and cut off admission on local GOAWAY. Refill represents a full
  burst interval. After refusal assume a stream end or timeout, credit turns
  and writable output. `4e0658e5` needed shutdown grace to close an empty
  stopped connection. [Replay](../crates/ritsu-http/src/h2/acceptance.rs)
  drives the real driver, including one connection-only WINDOW_UPDATE, stalled
  then drained ACKs, the native 16/8 burst limits and early refusal without
  shutdown. The model folds fatal rejection into drain; the flood paths stop
  at the driver's error. It does not prove the wire codec, fractional refill,
  multi-stream fairness or the native 128-entry queue bound.
- [Pool](../scripts/models/Pool.tla): one cached connection and checkout,
  observed unsolicited data or EOF, arbitrarily repeated interruption (count
  saturates at two) and read half-close during an upload. Assume an eventual
  probe decision and writable peer. `580800b8` forgot the rest of an upload.
  [Replay](../crates/ritsu-http/tests/client.rs) checks replacement versus
  reuse and the bytes received after half-close. The one-poll client may see
  only the first interruption; another may occur during response reading.
  `Unknown` **permits a best-effort attempt**, not a conclusion of silence.
  The [two-poll experiment](checkers.md#five-positive-checks-and-five-controls)
  shows why a second interruption still does not certify a clean connection.
  No guarantee against input arriving after the observation.
- [Upgrade](../scripts/models/Upgrade.tla): one response and one HTTP flush
  in either order. `1f08d75b` let an early answer bypass flush. Require both
  before handoff, at most one close frame, and completion or timeout after
  either side starts close. Assume HTTP flush completes and close turns and
  clock advance, not peer cooperation. [Replay](../crates/ritsu-ws/tests/system_model.rs)
  uses a buffered HTTP client, then the client WebSocket over that stream.
  It checks the switch, close bytes, peer status and timeout, not handshake
  validation, frame fragmentation or split ownership.

[Stateright](../scripts/models/stream/src/main.rs) explores a separate
competing-receiver cut on production futures. After a ready element in an
ordered or unordered buffer of size 1–3, register a peer and send one value,
optionally dropping the buffer before or after registration. Rebuild the
futures for each send history. Demand a wake **and** a successful poll. Raw
polling without `Next`'s release reproduces the lost place (`ddb2b526`).
This is exhaustive for that finite action tree, not concurrent polling.
