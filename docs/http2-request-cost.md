# Native HTTP/2 request cost

The five cuts lower late serial instruction counts by 3.6–7.9% relative to
native control; Hyper/h2 still has lower counts in all six cases. At 100
streams the native early and late slopes disagree even on the direction of
the combined change. Use the paired free screen before making an adoption
or latency decision.

## Criteria before counting

Compare cleartext native HTTP/2 with Hyper 1.13.1 / h2 0.4.21 over the
same one-worker Ritsu runtime and TCP sockets. A separate peer uses a
warmed TCP_NODELAY connection. The reference sets the native initial receive
windows (65,535 per stream and 1 MiB per connection); default native abuse,
assembly, header, queue and timing bounds remain in force. The peer checks
200, END_STREAM and exact response bytes; the handlers check the complete
upload. GET has one ordinary field (in addition to the pseudo-fields), or
30 distinct fields with equal-length values. Also count a 1 KiB response,
a 16 KiB upload, a GET/1 depth-32 train, and a 100-stream GET/1 burst on one
connection. A train or burst submits all requests before awaiting replies.

On Linux ARM64 in Docker, use ordinary release code with fixed ELF addresses
and unwind tables. Count only the server process's user-space instructions
with Callgrind. Compare 128/256/512 verified requests (400/800/1,600 for the
100-stream case); flag >5% disagreement between the early and late slopes.
Rank exclusive emitted functions; inlined work belongs to its emitted body,
and shared copy and allocator functions do not identify their callers.
Instructions exclude kernel work, time, and cache and branch costs. A drop in
a local function can identify redundant work without settling the total.

Look for repeated work on ordinary fields, assembly copies for unsplit
HEADERS, and repeated stream-accounting work. Do not weaken abuse, rapid-reset,
CONTINUATION, HPACK or window limits, change handler/reply retirement, or
infer a speedup from instruction counts. A cut that moves work must charge
both old and new paths. The unchanged peer and corpus tests, affected proofs
and the paired screen are separate evidence.

For adoption, use the same validity and paired thresholds as the HTTP/1
screen: three free Linux hosts per architecture, rotated arms, a matched
control, a byte-identical duplicate, actual main and Hyper on Ritsu. No
verdict with missing/invalid cells, client saturation or duplicate drift
(3% CPU/throughput or 5% p99). Require no control-relative regression of
that magnitude on any host, and a benefit of that magnitude in the same
cell on both architectures. Main and Hyper provide context, not substitutes
for the matched control. Report CPU/request, throughput and p99 in both
windowed and paced loads.

## Baseline: server-only instruction slopes

The matched control is `2848c42b`, with Rust 1.101.0, Linux ARM64 in
Docker and Valgrind 3.24.0. The fixture's own upload byte comparisons are
included server-side. The peer, TCP kernel work and TLS are not. `*` marks
greater than 5% drift between early and late Ir/request slopes.

| Case | Native early → late | Hyper/h2 early → late | Native minus reference, late |
| --- | ---: | ---: | ---: |
| GET, one field | 41,124 → 41,170 | 29,378 → 29,235 | +11,935 (+41%) |
| GET, 30 fields | 103,628 → 103,298 | 49,653 → 49,491 | +53,807 (+109%) |
| GET, 1 KiB reply | 43,916 → 43,836 | 33,924 → 34,161 | +9,675 (+28%) |
| POST, 16 KiB | 53,992 → 56,066 | 43,189 → 43,265 | +12,801 (+30%) |
| One field, train of 32 | 41,170 → 40,062 | 22,958 → 23,116 | +16,946 (+73%) |
| One field, burst of 100 | 63,250 → 58,625* | 22,989 → 22,962 | +35,664 (+155%)* |

The 30-field profile points to representation and allocation for decoded
fields; it does not isolate the cost of each HPACK bound. The 100-stream run makes repeated
window/stream searches and driver row rotation visible; that native total
is unstable. A 100-stream burst is one connection with 100 submissions per
batch, not a guarantee of 100 simultaneously live handler tasks.

### Where the instructions go

Selected exclusive emitted functions, late Ir/request. Same-name emitted
variants are added and shortened below; the full map keeps the variants.
The functions chosen here expose each guarantee, not a subtotal for the
whole program.

