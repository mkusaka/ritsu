# Ritsu 1.0: release evidence

**Not ready.** The new core is still a prototype and the native HTTP/2 server is private. HTTP/3 remains experimental. This is the release checklist. The [roadmap](plan.md#goal) defines scope and acceptance rules; the linked reports give the detailed tests and thresholds. Packaging steps are release preparation, not new performance or feature requirements.

| Condition | State and evidence | Next step |
| --- | --- | --- |
| New task core | **Waits for the owner** — [prototype](../crates/ritsu-core-proto/src/lib.rs), not the default | After rehearsal, approve the [single replacement](task-core-stage2.md) and its rollback point. |
| File I/O | **Open** — [owned buffer tests](files.md#checks) on the present runtime | Repeat cancellation and teardown on the replacement, separately for the pool and [strict ring](uring.md). |
| Network I/O | **Open** — [readiness checks](io.md#registration-proof-boundary) stop at the kernel | Exercise cancellation, stale events and shutdown on each driver after migration. |
| HTTP/1.1 | **Open** — [client and server](../crates/ritsu-http/README.md) work today | Replay framing, body limits, pool reuse and graceful drain on the candidate. |
| HTTP/2 | **Open** — [test-only server](http2-api.md) missed the [comparison](http2-measure.md) | Resolve [h2spec and driver checks](status.md#in-work), agree on the handler and budgets, pass the adoption gate and ship the server. |
| TLS | **Open** — [loopback tests](../crates/ritsu-tls/tests/https.rs) cover HTTP/1.1 | Settle ALPN defaults and test negotiation, handshake deadlines and close on both protocols. |
| WebSocket | **Open** — [bounded frames and writes](../crates/ritsu-ws/README.md) | Repeat upgrade, slow-reader, cancellation and close tests over plain and encrypted streams. |
| Client isolation | **Waits for the owner** — [admission policy](fair-admission.md) unresolved | Choose pre-authentication and tenant limits; test excess tasks, bytes, jobs and time against a healthy neighbour. |
| Attack review | **Open** — [runtime](security-runtime.md) and [protocol](security-protocols.md) reviews predate replacement | Repeat both on shipping code and dependencies; close every applicable finding and rerun [controls](audit-rehearsal.md). |
| Private reporting | **Met** — [security policy](../SECURITY.md) | Check the contact before tagging. |
| Production invariants | **Open** — [partial proofs](proof-roadmap.md), including [shutdown](task-core-shutdown.md) | Connect production cancellation, wakes, ownership and protocol budgets to proofs with negative controls; publish remaining [assumptions](tcb.md). |
| Tail latency and help | **Open** — [earlier p99 miss](task-core-tail.md); [blocked-worker sample](task-core-blocked.md) | Recheck help and blocked I/O, then judge 8/12-worker p99 by the [owner’s rules](task-core.md#conditions-for-replacing-the-present-core). |
| CPU and throughput | **Open** — [light-load CPU miss](task-core-shards.md) | Resolve it before paid comparisons of balanced and skewed throughput. Only the owner can accept a CPU-only miss. |
| Endurance | **Open** — [older soak](core-soak.md) | Agree on cost and run the replacement for 24 h or more; record leaks, hangs and [overload recovery](overload.md). |
| Real application | **Open** — [paste and chat service](demo.md#runs) ran on the old core | Repeat sustained load and bounded shutdown on the release build. |
| Platforms | **Met** — [support matrix](platforms.md): Linux primary, macOS tested, Windows fallback | Refresh CI links and feature exceptions after migration. |
| Stable API | **Open** — [breaking changes identified](api-review.md) | Finish admission, placement and abort changes together with adapters; freeze features and cancellation contracts. |
| Semver checks | **Open** — [baseline proposal](#api-comparison) includes rustls type identity | Check cost and negative controls before adding an informational job. |
| User documentation | **Open** — tested [503 retry](../crates/ritsu-http/README.md#retry-a-busy-get-once) and [chat disconnect](../crates/ritsu-ws/README.md#connection); [HTTPS](../crates/ritsu-tls/examples/https_server.rs) checks drain | Check links and examples outside the checkout, including the [guide](guide.md) used by runtime doctests; publish migration and support notes. |
| Repository licence | **Met** — [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE) | Keep manifest declarations consistent with [these terms](../README.md#license). |
| Archive contents | **Met for lists** — [package check](../scripts/packages.sh) requires a README and both licence texts matching the repository in all six user crates | Run after fetching locked dependencies. Verify extracted archives separately before release. |
| Minimum Rust version | **Waits for the owner** — Rust 1.95.0 builds the six crates with the current lockfile on macOS; [operation IDs](../crates/ritsu/src/sim/completion.rs) require [AtomicU64::try_update](https://doc.rust-lang.org/std/sync/atomic/struct.AtomicU64.html#method.try_update), stable since 1.95 | Choose a support and raise policy before declaring `rust-version`; check other targets and fresh resolution. |
| Published names | **Waits for the owner** — [workspace](../Cargo.toml) names are local, not evidence of registry ownership | Choose the public crates and verify name availability, owners and publishing rights for every dependency. |
| Package metadata and delivery | **Open** — six [user crates](../scripts/packages.sh) have metadata and versioned paths; `publish = false` remains | Plan delivery of the [runtime dependencies](../crates/ritsu/Cargo.toml), separate private test tools, dry-run in dependency order and install a clean consumer without path overrides. |

## API comparison

Proposed, not a gate. Pin `cargo-semver-checks` and Rust in a read-only CI job.
Use the PR base SHA on main (the previous main SHA for a push), not a registry
release. With both commits available run `cargo semver-checks check-release
-p NAME --baseline-rev SHA --default-features` for each package in
[the list](../scripts/packages.sh). Repeat with supported opt-ins such as
`ritsu` macros and process, `ritsu-ws/http`, the three compatibility adapters
and `ritsu-tls/http` with each provider separately. Keep test hooks and unstable
protocols out. Save diagnostics and both SHAs; review changes even if the
package version already permits a break.

A signature diff can miss a [change of rustls identity](../CONTRIBUTING.md#tls-compatibility-at-release-time).
Compare the resolved rustls package ID on the direct TLS edge in each locked
`cargo metadata` graph. Flag changes for review. Compile a consumer of each
revision against the baseline rustls dependency, passing its `ClientConfig`
and `ServerConfig` where `ritsu_tls::rustls` types are expected. An incompatible
second copy must fail that check. Before enabling the job, demonstrate detection
of both a removed export and a rustls mismatch, and confirm a cold run including
tool setup takes less than five minutes without a new secret.
