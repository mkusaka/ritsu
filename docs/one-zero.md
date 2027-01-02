# Ritsu 1.0: release evidence

**Not ready.** The moving core missed [attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record), and the [native HTTP/2 server](one-server.md) is an unstable prototype. HTTP/3 remains experimental. This is the release checklist. The [roadmap](plan.md#goal) defines scope and acceptance rules; the linked reports give the detailed tests and thresholds. Packaging steps are release preparation, not new performance or feature requirements.

| Condition | State and evidence | Next step |
| --- | --- | --- |
| New task core | **Open** — [no qualified replacement](status.md#the-new-task-core) | Run the replacement screens, resolve any changed contracts with the owner and keep a rollback point for the [single replacement](task-core-stage2.md). |
| File I/O | **Open** — [shared cancellation and teardown tests](files.md#before-core-replacement) passed on the present runtime and prototype (pool and strict Linux ring) | Repeat cancellation and teardown on the replacement, separately for the pool and [strict ring](uring.md). |
| Network I/O | **Open** — [readiness checks](io.md#registration-proof-boundary) stop at the kernel | Exercise cancellation, stale events and shutdown on each driver after migration. |
| HTTP/1.1 | **Open** — [client and server](../crates/ritsu-http/README.md) work today | Replay framing, body limits, pool reuse and graceful drain on the candidate. |
| HTTP/2 | **Open** — the request-cost redesign passed its screen; the [one-server facade](one-server.md) is opt-in and not stable | Pass the [stable-server adoption gate](http2-gate.md) on the replacement. Retest the [supported 1.0 client, Hyper through `ritsu-compat`](http2-gate.md#client-for-10), on the replacement. A native client is a feature candidate. |
| TLS | **Waits for the owner** — [loopback checks](tls-proof.md#loopback-release-checks) cover 25 ALPN pairs, handshake deadlines, close and drain on HTTP/1.1 and experimental HTTP/2; the [mixed listener](one-server.md#decisions-before-stabilization) uses HTTP/1.1 without ALPN and never sniffs | Choose server preference before shipping HTTP/2. Repeat on the release candidate. |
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
| Stable API | **Open** — [six crates reviewed](api-review.md#before-the-freeze-2026-12-30); extensible configurations and public rustls types settled | Resolve [owner choices](api-review.md#owner-choices). With the new core, preserve future recovery in `try_spawn`, retire placement in runtime and hyper together and keep only `abort_handle`. Recheck cancellation contracts before freezing. |
| Semver checks | **Informational** — [API comparison](#api-comparison) includes rustls identity | Confirm cold CI cost and review changes before release. |
| User documentation | **Open** — [first hour](guide.md#first-hour), 21 Rust snippets and 23 example targets tested [outside the checkout](package-delivery.md#what-the-archive-test-establishes); local README links checked | Pin external repository links to the release tag. Repeat on the replacement and publish migration and support notes. |
| Repository licence | **Met** — [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE) | Keep manifest declarations consistent with [these terms](../README.md#license). |
| Archive contents | **Met for lists** — [package check](../scripts/packages.sh) requires a README and both licence texts matching the repository in all six user crates | Run after fetching locked dependencies. Verify extracted archives separately before release. |
| Minimum Rust version | **Waits for the owner** — Rust 1.95.0 builds the six crates with the current lockfile on macOS; [operation IDs](../crates/ritsu/src/sim/completion.rs) require [AtomicU64::try_update](https://doc.rust-lang.org/std/sync/atomic/struct.AtomicU64.html#method.try_update), stable since 1.95 | Choose a support and raise policy before declaring `rust-version`; check other targets and fresh resolution. |
| Published names | **Waits for the owner** — [workspace](../Cargo.toml) names are local, not evidence of registry ownership | Choose the public crates and verify name availability, owners and publishing rights for every dependency. |
| Package metadata and delivery | **Waits for the owner** — six [user crates](../scripts/packages.sh) run with extracted dependencies and local patches; `publish = false` remains | Choose [helper names and delivery](package-delivery.md#proposed-publication-order), separate private tests, dry-run in order and install without patches. |

## API comparison

The [informational CI job](ci.md#public-api) compares all six unpublished
[user crates](../scripts/packages.sh) with a Git baseline, not the registry.
[Eleven comparisons](../scripts/api-diff.py) cover defaults and combined
supported opt-ins, separating the two TLS providers. They omit `test-clock`,
`internals` and `unstable-*`. Assuming a patch release exposes breaks even
when the crate version has already changed. This is not exhaustive coverage
of feature combinations, platforms, signature changes or behavior.

In a temporary copy, `cargo-semver-checks` 0.52.0 reported the removal of
`ritsu_ws::handshake::accept_key` and a third argument to
`ritsu_http_proto::Headers::matches_etag`. It missed a simulated rustls
upgrade in all three TLS configurations (the same 0.23.49 source repackaged
locally as 1.0.0). Comparing the direct `ritsu-tls` rustls package ID in
both locked metadata graphs caught it. Even compatible updates can flag a
change. At release, [check type identity](../CONTRIBUTING.md#tls-compatibility-at-release-time)
with a consumer passing baseline `ClientConfig` and `ServerConfig` values
where the new re-export's types are expected.