| Native function / Hyper-h2 function | GET 1 N/H | GET 30 N/H | Reply 1 KiB N/H | POST 16 KiB N/H | Train 32 N/H | Burst 100 N/H |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HPACK `bounds::append` / `Header::clone` | 721/165 | 4,576/2,891 | 723/165 | 867/165 | 715/165 | 702/165 |
| HPACK `decode::string` / `HeaderBlock::load` | 575/724 | 648/3,624 | 793/724 | 1,069/827 | 575/724 | 799/724 |
| `streams::fields::decode` / `HeaderMap::try_append2` | 828/151 | 5,909/4,960 | 877/151 | 1,002/298 | 820/151 | 848/151 |
| `Headers::append_bytes` (second native storage pass) | 258/— | 7,173/— | 258/— | 366/— | 258/— | 258/— |
| `Streams::grant_coalesced` + `credit::grant` (native) | 358/— | 362/— | 467/— | 387/— | 2,973/— | 13,043/— |
| `Counts::transition_after` (h2 stream store) | —/540 | —/540 | —/733 | —/619 | —/498 | —/494 |
| Ritsu `Signal::transition` (both arms) | 1,007/567 | 1,009/560 | 1,011/615 | 1,055/573 | 468/203 | 460/189 |
| libc `memcpy` | 1,229/486 | 3,092/486 | 1,220/573 | 1,298/1,552 | 1,236/486 | 1,227/484 |
| libc `memmove` | 86/0 | 84/0 | 81/0 | 2,141/0 | 1,299/0 | 3,250/0 |
| libc `memset` (`__memset_zva64`) | 531/1,160 | 531/1,128 | 531/1,224 | 531/2,695 | 531/405 | 531/300 |
| libc `malloc` + `_int_malloc` | 3,124/440 | 18,231/581 | 3,024/496 | 3,904/911 | 3,671/951 | 4,282/1,122 |
| libc `free` (not its callees) | 3,258/848 | 9,375/831 | 3,100/936 | 3,647/1,087 | 3,144/737 | 3,120/714 |

At 30 fields the largest native bodies are `free`, `_int_malloc`,
`Headers::append_bytes`, `fields::decode`, `malloc` and `bounds::append`.
The reference instead ranks `HeaderMap::try_append2`, `HeaderBlock::load`,
`Header::clone`, `BytesMut::advance_unchecked` and `BytesMut::split_to` among
its largest bodies. In the burst, native `grant_coalesced` alone goes from
166 at depth one to 11,547; `Driver::select` is about 1,790 and `VecDeque`
`wrap_copy` and `rotate_left` are about 1,948 and 1,740. This is not evidence
that 11,547 instructions are needed for arithmetic on actual WINDOW_UPDATEs:
release eligibility includes keyed lookups even when no frame is emitted.
The 16 KiB byte comparison is fixture work (`bcmp` 5,417/5,179), not window
accounting. Shared libc symbols do not identify the calling path or measure
copies, allocations or wake *counts* by themselves.

### What the functions pay for

