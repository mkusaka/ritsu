# Share the proof, not the parser

**Proposal for 1.0: keep direct Rust decoders. Share a Verus proof over their contracts, and check driver traces before proving the transitions.**
On two HTTP/2 frame kinds, the direct decoder used the same round-trip and split proof as a rule combinator, with 14 fewer proof lines and the same allocation count.
The next gap is not another length check: at one turn the driver had written all 10 bytes but flushed only 3. Returning success then would lose the receipt guarantee.
Neither trial closes a [production proof](proof-roadmap.md). No change to public API, dependencies, defaults or release order.

## Choices and reasons to stop

These are recommendations, not approvals. **Run** means local proof or test below. **Read** means source inspected, not executed. **Claim** means an author's result, not reproduced. Judgments and costs are estimates.
Require a simple API and no weaker rejection, byte boundary, isolation or cancellation contract. Then protect p99 and blocked-worker help, then CPU and throughput, then coverage of more formats.
Reject release tracing or new waits. Proofs and tests erase or stay outside the user build; only a decoder replacement would need new matched server runs. Counts do not predict latency.

| Approach | Drop it if | Evidence and next cost | Verdict |
| --- | --- | --- | --- |
| Direct Verus steps, one proof parameterized by the parser | It needs a trusted mirror, or the second parser must restate the byte proof | Run: two implementations, one checked argument. Port one real header and its invalid cases first; keep policy separate. | **Adopt** |
| Two tagged length rules instead of a match | It adds proof work for the same wire contract without saving allocations | Run: 82 vs 68 lines. Reopen when another independent format actually shares the rule and total proof lines fall without a runtime regression. | **Reject** |
| Check recorded driver events against a small Rust model | It needs internal sequence numbers as the oracle or passes early success | Run: six turns, two wrong receipts distinguished. Add reset and failed flush schedules after agreeing on commit semantics. | **Adopt** |
| One input language for simulation, fuzzing and bounded checks | It cannot replay a failure or needs to stub out the callback under test | Read: use one existing seed runner and one fuzz target; require a dropped wake to fail before adding another engine. | **Try next** |
| Move the proof boundary to a new language or verifier | It adds another implementation or trusted translation without retiring a production gap | Read: a second toolchain and a refinement bridge. Reconsider for one isolated kernel only with a checked connection and a claim we cannot establish here. | **Reject** |

## Run: what does a combinator buy?

