# HTTP/2: batch the bytes, not the completion of unrelated replies

**Try next (proposal):** keep a scoped child per stream and one wire owner. Append already-ready
small replies to the same bounded output buffer, but record where **each** terminal frame ends.
**Reject** one shared receipt across streams: in the [replay](#output-replay-run), a successful
short flush could cover nine whole replies without releasing any of them. Sharing the write
cut 100 TCP writes to 10 in a burst, but saved nothing with only one stream ready at a time.
This is a reason to count ready streams in the server, not a speed claim or a change to `finish`.

**Reported** for the [native pilot](https://github.com/mkusaka/ritsu/actions/runs/52579609012) at `9456fa1d`: about 58–74k small plain
replies/s and 13–17 µs CPU/reply on one connection with 100 streams, versus roughly 116–152k
and 4–6 µs for hyper on Ritsu. The hyper clients hit the exclusion; these are not valid paired
ratios. [Empty receives](http2-cpu.md) measured a different path, not the cost of this driver.

## Five choices and what would rule them out

Proposals, not changes to defaults. Require the same simple request API, bounded retention and
correct cancellation first, then p99 and blocked-worker help, then CPU and goodput. No credit for features alone.

| Drop if… | Design and decision |
| --- | --- |
| A peer can retain uncharged buffers, or a slow task holds a connection lock | **Shared stream state — reject** replacing the owner. Revisit if profiles implicate mailbox handoff and a charged, callback-free critical section wins under contention. |
| Reset refunds a running handler, or a write blocks input | **Serve loop with scheduled frames — adopt** as the control. Keep independent children and a single selector; reconsider if bounded service still loses the mixed-load gate. |
| One handler can stop a sibling's deadline | **Poll handlers inside the connection — reject.** Avoiding task dispatch cannot make a blocked poll stealable. Reconsider only for bounded internal work, not arbitrary futures. |
| A short flush delays a covered reply, resets leak charges, or burst writes don't at least halve | **Gather ready output — try next** with individual offsets. One buffer, no wait to fill, same round robin. Drop if sparse output adds wakes, polls or allocations. |
| Continuous high priority can starve one writable sibling | **Peer-ranked write queues — reject.** Revisit with a service bound and a measured workload needing priorities. No tree for now. |

## Output replay (run)

`cargo +stable test --locked --manifest-path perf/Cargo.toml --test h2_output -- --nocapture --test-threads=1`

[Independent Rust prototype](../perf/tests/h2_output.rs), stable 1.101.0, macOS arm64, one test process.
100 simulated open odd IDs, 64 bytes marked with the stream index, static 200, empty final DATA,
positive credit, no TLS. One owner takes ≤32 frames, never splits a ready triple to fill the turn,
and flushes each turn. A wave supplies 100, two or one ready at once. Counts **per reply**:

| Schedule | Receipt wakes | Child polls | Owner turns (100 / 2 / 1) | TCP writes (100 / 2 / 1) | Allocations |
| --- | ---: | ---: | --- | --- | ---: |
| Wait after each frame | 3 | 4 | 0.12 / 1.50 / 3 | 3 / 3 / 3 | 6.01 |
| Terminal wait, write each reply | 1 | 2 | 0.10 / 0.50 / 1 | 1 / 1 / 1 | 6.01 |
| Terminal wait, write each turn | 1 | 2 | 0.10 / 0.50 / 1 | **0.10 / 0.50 / 1** | 6.01 |

`Notify` wakes a counting waker; children are manually polled. The owner is already scheduled:
no dispatch, join or owner wakes measured. `stats_alloc` counted 601 allocations, zero reallocations
in each run, including boxed futures, their vector, payloads and waiters; excludes prebuilt mailboxes,
socket, buffer and validation. Each arm copies 64 B into a box and 64 B into the wire buffer and
locks payload slots six times (source count). TCP `write` calls include retries, not a syscall trace.
All 9,200 bytes checked by stream; both terminal schedules also match byte for byte. No timing.

**Run:** replay the first ten replies into a slice stopping after each of 0…920 bytes, then flush.
The per-stream rule counts ends ≤ flushed bytes; the shared rule releases ten only at 920.
At 92 bytes one is due; at 828 nine are due. **828 of 921 cuts** delay at least one under the
shared rule. This is exhaustive for that buffer, not a frequency estimate or a TLS proof.
Reconsider the rejection only if partial progress can never be successfully flushed.

**Read, not run here:** `9456fa1d` waits per command. `exp/h2-accepted-writes` at `86147cc6`
queues two nonterminal commands plus a terminal slot and can append DATA within one reply.
Its `hundred_ready_replies` also polls actual endpoints after handoff. Unlike this fixed schedule,
space notifications can wake a terminal waiter. Do not infer task switches or server allocations
from either replay. The two-decode input limit is not a two-launch limit: launches wait for the
last buffered reset. Trace the ready-width distribution and count mailbox scans separately.
The follow-up driver experiment reports 109 → 10 transport writes, 198 → 100 child wakes,
298 → 200 polls and 7,249 → 1,300 mailbox locks for the cohort (61 turns in both).
These are reported counters, not this test's TCP calls. If that batching lands, test its
short-flush boundary rather than implementing another gatherer.

## How the five designs work (read, not benchmarked)

For 100 simultaneous small replies, count only operations identifiable at the output boundary.
For **every** outside path, actual wakes, locks outside the selector, copies below the transport
and syscalls/reply are unknown: the latter is total kernel calls / 100, not frames / 100.
A callback isn't a thread wake. Reports of past bugs below are **claims by the linked sources**,
not findings against the pinned versions. No separate incident inferred for wrappers or clients.

1. **Shared state.** [hyper](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h2/server.rs#L266) dispatches a future per stream.
   [h2](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/src/proto/streams/streams.rs#L1201) takes stream-store and send-buffer locks for each head and DATA submission: ≥4 acquisitions for head + one DATA, excluding capacity checks.
   [Ready streams](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/src/proto/streams/prioritize.rs#L126) queue once and take the connection waker; requeue for more, don't reclaim cancelled in-flight DATA as new work.
   [Framing](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/src/codec/framed_write.rs#L69) copies 64 B into the buffer; chain at 256 B vectored or 1,024 otherwise. Hyper's 400 KiB threshold isn't a hard connection cap; [blind sends](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/src/share.rs#L327) can buffer without bound.
   [Pingora](https://github.com/cloudflare/pingora/blob/cdf55a0f6e9daa73f4814e11e0ca88ea8069b77d/pingora-core/src/protocols/http/v2/mod.rs#L28) splits owned bytes on capacity, bypasses zero-length waits and uses h2's writer; its [accept loop](https://github.com/cloudflare/pingora/blob/cdf55a0f6e9daa73f4814e11e0ca88ea8069b77d/pingora-core/src/protocols/http/v2/server.rs#L367) budgets malformed streams.
   [workerd](https://github.com/cloudflare/workerd/blob/432f5e92f0a057d2868a68558ea3238f8a93c84b/src/workerd/server/server/listen/mod.rs#L568) hands sockets to kj-hyper; that alone doesn't establish H2 negotiation. [KJ HTTP](https://github.com/capnproto/capnproto/blob/98457486a862a5c3c5220566995370a2468ebc5f/c%2B%2B/src/kj/compat/http.c%2B%2B#L2871) serializes a message body behind queued headers, forbids concurrent writes and poisons cancellation; no 100-stream scheduler or RST there.
   Closed streams unlink unless awaiting reset expiry; [h2's fixes](https://github.com/hyperium/h2/blob/ea0a5d529280a74f133f9b2ab7ca689f2e378820/CHANGELOG.md) include returning padded credit on reset and waking blocked capacity waiters.
   **Claim:** [h2 queued empty DATA](https://rustsec.org/advisories/RUSTSEC-2026-0258.html) without a byte cost. Bound items too.
2. **Serve loop.** [net/http](https://github.com/golang/go/blob/ee21fd91dd7bcba7447da95211a5410139bcf537/src/net/http/internal/http2/server.go#L1267) and [x/net](https://github.com/golang/net/blob/75aa760ea88cde3a7255aa9e4c0f4b7bb8b5ea2e/http2/server.go#L1012) send handler writes over a channel with completion, not a shared scheduler lock.
   One writer: small frames copy into buffered output; a potentially blocking write can run separately. Flush when drained. Cap queued controls at 10,000; close removes scheduled work, handler completion frees capacity.
   [Urgency](https://github.com/golang/net/blob/75aa760ea88cde3a7255aa9e4c0f4b7bb8b5ea2e/http2/writesched_priority_rfc9218.go#L171) rotates incremental streams, favors finishing nonincremental ones; [round robin](https://github.com/golang/net/blob/75aa760ea88cde3a7255aa9e4c0f4b7bb8b5ea2e/http2/writesched_roundrobin.go#L101) when client priorities are disabled.
   **Claims:** [Rapid Reset](https://pkg.go.dev/vuln/GO-2023-2102) outlived stream limits; [window churn](https://pkg.go.dev/vuln/GO-2026-6611) multiplied work across active streams.
3. **Callbacks.** [nghttp2](https://github.com/nghttp2/nghttp2/blob/4d0725b62fd4c1b9d950340a5e469a8ffb44a671/lib/nghttp2_session.c#L2364) selects urgent/regular work before urgency-scheduled DATA. Windows defer providers, ACKs have a cap; send callbacks can avoid a payload copy. Close invokes the stream callback and detaches work.
   [nginx](https://github.com/nginx/nginx/blob/32aaa20e847484cc55f29815f20fb580c6c629a3/src/http/v2/ngx_http_v2_filter_module.c#L1063) links buffer slices under chunk/window and frame-pool limits. Cleanup unlinks unsent frames and restores credit; [urgency](https://github.com/nginx/nginx/blob/32aaa20e847484cc55f29815f20fb580c6c629a3/src/http/v2/ngx_http_v2.h) orders waiters. One [send chain](https://github.com/nginx/nginx/blob/32aaa20e847484cc55f29815f20fb580c6c629a3/src/http/v2/ngx_http_v2.c#L507) can span streams.
   Neither selection loop needs a per-reply task wake or mutex on one event thread. **Claims:** [post-error input](https://github.com/nghttp2/nghttp2/security/advisories/GHSA-6933-cjhr-5qg6) and [tiny window grants and priority churn](https://nginx.org/en/security_advisories.html) caused availability failures.
4. **Gathering.** [H2O](https://github.com/h2o/h2o/blob/52a347613224200d184b8272815bc5fa8cdd5878/lib/http2/connection.c#L1508) gathers [weighted](https://github.com/h2o/h2o/blob/52a347613224200d184b8272815bc5fa8cdd5878/lib/http2/scheduler.c#L48) output into one socket buffer, resumes producers on completion, counts pending plus in-flight bytes against a soft read stop and charges resets. No per-stream writer lock or wake required.
   [Envoy](https://github.com/envoyproxy/envoy/blob/66f759bb083321b51631ba013822462a462fb602/source/common/http/http2/codec_impl.cc#L1999) moves pending slices into dispatcher-owned output, uses watermark callbacks, delegates ordering to the adapter, defers deletion on close and [counts outstanding frames separately](https://github.com/envoyproxy/envoy/blob/66f759bb083321b51631ba013822462a462fb602/source/common/http/http2/protocol_constraints.cc#L26).
   **Claims:** [stalled decoded heads](https://github.com/h2o/h2o/security/advisories/GHSA-qcrr-wrhc-pgq9) and [cookie expansion](https://github.com/envoyproxy/envoy/security/advisories/GHSA-22m2-hvr2-xqc8) escape output-only accounting. Borrow bounded batches, not the dedicated threads of [IX (authors' abstract)](https://www.usenix.org/conference/osdi14/technical-sessions/presentation/belay).
5. **Ready queues.** Chromium's client [session](https://github.com/chromium/chromium/blob/8fb95662f2591336ab2d36e2ac70812352506fac/net/spdy/spdy_session.cc#L2287) posts a pump, materializes one frame and retains its suffix. It caps selected control types; [priority queues](https://github.com/chromium/chromium/blob/8fb95662f2591336ab2d36e2ac70812352506fac/net/spdy/spdy_write_queue.cc#L109) detach pending writes before destructors reenter.
   [QUICHE oghttp2](https://github.com/google/quiche/blob/d221d544b1f938b5b9c5f58becc1c78d878ed584/quiche/http2/adapter/oghttp2_session.cc#L859) instead registers equal priority 3, requeues writable IDs, bounds DATA by windows and frame size and hands header plus length to a visitor. Close unregisters. Neither requires a lock in the pump; buffer production determines copies.
   **Claim:** [Envoy's oghttp2 trailer crash](https://github.com/envoyproxy/envoy/security/advisories/GHSA-jjmm-fw8p-crpw) concerns upstream lifetime, not proof of a Chromium bug.

**Runtime cross-check (read):** take [Tokio's cooperative yield](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/task/coop/mod.rs#L82) and [smol's bounded run loop](https://github.com/smol-rs/async-executor/blob/a75cad623bd5c6c80ab19a5befb3d9b93a79bfcd/src/lib.rs#L752) as reasons to count work, not just writes. Neither preempts a handler.
[Tokio's reentrant waker-drop test](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/tests/sync_notify.rs#L184) suggests dropping a replaced receipt waker that calls back into the stream; release guards first.
Keep contiguous output for this trial: [tokio-util](https://github.com/tokio-rs/tokio/blob/5ec9e6b8d5a7111fe9cd35a637bd8b4e4eb1e483/tokio-util/src/util/poll_buf.rs#L122) needs vectored support to gather slices, and rustls buffers plaintext separately.

## Next experiment and proof boundary (proposal)

- Budget one private driver/codec patch and one test/proof patch. Reuse the existing page; store at most 32 terminal ends with stream keys and sequence, no second payload copy for gathering. Charge storage before admission. Never append after a partial write.
- Debit both windows exactly once at selection. Finish committed suffixes or close. Advance the covered prefix only on successful local flush; never report a pending or failed flush. Reset drops unselected work and invalidates that waiter, not siblings. No new API or earlier public success.
- Keep [frame splits, HPACK and scalar stream proofs](http2-design.md#evidence-before-enabling); none proves batch construction, byte-to-receipt mapping or one release per charge. Prove monotone frontiers and key matching; reject a one-byte-early receipt. [Loom](../crates/ritsu-check/tests/h2_mailbox.rs) covers one slot, not the queue or notification.
- Keep all [D1–D14](http2-design.md#driver-acceptance-tests) contracts. Reuse D1–3, D8, D10–11, D13 unchanged. Extend D4–7 for full controls, short writes, reset between ends and fatal suffix; D9 counts frames not writes; D12 and D14 need early reset ordering and both grants beside stalled output. Repeat over TCP/TLS.
- Add a pending producer beside a sibling needing the last byte of credit ([hyper #4003 in source](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h2/mod.rs#L193)) and [NO_ERROR before upload end](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/tests/server.rs#L38). Don't grant on speculation or translate truncation into EOF.
- Keep step 7 after core replacement. In CI on the native harness run `python3 perf/h2.py --native` (seven rounds, plain/TLS), then the [mixed-load gate](http2-design.md#is-it-worth-maintaining). Require no safety failure, help within about 1 ms, ≤3% p99/CPU/goodput regression and the design's ≥10% win or unique bound at parity. Excluded clients are inconclusive.