The reference is [h2 0.4.21](https://docs.rs/crate/h2/0.4.21/source/) through
[Hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/). The same Ritsu
worker implementation does not make their tasks, I/O adapters or policies
identical. These are source comparisons, not claims about security of either
implementation.

| Work | Native cost and guarantee | Hyper/h2 equivalent or difference |
| --- | --- | --- |
| Frame and CONTINUATION | `Codec::receive`, `Streams::field_block`, `append` and `receive` enforce the frame and continuation lock, cumulative 64 KiB compressed cap, 16 CONTINUATION limit and partial-block deadline before decoding. Even refused or closed IDs advance HPACK in wire order. | `codec::framed_read::FrameDecoder` uses length-delimited read buffers, partial header state and a bounded continuation count derived from configured frame/list sizes. `HeaderBlock::load` decodes incrementally into the frame's fields. |
| HPACK and fields | `Decoder::fields`, `decode::string`, `bounds::{lookup,append,insert}` check representation, Huffman, table and list limits (4 KiB dynamic table, 64 KiB decoded head, 8 KiB per field payload, 100 fields). Owned `Field` bytes are then validated and copied to packed `Headers`; pseudo-fields and Cookie have separate rules. `mail::block` and `hpack::encode` emit status/length/Date with static indices or literals, not a response dynamic table. | `hpack::decoder::{Decoder::decode,take}`, `Header::clone` and `HeaderBlock::load` share `Bytes` when possible and construct typed names, values and a `HeaderMap`. Hyper sets a 16 KiB decoded list cap by default; h2 bounds its HPACK decoder table too and uses dynamic indexing for eligible output fields. |
| Stream identity and abuse | `Streams::{receive,head,active,find}` use ordered stream IDs, separate reset/local/ping/priority/tiny credit and a bounded live table; `Driver::{input,launch}` also reserve bounded mail/storage and keep the driver row until its own lifecycle permits removal. | `Streams::recv_headers`, `store::{Store,Ptr}`, `Counts::transition_after` and `OpaqueStreamRef::drop` use an indexed store, queues and refcounts. h2 tracks resets awaiting accept (default 20), limits locally reset entries/errors and checks concurrency; this is not the native shared-bucket or memory-budget policy. |
| Windows and output | `Streams::{consume,grant_coalesced,writable,commit}` and `credit::grant` conserve connection and stream credit, including padding refunds, force/coalescing and negative SETTINGS deltas; the driver selects before committing and then owns the exact short-write suffix. Its fair rotation scans `VecDeque` rows and limits bytes and operations per turn. | `recv::{recv_data,release_capacity}`, `flow_control` and `Prioritize::{buffer_pending,reclaim_frame}` own receive/release and send admission, track the written DATA frame and coalesce grants. Hyper releases receive credit while polling `Incoming`, and uses a different send queue and response-end arrangement. |
| Polls, wakes and receipts | `Driver::step`, `Mail`, and `Signal::transition` include handler spawn, body/space notifications, a covering flush receipt, and driver rechecks with timer/cleanup rules. Atomics, locks and clock reads are visible in shared bodies. | Hyper and h2 also spawn/poll through Ritsu here, using `Compat`, h2 stream/task notifications, `HyperExecutor` and the public body flow. They do not expose the native handler receipt contract or use that mailbox. Runtime instructions are not wire guarantees. |
| Copies and memory | Header materialization/packing and response preparation allocate and copy; input pages can transfer directly but a partial read can be compacted, and route rotation can move rows. The bounded allocator charges before retaining pages/commands. | `BytesMut::split_to` and `Bytes::shared_clone` trade copies for refcounts. `FramedRead`, Hyper's I/O adapter and `HeaderMap` still have buffer initialization, allocator and copy work. Neither exclusive libc rows nor a fixture's byte compare prove who copied a given span. |

## Cut 1: decode complete HEADERS in place

An END_HEADERS on the opening HEADERS frame now assembles zero bytes instead
of copying the full compressed fragment into the connection's block buffer.
The decoder borrows exactly the codec's content slice. Fragmented heads still
copy each piece and decode the same concatenation, with the same 16
CONTINUATION and 65,536-byte limits. A complete block still performs the
stream ID, priority, stale-stream and admission checks in the same order.
The stream proof checks which bytes reach the decoder boundary; the HPACK
proof, not the stream proof's decoder model, checks the decoder itself.

## Cut 2: omit HTTP/1 wire bytes for an empty field list

The old response adapter constructed and discarded one HTTP/1 head and,
for a whole response without trailers, one HTTP/1 chunk terminator. An
empty field list cannot name a forbidden header and these calls supplied
no connection field. Skip the temporary head for that case, and return the
identical empty HPACK block for empty trailers (two throwaway serializations
to zero for an empty whole response, one to zero for a streaming head).
Nonempty lists still use the very same checked HTTP/1 path, and HPACK still
encodes all actual response fields, including the managed status, length and
Date. No mailbox, charge, finish or flush transition changes.

## Cut 3: stop at the only static entry for an ordinary field

RFC 7541 Appendix A repeats some pseudo-field names but no ordinary name.
After the first ordinary name match, the encoder emits the same indexed
field or literal with the same static name index. A nonempty `content-length`
therefore examines 28 entries instead of 61; `date` examines 33 instead of
61. Pseudo-fields keep searching for the exact value, as before. The
round-trip proof must still establish the original bound and representation
postconditions, including the never-index marker; a table test checks the
uniqueness assumption and representative wire encodings.

## Cut 4: validate stored HTTP/2 field values once

`fields::decode` and the packed header writer used the same text rule, so
ordinary values were scanned twice. Pseudo-fields and Cookie crumbs still
use the explicit HTTP/2 check because they bypass normal field insertion.
Other values pass through the unchanged checked insert (including trailers).
Uppercase names, leading and trailing whitespace, managed field restrictions,
content-length checking, sensitivity and refusal/HPACK order are unchanged.
The field test checks acceptance or stream rejection for every body octet
inside an ordinary value and a Cookie crumb.

## Cut 5: start the generated length and Date search at their static entries

For these two names only, start at RFC indices 28 and 33 instead of index
1. After cut 3, both take one table probe instead of 28 and 33. The encoder
still compares the actual table name and value and checks sensitivity; the
same representation proof checks the emitted index or literal. The wire
assertions for indexed Date and literal (including never-indexed) length
would fail if the offsets were wrong. Other headers start where they did
before.

## Counts after each cut

Late server Ir per verified reply (`*` marks an early/late difference over
5%). The four serial cells improve end to end between control and cut 5.
The individual cuts need not move whole-server counts in the same direction.

| Case | Control | 1: borrow | 2: no throwaway wire | 3: stop static scan | 4: one text check | 5: static starts | 5 vs control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GET 1 | 41,170 | 40,795 | 38,751 | 38,616 | 39,603 | 37,908 | −7.9% |
| GET 30 | 103,298 | 103,052 | 102,000 | 102,455 | 98,128 | 97,140 | −6.0% |
| Reply 1 KiB | 43,836 | 44,313 | 43,522 | 43,716 | 42,104 | 42,269 | −3.6% |
| POST 16 KiB | 56,066 | 55,620 | 54,733 | 52,226* | 53,239 | 52,236 | −6.8% |
| Train 32 | 40,062 | 39,979 | 38,343 | 39,062 | 37,057 | 37,355 | −6.8% |
| Burst 100 | 58,625* | 59,331* | 60,933 | 60,940* | 58,705* | 62,333* | +6.3%* |

| Cut | Local evidence before → after, late Ir/request | How to read it |
| --- | --- | --- |
| 1 (`d58e33d9`) | `Streams::receive` summed bodies **226 → 203** in the serial GETs; libc `memcpy` **1,229 → 1,214** on GET 1. | The pointer/bytes test identifies the removed assembly copy; the aggregate libc delta is not a caller-attributed byte count. |
| 2 (`f0d0e9b2`) | `encode_response` + `encode_last_chunk` **166 → 0** for whole replies, **95 → 0** for the streaming reply. GET 1 total **40,795 → 38,751**. | This also removes their temporary buffers and callees; the two emitted bodies alone do not explain all of the total. |
| 3 (`3d9cd4e4`) | HPACK encoder bodies **1,417 → 1,518** and libc `bcmp` **255 → 195** on GET 1. | Fewer probes do not alone imply fewer instructions; outlining moved work and the named bodies plus `bcmp` did not save Ir on their own. The early exit is also what ends the indexed-start search in cut 5. |
| 4 (`339adcf3`) | `fields::decode` **5,909 → 2,464** on GET 30 and **828 → 718** on GET 1. `Headers::append_bytes` stays **7,173** and **258**, respectively. | The packed writer still validates exactly what it did before; the second scan is absent, not moved to the callee. |
| 5 (`a5d18578`) | HPACK encoder bodies **1,518 → 565** on both GETs, and **1,501 → 548** for the 1 KiB reply. | These are summed exclusive encoder bodies, not a total including allocators or copies. `bcmp` also falls **195 → 184** on GET 1. |

The early burst slope falls from **63,250 to 56,463** but the late slope
rises **58,625 to 62,333**. `grant_coalesced` varies from **11,547 to
17,212** late instructions. The cuts do not change that function or the
window rules; the split between eligible rows and poll/selection turns may
move with interleaving. Do not interpret the burst delta as a demonstrated
regression or win; inspect the paired screen and count selection attempts.

## Reproduce and decide

In a Linux ARM64 Docker guest with `valgrind`, Python 3.11+ and official
Rust 1.101.0, build the same fixture at each revision in a separate source
snapshot. The fixture and lockfile were unchanged across the measured arms.
Builds use release code and no allocator instrumentation:

```sh
RUSTFLAGS='-C relocation-model=static -C force-unwind-tables=yes' \
  cargo +1.101.0 build --release --locked --manifest-path perf/receive/Cargo.toml \
  --bin h2bench --target-dir target/h2cost
python3 -B perf/h2_count.py target/h2cost/release/h2bench --arm native > native.csv
# At the matched control, use the same binary with the other server mode:
python3 -B perf/h2_count.py target/h2cost/release/h2bench --arm ritsu > hyper-on-ritsu.csv
```

Each CSV has `TOTAL` and every observed function, with signed slopes.
The runner checks that exclusive bodies sum to the raw trace total for every
input count. Inlined bodies move between symbols, and Linux scheduling,
allocation placement and poll boundaries vary even under Callgrind.

Use the [dispatchable screen](../.github/workflows/http2-cost.yml), with
separate full commit IDs for matched `present` (before the cuts) and `main`.
It reuses `perf/http1_screen.py`; the HTTP/2 mode replaces only the fixture
and cases. Each of six host jobs builds the same fixture for the candidate,
control and main, verifies both separate peers, then rotates native present,
candidate, Hyper/h2 on Ritsu, main and the byte-identical duplicate control
for ten rounds per cell. It reports server process CPU/request, verified
throughput and the worse of the two peer p99s. The paced cell offers 1,000
requests per second per peer (100 at once per 100 ms for the burst); the
windowed cell starts each next batch as replies complete. The first pass
is a wire-only smoke and takes no timings. The timing and adoption verdict
are deliberately left to Actions.

The first follow-up is to count credit eligibility attempts and selected
updates per row at equal burst depth. Do not infer the win from a serial
benchmark, replace the stream table without a proof, or change handler and
reply retirement to make the benchmark cheaper.