[Prototype](../perf/tests/verification.rs), macOS arm64, stable 1.101.0, Verus 0.2026.12.27.fb52791. Both use the real [size and gather](../crates/ritsu-http-proto/src/h2/frame_bytes.rs), not the full codec.
Scope: canonical nine-byte connection headers, raw flags, zero stream word, PING length 8 or GOAWAY length 8–16,384. The decoder reads all 24 length bits.
This is a subset, **not** a rule to reject reserved bits on the wire: [RFC 9113 §4.1](https://www.rfc-editor.org/rfc/rfc9113#section-4.1) requires receivers to ignore the reserved bit. Normalize before claiming a reverse round trip there.

- **Proof:** for every legal value, parse after encode returns it. For arbitrary input and any cut, two gathers equal one in bytes, consumption and unconsumed suffix, even when short.
  On completion both decodes agree, rejection included; accepted length is bounded and encoding recovers exactly the first nine bytes. No payload, negotiated limits, error classification or HPACK proof.
- **How:** `laws` uses [closure contracts](https://github.com/verus-lang/verus/blob/fb5279106582f89d3b3124a4650f55c31780443c/source/docs/guide/src/exec_closures.md), not a trait in the runtime.
  `direct` passes a function item. `choice` composes two tag/range predicates and proves the laws for any such pair with an accepted witness.
  `dual_spec` derives `fits` from the Rust check; `instance` independently proves equivalence to `legal`. Generating both the policy and implementation from the same rule would miss a wrong tag.

| Run | Proof lines incl. common | Module-only verified | Test cases | Allocations / reallocations |
| --- | ---: | ---: | ---: | ---: |
| Direct match | 56 + 12 | 2 | 39,424 | 1 / 0 |
| Tagged choice | 56 + 26 | 5 | 39,424 | 1 / 0 |

Count nonblank, noncomment lines of verification attributes and `verus!` blocks including delimiters, excluding imports, feature flag and unchanged production module.
Whole root: 18 verified, 0 errors. Module counts are not solver time. Direct keeps both cases visible; the rule table is compact but needs a closure contract and a separate equivalence check.
The single-thread test counts one reused scratch vector per arm with `stats_alloc`, not one allocation per header. Seven lengths × 256 tags × two stream words × 11 cuts including a suffix; flags fixed at 255.

```sh
f=perf/tests/verification.rs
"$VERUS" --crate-type lib "$f"
cargo +stable test --manifest-path perf/Cargo.toml --locked --test verification -- --nocapture --test-threads=1
cargo +stable test --locked -p ritsu-http --lib receipt_trace -- --nocapture
# CI only, uncached, same runner; compare median module verifier time, not builds.
for m in direct choice choice direct direct choice; do
  "$VERUS" --crate-type lib --verify-module "$m" --time-expanded "$f"
done
```

Verifier time remains unmeasured pending CI. The full root must pass first; module runs omit shared work. No speed ranking.

## Run: would an early receipt be visible?

The [trace test](../crates/ritsu-http/src/h2/acceptance.rs) runs [Driver::turn](../crates/ritsu-http/src/h2/driver.rs), the actual driver currently compiled only for tests, after the handler hands off its endpoint and joins.
One 204 reply, no competing frames. Record cumulative socket writes, last successful flush offset and the result of polling `respond` after each turn. Check final bytes against a fixed HEADERS frame.
The spec advances by at most the offered write quota, commits that prefix only when flush is enabled and expects success exactly at full commitment. It never reads `selected` or `flushed`.

| Turn | 1 | 2 | 3 | 4 | 5 | 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Written | 0 | 3 | 3 | 10 | 10 | 10 |
| Flushed | 0 | 3 | 3 | 3 | 3 | 10 |
| Response | pending | pending | pending | pending | pending | success |

Changing only turn 2 or 4 to success fails comparison despite identical bytes. This checks an observed schedule and today's flush contract, not peer receipt, wake delivery or all interleavings.
The [seeded schedules](../crates/ritsu-http/src/h2/schedules.rs) vary stalls and inspect final frames; add this intermediate check there with per-stream identities, not a log in release builds.

## Where the methods differ

- **Read:** [Vest's pair](https://github.com/secure-foundations/vest/blob/ed481bb379a65135a14a2637b2c04d43d66bfa4b/vest_lib/src/combinators/tuple/proof.rs) uses component round trips and no lookahead to separate adjacent fields.
  **Claim:** [Vest](https://www.andrew.cmu.edu/user/bparno/papers/vest.pdf) derives both directions; [EverParse](https://www.microsoft.com/en-us/research/publication/everparse/) generates verified zero-copy formats via LowParse and F*.
  Take the suffix theorem, not a generator. Neither theorem alone accounts for a cancelled incremental read or a table shared between streams. The trial is our combinator, not a benchmark of either library.
- **Read:** [Verus linear permissions](https://www.andrew.cmu.edu/user/bparno/papers/verus-ghost.pdf) and [systems case studies](https://www.andrew.cmu.edu/user/bparno/papers/verus-sys.pdf) put ownership in erased state.
  [PoWER](https://www.usenix.org/system/files/osdi25-leblanc.pdf) authorizes legal crash-state changes with permissions; [Atmosphere](https://github.com/mars-research/atmosphere/blob/c7cece4b091363d9cb8d7b4e473b7d0daf111620/kernel/verified/kernel/spec.rs) joins allocator, mappings and process invariants.
  Use a single-use receipt right plus a cross-layer invariant, not a proof of two counters in isolation. [Anvil](https://www.usenix.org/system/files/osdi24-sun-xudong.pdf) separates progress assumptions; [IronRSL](https://www.andrew.cmu.edu/user/bparno/papers/ironfleet.pdf) refines protocol steps in **Dafny**, not Verus.
- **Read:** [Iris](https://iris-project.org/) offers concurrent separation logic; [DeepSpec's network server](https://www.cis.upenn.edu/~stevez/papers/KLL+19.pdf) connects C via VST and tests an observable model with QuickChick.
  The example is a swap server, not a verified HTTP stack. [Interaction Trees](https://arxiv.org/abs/1906.00046) describe events and continuations and discuss web-server testing. Take observable events, not C or a second OS model.
  [Aeneas](https://arxiv.org/abs/2206.07185) translates a Rust subset to functions; [Creusot](https://creusot.rs/) reasons about final borrow values. Neither eliminates the need to model transport effects.
  [Project Everest](https://project-everest.github.io/) reports an incomplete miTLS-F* handshake proof. Keep rustls trusted; prove adapter byte accounting, not the provider.
- **Read:** [etcd Raft](https://github.com/etcd-io/raft/blob/2acdff9d79e3242acdf7ed1e9a556e1f7f5024e8/tla/README.md) constrains TLC with unsampled step logs. **Claim:** [CCF experience](https://arxiv.org/abs/2404.16075) shows partial observations can constrain the search.
  [PostgreSQL promotion model](https://github.com/mkindahl/tla-postgres/blob/1312ef765f7524b1e949ba37add621b842b928dc/StorageDivergence/README.md) (read) explains a model counterexample, not evidence of implementation replay.
  For known order, compare directly. For overlapping calls use [our checker](checking.md) before adding TLC; name pauses like PostgreSQL [permutations](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/test/isolation/README) and [injection points](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/test/modules/injection_points/injection_points.c).
- **Read:** [s2n-quic](https://github.com/aws/s2n-quic/blob/999fd481e540702b5be9037cdff215523d2fffb2/quic/s2n-quic-core/src/varint/tests.rs) pairs Bolero properties with Kani unwind bounds and a differential table test.
  Its [simulated network](https://github.com/aws/s2n-quic/blob/999fd481e540702b5be9037cdff215523d2fffb2/quic/s2n-quic-platform/src/io/testing/model.rs) controls delay separately. Share the property, not an assumption that every simulation is proved.
  [Chromium](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/testing/libfuzzer/README.md) favors typed FuzzTest inputs; [Centipede](https://github.com/google/fuzztest/blob/df1706f0b04b81466688409b0701a4ee3b55fe1e/centipede/README.md) tracks features and [ASan](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/docs/asan.md) checks memory. None specifies a legal receipt.
- **Claim:** [FoundationDB §4](https://www.foundationdb.org/files/fdb-paper.pdf) controls nondeterminism in one process; [TigerBeetle](https://docs.tigerbeetle.com/concepts/safety/) runs real cluster code under simulation; [Antithesis](https://antithesis.com/blog/deterministic_hypervisor/) virtualizes time and devices.
  Use existing virtual time and [celld's expected failures](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/docs/testing.md) (read), not another simulator. Save the seed, turn sequence and first disagreement.

## Cases to add from peers (read, not run)

Versions from [the lock](../Cargo.lock) and [performance lock](../perf/Cargo.lock). These are gaps in the trials above, not reports of bugs in Ritsu.

- [h2 0.4.21](https://docs.rs/crate/h2/0.4.21/source/src/codec/framed_read.rs) remembers the partial block and checks stream identity. Its changelog records a name split at CONTINUATION (#589) and a flush after shutdown.
  Test a repeated name across that boundary and a close during stalled flush. tokio-util 0.7.20 `length_delimited` checks adjustment before reserve; httparse 1.10.1 `partial_permutations` suggests varying incomplete prefixes, not just complete messages.
- [hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/src/proto/h2/mod.rs) keeps a body chunk while waiting for capacity and polls reset. http-body 1.1.0 end-of-stream says nothing about output commit.
  The [tokio-tungstenite sink](https://github.com/snapview/tokio-tungstenite/blob/76e10f08c488eb0032f136c7c56a437cd30164c2/src/lib.rs#L358) can accept and queue on WouldBlock; rustls 0.23.49 `complete_io` tracks blocked writes and reads separately. Test queued, written and flushed separately; don't import a weaker success point.
- [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/io/scheduled_io.rs) clears readiness only for the observed tick; mio 1.2.6 allows spurious events. Combine `io_async_fd`'s shutdown/clear race with migration.
  smol 2.0.2 reexports async-io 2.7.0 (two ticks, removable waiter) over polling 3.12.0 (coalesced notify); async-task 4.8.0 tracks scheduled vs running. async-executor 1.14.1's unbounded push before notify is simpler but gives no bounded admission argument.
- async-channel 2.5.0 retries after listening. [event-listener 5.4.2](https://docs.rs/crate/event-listener/5.4.2/source/tests/loom.rs) tests dropping a notified listener; its changelog records lost notifications (#139). Force that cut between selection and mailbox close, not just slot arithmetic.

## Apply to the [proof roadmap](proof-roadmap.md)

1. **Output first.** Agree on write vs flush with the driver, budget and mailbox owners. Prove reserve → select → accepted prefix → commit → one receipt or failure, releasing each charge once. Include reset between final write and flush, cancellation and close. Stop proving changing receipt semantics by premise.
2. **Framing.** Bind `laws` to actual header normalization. Keep HTTP/1.1 ambiguity and clean reuse, WebSocket roles, HPACK table synchronization, continuation and stream credit as separate policy invariants. Compare common valid bytes, suffix and errors against independent peers; resolve differences by RFC and explicit stricter limits, not majority vote.
3. **Service.** Carry rights across pool returns, channel grants, blocking jobs, child reaping and file quiescence. Relate wake epochs to migration, readiness and timer generations, then derive service under [explicit fairness](temporal.md). Stop adding isolated witnesses for retiring schedulers. HTTP/3 stays experimental.
4. **Acceptance.** Require a production body, composition proof and a rejected wrong transition per row. Keep tests for OS effects, callback stalls and unwind under the [existing trust boundary](tcb.md). No trace, fuzz run or bounded check substitutes for that proof.
