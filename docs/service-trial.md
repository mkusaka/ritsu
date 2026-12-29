# Service trial: a paste room with a storage dashboard

**The public APIs were enough for this HTTP/1.1 service.** The main risk for a
team porting from Tokio is not HTTP parsing. It is budgeting tasks that need to
start other tasks before they can finish. The demo already accounts for this;
that calculation is easy to miss in a new service. Nothing in this trial alone
blocks 1.0. It does not establish readiness for production or test HTTP/2.

## Run it

The example extends [ritsu-demo](demo.md), rather than copying its storage,
TLS, chat and shutdown code into a second server. On Unix, this runs the real
binary with a fresh test certificate and a second loopback HTTP server:

```sh
cargo +stable test --locked -p ritsu-demo --features service --test service -- service_trial --exact --nocapture
```

For interactive use, start the [key-value example](../crates/ritsu-http/examples/kv_server.rs)
in one terminal:

```sh
cargo +stable run --locked -p ritsu-http --example kv_server -- 127.0.0.1:8090
```

In another, set `CERT` and `KEY` to a PEM chain valid for localhost and its
private key. Use a private data directory. Neither service authenticates users.

The value must be decimal bytes without a newline. Set it and run the service:

```sh
curl -f -X PUT --data-binary 500000 http://127.0.0.1:8090/kv/quota
RITSU_DEMO_QUOTA_PORT=8090 cargo +stable run --locked -p ritsu-demo --features service -- \
  --http off --https 127.0.0.1:8443 --tls-cert "$CERT" --tls-key "$KEY" \
  --max-paste-bytes 131072 --max-pastes 100 --max-connections 32 --drain-ms 5000
```

With `CA` pointing at the trusted issuing certificate, try:

```sh
curl --cacert "$CA" -T Cargo.toml https://localhost:8443/pastes/manifest
curl --cacert "$CA" https://localhost:8443/pastes/manifest
curl --cacert "$CA" https://localhost:8443/summary.json
```

Connect two WebSocket clients to `wss://localhost:8443/chat?name=ann` and
`wss://localhost:8443/chat?name=bob`. A text message goes to both. SIGTERM or
Ctrl-C starts the drain. See [the demo](demo.md#behavior) for the budget and
what happens if a worker blocks.

[The handler](../crates/ritsu-demo/src/route.rs) returns a numeric JSON object:
`{"count":2,"upper_median_bytes":131072,"quota_bytes":500000}`. It snapshots
only sizes, releases the index lock, then sorts on the blocking pool. The upper
median is element `count / 2` in ascending order, or zero for an empty store.
The quota is advisory: `--max-store-bytes` still controls admission and supplies
the displayed value when the port is unset. A configured lookup reads at most
20 bytes, never follows redirects and returns 502 on failure. It retries only a
timeout, transport failure or unexpected EOF, once, with jitter. The lookup and
the snapshot are not one transaction.

## Where the code got longer

These are source comparisons with Tokio 1.55 and hyper 1.13, not measurements.
“Should fix” means a plausible operational mistake with a workaround; “minor”
means local boilerplate. All five fixes are documentation only.

### Should fix: capacity includes work inside a request

[Config::check](../crates/ritsu-demo/src/config.rs) reserves space for
`listeners * max_connections + hook_jobs + 2 + MAX_UPLOADS`. Why more than the
connection count? [Store](../crates/ritsu-demo/src/store.rs) calls
`spawner.shield(section).await?` so an interrupted commit can finish. Reading
[shield](../crates/ritsu/src/runtime/shield.rs) shows that this needs admission.
If every slot belongs to a parent waiting for a child, waiting for space cannot
help. Tokio's `spawn` has no such task capacity; an application semaphore there
can still cause the same problem. **Closed:** `shield` and `spawn_wait` now link to a
[worked listener budget](../crates/ritsu/src/runtime.rs#L294-L301).

### Should fix: shutdown does not include shared blocking work

`runtime.shutdown_graceful(rest, STRAGGLERS)` sounds like a single deadline.
[The implementation](../crates/ritsu/src/runtime/shutdown.rs) starts a second
clock after the first wait. More importantly, [blocking::spawn](../crates/ritsu/src/blocking/shared.rs)
runs outside that runtime. Dropping the future after admission does not stop
the closure, and shutdown does not join it. Tokio normally waits for its own
blocking jobs on runtime drop, though a timed shutdown can also leave them
running. This is why the sort owns only a disposable snapshot. For important
side effects, track completion separately. **Closed:** `shutdown_graceful` links to
[waiting for shared jobs](../crates/ritsu/src/blocking/shared.rs#L49-L67).

### Minor: streaming across two different interfaces

`AsyncRead::read(&mut file, &mut piece).await?` and
`exchange.write(&piece[..n]).await?` look like a copy operation, but
[Exchange](../crates/ritsu-http/src/server.rs) has its own read, write and
finish methods, not the byte-stream traits. [File](../crates/ritsu/src/fs.rs)
has an inherent `write_all(Vec<u8>)` that takes ownership, not a slice. Tokio's file
extension methods take slices. A bare hyper body also needs a frame loop or an
adapter, so the whole loop is not extra Ritsu cost. **Closed:** the [download and upload recipe](../crates/ritsu-http/README.md#streaming-a-file-in-either-direction)
shows both slice paths and `finish()`.

### Minor: errors at the boundary

`blocking::spawn(work).await?` failed to compile with `From<JobError>` missing
for `ritsu_http::Error`. `.await.map_err(Error::other)?` works. A hyper service
can choose its own error type. More confusing at run time, the [conversion of
Elapsed](../crates/ritsu-http/src/error.rs) says `timed out: application`, not
which dependency timed out. The handler logs `quota lookup` separately. **Closed:** the
[handler example](../crates/ritsu-http/README.md#errors-at-the-handler-boundary)
names the dependency and converts job errors explicitly.

### Minor: two retry policies and several clocks

`client.get(&url).await?` stops at the response head. A timeout there alone
would leave the body outside the budget. `Retry::deadline` bounds the entire
run, not each try. This service uses `timeout(Duration::from_secs(1), fetch())`
inside `Retry::run_if`, where `fetch` also reads the body. The [pool](../crates/ritsu-http/src/pool.rs)
can independently retry an idempotent request on a stale reused connection.
A fresh client per summary avoids that ambiguity but gives up cross-request
reuse. Bare hyper does not supply this pool; explicit end-to-end deadlines are
needed there too. **Closed:** the [bounded GET](../crates/ritsu-http/README.md#bounded-get)
counts attempts and covers the body under both deadlines.

## Evidence and limits

[service_trial](../crates/ritsu-demo/tests/service.rs) checks a multi-piece HTTPS
upload, 413 and storage exhaustion, a stalled upstream body followed by a second
GET, invalid quota data, broadcast to two peers, backlog recovery and a slow
replacement interrupted after three bytes reached disk. The old file must still
be readable. The test waits for a background compaction, zero chat members,
only the probe request and connection, no extra runtime tasks or open descriptors
relative to the probe baseline, and an empty temporary directory. A final upload
finishes **after** the shutdown signal. The child must exit cleanly, with just
the expected paste and no temporary file. Chat and deliberately interrupted
clients use the plain loopback listener; the dashboard and normal file operations
use verified TLS. These are finite checks, not a proof of leak freedom, a soak,
or a latency result.
