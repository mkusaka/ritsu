# Keep socket readiness; use completions where the bytes have an owner

**Proposal:** keep epoll/kqueue and bounded file workers as the portable base. Keep the optional file ring.
Do not make the task core depend on a ring. A pending socket read can disappear; a successful receive cannot be undone.
The next Linux experiment should own a whole HTTP connection, not intercept `TcpStream::read`.

## What would rule each path out

These are proposals, not changes to defaults. First require isolation, cancellation, bounded memory and the same simple API.
Then protect p99 and blocked-worker help, then compare total CPU and throughput. Count features last.

| Path | Drop it if | Reason and verdict |
| --- | --- | --- |
| Readiness + bounded file threads (control) | Matched cold workloads repeatedly miss their service limit despite isolated file capacity, or a safe replacement passes the gates below | No kernel access to a pending caller slice; the [reactor can help](driver.md#watchdog) with events. Portable, though files pay a handoff. **Adopt** |
| Owned positional file ring alongside readiness | Any replay or early reuse, or no cold-device gain over the pool at equal depth | A separate owner can overlap independent misses without tying up a task worker. Keep optional, compare depth 1 and 32 on real storage. **Try next** |
| Multishot receive + ordinary send, connection owned by HTTP | A slow consumer can exhaust another's buffers, help waits for the issuer, or fewer calls don't buy CPU at equal tails | One standing receive per connection; bounded loans could feed a parser directly. **Try next** |
| Transparent prefetch on today's sockets | A cancelled read changes what a returned descriptor sees | It does in the control below. Even a perfect queue inside the runtime cannot repair the descriptor. Revisit only without raw handoff or aliases. **Reject** |
| Per-core completion engine with dedicated polling | It needs privileged setup or reserved cores, or a stalled submitter prevents help | All are deployment or progress constraints here. Reconsider for a dedicated appliance with independent progress and an equal total CPU budget. **Reject** |

## The cancellation test decides more than the syscall count

**Run**, stable 1.101.0, macOS arm64, [test](../crates/ritsu/tests/cases/io_path.rs): poll a real Ritsu read to Pending, send `AB` and FIN,
drop the future and [return the socket](../crates/ritsu/src/io/net.rs). The caller buffer stayed untouched. The descriptor yielded `AB`.
In the negative control a duplicate descriptor first read `A` into a private slot, modeling a completion before repoll. Only `B` remained.
This is not a bug in Ritsu or a Linux run. **Inference:** even retaining `A` for a later async read doesn't restore `peek` through an alias.
Waiting for cancellation to finish cannot put it back either. A non-consuming poll preserves the contract but still needs a receive.

**Run:** two waves per arm, one distinct 32-byte GET per established loopback connection per wave, one 40-byte reply.
The portable control uses ordinary reads in both arms. Direct and staged each made one read and one write per reply.
Direct copied no payload within user space. Staging into a borrowed destination added one copy, even for one request.

| Ready | Extra copies / bytes per wave, run | epoll calls/reply, inferred | mixed calls/reply, inferred |
| ---: | ---: | ---: | ---: |
| 1 | 1 / 32 | 3 | 2 |
| 16 | 16 / 512 | 2.0625 | 1.0625 |
| 256 | 256 / 8192 | 2.00390625 | 1.00390625 |

**Inference, not Linux results:** for N replies and one wait per wave, `(2N+1)/N` versus `(N+1)/N`.
Replace 1 by each actual wait count; already visible completions need no enter. No waiting to fill a batch.
Count server data calls and waits at call sites, not instructions or all process syscalls. Exclude clients, setup (including N epoll adds
or one submit for N receives), EOF and teardown. Both still transfer payload into and out of the kernel; a provided ring is not zero copy.
The extra copy is for this borrowed API, not inherent in completions. A parser borrowing the slot could avoid it at the cost of holding credit.
This is a ready-set comparison, not the whole runtime: an immediate [read](readiness-loop.md) needs no epoll wait;
a miss pays for subscription and retry. A blocked task must not delay the owner returning other connections' slots.

**Prepared, not run here:** Linux 6.0+, strict [uring suite](../scripts/check.sh). Same sockets, edge-triggered epoll first,
then two shots per receive from one ring of 1,024 fresh 64-byte slots. Count actual waits, no SQ polling or recycling.
Fail on short/split data, duplicate IDs, wrong bytes, missing `MORE`, timeout or unsupported setup; require final EOF per socket before release.
This deliberately tests one complete request per read, not general TCP framing. Kernel ABI, CQ visibility and terminal events are trusted.

```sh
# macOS copy and cancellation controls (raise the descriptor limit above 520 if needed)
cargo +stable test --locked -p ritsu --test sockets -- io_path:: --include-ignored --nocapture
# Linux CI, counts only
RITSU_REQUIRE_URING=1 cargo +stable test --locked -p ritsu --features uring --test uring -- io_path:: --nocapture
```

## Where completions win

**Claimed by the authors, not reproduced.** [Jasny et al., Figs. 1, 17–18](https://arxiv.org/pdf/2512.04859): swapping APIs gave
1.06× over libaio in a database buffer manager and 1.10× over epoll in a network shuffle. Redesign plus tuning gave **2.05× and 2.31×**.
Their receive CPU crossover favored multishot for small messages, zero-copy above about 1 KiB and even single-shot over multishot
above about 13 KiB. Not HTTP latency. On a cold 32 GiB PostgreSQL direct scan, fixed buffers added 4–6%; with IOPOLL and SQPOLL,
11–15% over upstream ring throughput. Charge polling cores. [pganalyze's PostgreSQL 18 beta scan](https://pganalyze.com/blog/postgres-18-async-io)
took 15.071 s synchronous, 10.052 s with workers and 5.723 s on the ring (1.76× vs workers). Not a warm-cache guarantee:
[our cached comparisons](decisions/0025-io-uring.md) changed order. [Refill](uring.md#second-refill-comparison) is already in the driver.
CI timing control: `RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin depth`
measures cached waves, not disk or socket speed. A cold comparison needs a device, controlled cache state and equal outstanding bytes.

**Read: deployment is a correctness constraint.** [Google's 2023 kCTF report](https://security.googleblog.com/2023/06/learnings-from-kctf-vrps-42-linux.html)
attributed 60% of the preceding year's submissions to io_uring, not 60% of kernel bugs. [Docker's default seccomp profile](https://docs.docker.com/engine/security/seccomp/)
blocks ring calls. [Oracle Linux 9.6 RHCK](https://docs.oracle.com/cd/F61088_01/relnotes9.6/OL9-RELNOTES9-6.pdf) defaults to
[`io_uring_disabled=2`](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/admin-guide/sysctl/kernel.rst#L497), not a universal Linux default.
Respect policy. Probe setup and actual required operations before traffic. Keep [Auto](../crates/ritsu/src/files.rs#L509) fallback at setup;
never switch after a possibly committed operation. A file probe does not establish multishot support. **Adopt**

## What transfers from other implementations

**Read** at the linked revisions or the versions in [Cargo.lock](../Cargo.lock) and [perf/Cargo.lock](../perf/Cargo.lock). Verdicts are inferences.

- [PostgreSQL 18](https://github.com/postgres/postgres/blob/3d6a828938a5fa0444275d3d2f67b64ec3199eb7/src/backend/storage/aio/README.md#L249) dispatches synchronous work to processes or submits in-process.
  Its [ring](https://github.com/postgres/postgres/blob/3d6a828938a5fa0444275d3d2f67b64ec3199eb7/src/backend/storage/aio/method_io_uring.c#L428) pushes buffered work async above four outstanding;
  [read streams](https://github.com/postgres/postgres/blob/3d6a828938a5fa0444275d3d2f67b64ec3199eb7/src/backend/storage/aio/read_stream.c#L911) double lookahead after waiting and decay on hits.
  [Bounce buffers](https://www.postgresql.org/message-id/attachment/174867/v2.13-0020-aio-Add-bounce-buffers.patch) were a patch for shared, stable snapshots, not assumed shipped in 18.
  Our owned vectors already stay stable. Test bounded lookahead on sequential misses only; stop if wasted reads hurt p99. **Try next**
- [celld storage](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/celld/storage.rs#L1305) distinguishes unfinished writes from lazy reads;
  its [log](https://github.com/denoland/celld/blob/8702f6d186c77698dbfb30cf29e3b1922a88f008/crates/celld/node_log.rs#L228) drains complete frames without waiting before group commit.
  [workerd](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/workerd/io/actor-sqlite.c++#L245) gates output on commit. Drain available work, but leave durability to the application unless the API promises it. **Adopt**
- Chromium's [IOBuffer](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/net/base/io_buffer.h#L34) outlives cancellation;
  [MessagePump](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/base/message_loop/message_pump_epoll.cc#L396) guards against removal during dispatch;
  [Mojo](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/mojo/core/ipcz_driver/data_pipe.cc#L413) excludes a second reader until checked consume.
  Use exclusive loans and revalidate generations before dispatch, not refcounts alone. Require withdrawal during a batch to pass. **Adopt**
- [KJ](https://github.com/capnproto/capnproto/blob/98457486a862a5c3c5220566995370a2468ebc5f/c++/src/kj/async-io-unix.c++#L676) retries short reads: a signal can leave bytes without another edge.
  [workerd's Tokio bridge](https://github.com/cloudflare/workerd/blob/d414dccaea47e4ce00b4e9019739efab0c1120f6/src/rust/cxx/kj-rs-io/stream.rs#L41) duplicates a descriptor so a disconnect watcher cannot clear a writer's readiness.
  [Cloudflare's UDP experiment](https://github.com/cloudflare/cloudflare-blog/blob/725a86fd134e86df621b86fc89b5eee7119908e7/2022-02-io_uring-worker-pool/src/bin/udp_read.rs#L73)
  [reports](https://blog.cloudflare.com/missing-manuals-io_uring-worker-pool/) forced async can enlist workers. No KJ ring backend verified. Test independent watchers before caching readiness. **Try next**
- [Tokio 1.55](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/io/scheduled_io.rs#L218) over mio edges can skip a syscall on cached empty;
  clears check a tick. Its changelog (#8331, #8435, #8593) and `io_async_fd`/`net_unix_pipe` tests warn about lost tick bits, shutdown and short packet reads.
  [smol's async-io](https://github.com/smol-rs/async-io/blob/df4a2bae35260709b7487afb1b304ba51960412a/src/reactor.rs#L625) compares two ticks and rearms polling interests; simpler waiting but more modifications.
  Ritsu already [reuses confirmed empty reads](http2-cpu.md). Test stale clears after 256 newer edges, clear during shutdown and short reads without another edge before replacing the retry. **Try next**
- smol's async-executor schedules an async-task runnable, not one task per event. [async-channel](https://github.com/smol-rs/async-channel/blob/35a63c456aaa1906015f5a825e7e35505a749afa/src/lib.rs#L234)
  uses event-listener to pass on a notification when a selected receiver drops. Coalesce wakes, never receipts: a peer needs the bytes, not just another poll. **Adopt**
- [hyper](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h1/io.rs#L231) grows its own read buffer; httparse can still return Partial.
  tokio-util tests split frames and EOF; http-body frames and h2 capacity release do not follow socket reads one-for-one. rustls may stop reading;
  [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite/blob/76e10f08c488eb0032f136c7c56a437cd30164c2/src/compat.rs#L27) routes wakes to both halves. Keep protocol credit separate from slot return. **Adopt**
- [Netty](https://github.com/netty/netty/blob/1031bcba7fef9b2c6649cea56cc9f92aa52fb4d0/transport-classes-io_uring/src/main/java/io/netty/channel/uring/AbstractIoUringStreamChannel.java#L579) distinguishes request `MORE` from buffer `BUF_MORE` and drains after half-close;
  [Compio](https://github.com/compio-rs/compio/blob/eac759b21ccc3d25693c419716c67ff0301247fc/compio-driver/src/sys/buffer_pool/iour.rs#L45) delays slot return and [Monoio](https://github.com/bytedance/monoio/blob/8675e9406ea7943c441d969e38c3f5fc198ef6d1/monoio/src/driver/uring/lifecycle.rs#L29) retains abandoned operations.
  Require separate terminal and loan rights even when the task dies. **Adopt**
- [TigerBeetle](https://github.com/tigerbeetle/tigerbeetle/blob/aea893f0298328321d57015d84717082358c2d2d/src/stdx/io/linux.zig#L130) counts queued vs submitted and avoids empty enters;
  [libxev](https://github.com/mitchellh/libxev/blob/451a2bc03644c2b70fb28a808313d12989bfa8e3/src/dynamic.zig#L96) can select an available backend up front. Keep selection out of the hot loop. **Adopt**
- [Seastar's asymmetric mode](https://github.com/scylladb/seastar/blob/e489bf133075798244926fb07391751b325c1d9c/doc/reactor_backend_asymmetric_uring.md) reserves worker CPUs;
  [Glommio](https://github.com/DataDog/glommio/blob/8434815962ce0bc161ace1967137213dc2334e4b/glommio/src/sys/uring.rs#L1221) separates latency, main and poll rings. Don't multiply queues without measured interference. **Reject**

## Linux options and cost of the next experiment

**Read** in [liburing manuals](https://github.com/axboe/liburing/tree/f81af56ac61c5466c7bbc5afed849420dda82ee9/man) and Linux. These are refinements, not prerequisites.

| Feature | Why or when to revisit | Proposal |
| --- | --- | --- |
| Incremental provided rings (6.12), receive bundles (6.10) | Reuse a suffix until `BUF_MORE` clears, or track several slots in ring order from the first ID and total length. Only if slot waste or CQ traffic dominates | **Reject** |
| [Zero-copy receive](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/networking/iou-zcrx.rst) | Needs NIC header split, steering and refill. Revisit for bulk transfers on suitable hardware, not 32 bytes | **Reject** |
| Registered waits, `DEFER_TASKRUN` | Reuse timeout/mask arguments; deferral requires a single issuer entering GETEVENTS regularly. Not on a worker that can stall; revisit on an independent owner if waits dominate | **Reject** |
| [EPOLL_WAIT via ring](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/io_uring/epoll.c#L77) | Combines waits but not receives. Needs a live event array and cancellation at teardown. Revisit only with two waits on the same owner | **Reject** |
| [NAPI busy polling](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/Documentation/networking/napi.rst#L264) | Spends CPU to avoid interrupt latency. Revisit with isolated NIC queues and an explicit CPU budget | **Reject** |

**Plan, not a proof:** no stage-2 dependency or public API change. First run the strict counts. Stop if mixed saves no calls at 16 and 256.
Then budget one private connection adapter, one bounded pool (64 KiB payload plus 16 KiB descriptors here, before alignment and SQ/CQ)
and a new ownership proof before considering integration. Unlike the test, it needs recycling, partial reads and a ceiling on outstanding bytes.
The [file proof](uring.md#active-window-and-recovery) spends a slot per receipt; here prove `(connection, generation)` survives many receipts,
each byte has one owner, and cleared slots return once after kernel and parser release. Test half-close with data, stale IDs, [overflow and ENOBUFS](https://github.com/axboe/liburing/blob/f81af56ac61c5466c7bbc5afed849420dda82ee9/test/recv-multishot.c#L273),
slow consumers, cancellation and missing terminal events. Quarantine uncertain loans; isolate per-client credit and retain independent driver service.
Only then compare on Linux CI: five alternating pairs on three hosts, serial and burst plain/TLS, including one blocked worker.
Require no p99 regression beyond 3%, help within 1 ms, then ≥5% less total CPU/reply and ≥97% throughput on each host.
Use medians of paired ratios; if identical builds differ by over 3% on the same metric, call it inconclusive. **Try next**
