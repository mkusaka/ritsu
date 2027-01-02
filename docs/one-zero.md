# Ritsu 1.0: release evidence

**Not ready.** Qualify the moving core before stabilizing the [native HTTP/2 server](one-server.md). [Attempt 1](task-core-swap-checks.md#candidate-2-dispatch-record) missed; the fixed core still ships. HTTP/3 is not a 1.0 condition. The [roadmap](plan.md#goal) sets scope and thresholds; packaging checks do not replace them. Small API additions are tracked separately as [feature candidates](feature-candidates.md); they do not gate 1.0.

On `706f4478`, [Checks](https://github.com/mkusaka/ritsu/actions/runs/53251398066) and [macOS readiness](https://github.com/mkusaka/ritsu/actions/runs/53251398056) passed. The January 2 scheduled [deep checks](https://github.com/mkusaka/ritsu/actions/runs/53241108333), [fuzzing](https://github.com/mkusaka/ritsu/actions/runs/53237388015) and [TLS duplex](https://github.com/mkusaka/ritsu/actions/runs/53232238482) passed on earlier main revisions. They are not a run on the replacement or a long soak.

## Decisions only the owner can make

| Question | Recommendation | What waits |
| --- | --- | --- |
| Can the new core ship if it misses only light-load CPU? | No by default. Consider an exception only after the free screens and paid 8/12-worker comparison quantify the trade-off and all other gates pass. Keep the approved help and p99 limits. | [Core promotion](task-core.md#conditions-for-replacing-the-present-core) in that case only. |
| May the rehearsed changes to worker placement, capacity and other public behavior ship? | Keep the switch reversible. Approve explicit changes only after comparing the public tests; never ignore a pin or reinterpret a per-worker number silently. Make the already accepted spawn, placement and abort API changes separately. | [Final switch and API freeze](task-core-stage2.md). |
| Where and at what cost may the final core run for 24 hours? | Approve a native Linux host and budget once the exact candidate passes the shorter runs. | [Long soak and overload sign-off](core-soak.md). |
| What should stable HTTP/2 promise? | Keep `serve_requests` and typed `RequestExchange<S>` beside H1, use server preference `h2` then `http/1.1` for the mixed example, retain H1 without ALPN and the trial limits. Accept parity only with a measured resource guarantee; keep RFC 8441 out. | [Stable facade and defaults](one-server.md#decisions-before-stabilization), after the adoption gate. |
| What client work should be bounded by default? | Reserve a small pre-authentication budget, then charge opt-in tenant keys; transfer an upgrade permit with the socket. Start with explicit rather than inferred address and request-time limits. | [Isolation policy](fair-admission.md), including the upgrade boundary and tests beside a healthy client. |
| Will we promise Rust 1.95, and how can it be raised? | Declare it only after supported targets and registry-style resolution pass. Announce later raises in a minor release with migration notice; don't raise it in a patch. | Manifest `rust-version` and published support policy. |
| Which crates, names and accounts may publish? | Publish the six user crates, keep proof/test tools private and keep required executable helpers under project-controlled names. Confirm registry rights and decide whether to fold the runtime helpers in before publishing. | [Metadata, registry dry runs and unpatched install](package-delivery.md#proposed-publication-order). |

| Condition | State and evidence | Next step |
| --- | --- | --- |
| New task core | **Open** — [no qualified replacement](status.md#the-new-task-core) | Run the replacement screens, resolve any changed contracts with the owner and keep a rollback point for the [single replacement](task-core-stage2.md). |
| File I/O | **Open** — [shared cancellation and teardown tests](files.md#before-core-replacement) passed on the present runtime and prototype (pool and strict Linux ring) | Repeat cancellation and teardown on the replacement, separately for the pool and [strict ring](uring.md). |
| Network I/O | **Open** — [readiness checks](io.md#registration-proof-boundary) stop at the kernel | Exercise cancellation, stale events and shutdown on each driver after migration. |
| HTTP/1.1 | **Open** — [client and server](../crates/ritsu-http/README.md) work today | Replay framing, body limits, pool reuse and graceful drain on the candidate. |
| HTTP/2 | **Open** — the request-cost redesign passed its screen; the [one-server facade](one-server.md) is opt-in and not stable | Pass the [stable-server adoption gate](http2-gate.md) on the replacement. Retest the [supported 1.0 client, Hyper through `ritsu-compat`](http2-gate.md#client-for-10). A native client is a [feature candidate](feature-candidates.md#larger-or-policy-dependent-additions). |
| TLS | **Open** — [loopback checks](tls-proof.md#loopback-release-checks) cover 25 ALPN pairs, handshake deadlines, close and drain; the mixed listener already uses HTTP/1.1 without negotiated ALPN and never sniffs (0475). The general TLS config helper still leaves ALPN unset | Repeat on the release candidate; include both TLS providers and lock down the stable mixed listener's advertised order. |
| WebSocket | **Open** — [bounded frames and writes](../crates/ritsu-ws/README.md); the repaired echo path passed 15/15. The old fragment miss clustered on EPYC 7763, with some contribution from control variance and no extra ready-path copy or turn found; the full cause is [unresolved](websocket-cost.md#fragment-tail-miss-and-next-pilot) | Repeat upgrade, slow-reader, cancellation and close over plain and encrypted streams; keep upgrades within an application permit. |
| Client isolation | **Waits for the owner** — [admission policy](fair-admission.md) unresolved | Choose pre-authentication and tenant limits; test excess tasks, bytes, jobs and time against a healthy neighbour. |
| Attack review | **Open** — [runtime](security-runtime.md) and [protocol](security-protocols.md) reviews predate replacement | Repeat both on shipping code and dependencies; close every applicable finding and rerun [controls](audit-rehearsal.md). |
| Private reporting | **Met** — [security policy](../SECURITY.md) | Check the contact before tagging. |
| Production invariants | **Open** — [partial proofs](proof-roadmap.md), including [shutdown](task-core-shutdown.md) | Connect production cancellation, wakes, ownership and protocol budgets to proofs with negative controls; publish remaining [assumptions](tcb.md). |
| Tail latency and help | **Open** — [earlier p99 miss](task-core-tail.md); [blocked-worker sample](task-core-blocked.md) | Recheck help and blocked I/O, then judge 8/12-worker p99 by the [owner’s rules](task-core.md#conditions-for-replacing-the-present-core). |
| CPU and throughput | **Open** — [light-load CPU miss](task-core-shards.md) | Resolve it before paid comparisons of balanced and skewed throughput. Only the owner can accept a CPU-only miss. |
| Endurance | **Open** — [older soak](core-soak.md) used another revision | Run the approved 24 h or longer soak; record leaks, hangs and [overload recovery](overload.md). |
| Real application | **Open** — [paste and chat](demo.md#runs) and the [Mini-Redis port](mini-redis-port.md) exercised the current core | Repeat Mini-Redis tests, sustained load and bounded shutdown on the release build. |
| Platforms | **Met** — [support matrix](platforms.md): Linux primary, macOS tested, Windows fallback | Refresh CI links and feature exceptions after migration. |
| Stable API | **Open** — [six crates reviewed](api-review.md#before-the-freeze-2026-12-30), with extensible configurations and public rustls types settled; [all four freeze changes](api-review.md#accepted-for-the-10-freeze-2027-01-02) are in `706f4478` | After the core swap, preserve future recovery in `try_spawn`, retire placement in runtime and hyper together and keep only `abort_handle`. Recheck cancellation and the supported features before freezing; `internals`, `test-clock` and `unstable-*` are outside the stability promise. |
| Semver checks | **Informational** — [API comparison](#api-comparison) includes rustls identity | Confirm cold CI cost and review changes before release. |
| User documentation | **Open** — [first hour](guide.md#first-hour), [migration notes](coming-from-tokio.md#updating-an-earlier-ritsu), and archive-based snippets/examples | [Pin crate README links](package-delivery.md#what-the-archive-test-establishes) when the tag is chosen; replay on the replacement. |
| Repository licence | **Met** — [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE) | Keep manifest declarations consistent with [these terms](../README.md#license). |
| Archives | **Rehearsal in CI** — [package check](../scripts/packages.sh) checks six inventories, then builds a standalone consumer of the extracted crates without private test packages | This uses registry patches, not a registry. Repeat from the tag before delivery. |
| Minimum Rust version | **Waits for the owner** — [locked macOS check](progress.md) previously passed on 1.95; [Linux CI](ci.md) checks the same six libraries on 1.95.0. [Operation IDs](../crates/ritsu/src/sim/completion.rs) use `AtomicU64::try_update`, stabilized in 1.95 | Check other supported targets and fresh resolution before promising 1.95. |
| Registry delivery | **Waits for the owner** — workspace names do not establish rights and `publish = false` remains | Verify names, owners and helper delivery, separate private tests, then [dry-run in order](package-delivery.md#proposed-publication-order) and install without patches. |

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
