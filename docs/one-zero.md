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
| Semver checks | **Open** — [public TLS dependency](../CONTRIBUTING.md#tls-compatibility-at-release-time) | Save a reviewed API baseline and compare supported feature sets in CI, including re-exported types. |
| User documentation | **Open** — [guide](guide.md) still describes experimental APIs | Check missing docs, links and examples from packaged crates; publish migration and support notes. |
| Repository licence | **Met** — [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE) | Keep manifest declarations consistent with [these terms](../README.md#license). |
| Archive contents | **Open** — `cargo +stable package --list -p NAME` finds neither licence in `ritsu`, `ritsu-http`, `ritsu-tls` or `ritsu-ws`; [ritsu](../crates/ritsu/Cargo.toml) also lacks a packaged README | Include both texts and a user guide; check each archive outside the checkout. |
| Minimum Rust version | **Waits for the owner** — no `rust-version` in [runtime manifest](../crates/ritsu/Cargo.toml) | Choose a floor and raise policy, declare it and test dependency resolution on that compiler. |
| Published names | **Waits for the owner** — [workspace](../Cargo.toml) names are local, not evidence of registry ownership | Choose the public crates and verify name availability, owners and publishing rights for every dependency. |
| Package metadata and delivery | **Open** — [runtime](../crates/ritsu/Cargo.toml) and [HTTP](../crates/ritsu-http/Cargo.toml) disable publication and use path-only dependencies | Add descriptions, repository and README links, version internal edges and dry-run packaging in dependency order. Install a clean consumer without path overrides. |
