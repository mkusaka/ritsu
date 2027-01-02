# Where the compiler can refuse heap use

`ritsu-http-proto` now builds on a target without `std` or an `alloc` import.
Its default API is unchanged. The check covers the production bodies of
borrowed readers and wire rules, not the entire HTTP stack and not every
path of a codec with owned buffers. The WebSocket, TLS adapter and prototype
core inventories below are source audits, not compiler guarantees.

## Build boundary

| Build | Available |
| --- | --- |
| Default (`std`, implies `alloc`) | Existing HTTP/1 API, including the wall-clock and thread-local Date helpers. `unstable-h2` and `unstable-h3` keep their existing opt-in APIs. |
| `alloc`, no default features | Same owned wire objects, parsers and encoders except `encode_dated_response`, `http_date` and `write_date`. No `std` import. |
| No default features | `BodyLength`, `Framing`, `Limits`, `ParseError`, `Version`, `Status`, `is_token`, `valid_host`, `split_absolute` and `target_path`, plus checked private wire rules. With `unstable-h3`, also the HTTP/2 and HTTP/3 core rows below. |

The control was the existing always-`std` crate. Accept the change only if
Rust 1.95 compiles the bare-metal build with warnings denied, a planted
`vec!` in a covered production function is rejected, and default calls and
proof bodies still work. No instruction or timing gain is predicted from
feature selection. Rust's [1.95 prelude rules](https://doc.rust-lang.org/1.95.0/reference/names/preludes.html#the-no_std-attribute)
remove the implicit `std` prelude under `#![no_std]`; importing `alloc` only
when requested takes away the other ordinary route to heap types. A new crate
would duplicate the proof and packaging boundaries without buying a stronger
check for these bodies. Mark private helpers that lose their only caller as
unused just in the core-only build, rather than cfg-gating them out of it.
A host build script sets `ritsu_http_core_only` only when Cargo disables
`alloc`. Standalone proof roots include the same default bodies without a
Cargo build script; no executable item depends on `verus_only`.

```sh
rustup target add --toolchain 1.95.0 thumbv7em-none-eabi
RUSTFLAGS='-D warnings' cargo +1.95.0 check --locked --lib -p ritsu-http-proto \
  --target thumbv7em-none-eabi --no-default-features --features unstable-h3
```

The Checks workflow runs this one Cargo command in the existing Rust 1.95
job. `--lib` excludes dev dependencies, which would enable the default
features through the crate's self dev-dependency. On macOS ARM64 the command
returned 0, 101 with `let _ = vec![bytes.len()];` at the start of
`packed::is_token` (macro not in scope), then 0 after restoring the source.
The `alloc,unstable-h3` bare-metal build and the default host build also
returned 0. `cargo check` type-checks; it does not link or run the target.
A deliberate `extern crate alloc` or FFI call is not the regression this
check detects; review such changes separately. Nor does it put a heap limit
on callers that opt in to `alloc`.

## HTTP protocol inventory

Paths are under `crates/ritsu-http-proto/src`. **Core** means checked by the
command above, **split** means the borrowed part is checked, **alloc** means
excluded, and **test** means excluded even if the file has no heap use.
“Hot” is the recurring request, frame or stream path, not a measurement.
A vector passed by a caller can grow; a borrowed slice or a stack scratch
array is not an allocation. `fmt`, `str`, `mem`, `net::Ipv6Addr` and
`error::Error` are `core`, even where formerly spelled `std::`. Proof-only
logic is not runtime code.

| Module(s) | Coverage | Heap and non-core `std` sites; when |
| --- | --- | --- |
| `lib` | Core | Feature and export wiring only; `std` for Date/test/Kani and `alloc` for owned codecs. |
| `body` | Alloc | Hot chunk-line/trailer scratch can grow; box on entering chunked mode, not for fixed/close-delimited bodies. Body bytes are borrowed. Also an inline unit module. |
| `collect` | Alloc | Hot appends and installs packed field records in caller `Vec`; validation itself borrows. |
| `compact` | Alloc | Hot/caller-driven in-place field compaction on existing `Vec`, not a separate allocation; caller predicates are outside this claim. |
| `date` | Std | Hot lookup of thread-local cached `String`, growth on a thread's first stamp; system wall clock. `http_date` returns a new `String`. Unit tests also build strings/vectors and read the clock. |
| `declared` | Core | Hot borrowed Content-Length and Transfer-Encoding scanning. |
| `encode` | Alloc | Hot output uses caller `Vec`, plus optional clock and TLS cache through `date`; interim/chunk/trailer writers also use the vector. |
| `extensions` | Core | Hot borrowed chunk-extension grammar; no heap. |
| `field_line` | Split | Hot colon/limit rules are core; field writer appends to caller `Vec`. |
| `framing` | Split | Hot grammar, numeric and body-window steps are core; line accumulation and chunk/length serialization use `Vec`. Number serialization already uses 20 bytes of stack scratch. |
| `headers` | Alloc | Hot packed header growth/copy and H2 conversion. Explicit redaction marks use owned strings/boxed storage, and debug can allocate for lossy UTF-8. Reads borrow. Unit test formats a debug string. |
| `incoming` | Alloc | Hot packed `Vec`/reservation, boxed redaction marks (empty by default); moves and resets reuse or transfer storage. |
| `message` | Split | Small status/version and URI slicing are core. Hot request target is a `String`; extension methods use `Box<str>`. Query redaction formats/copies on Debug, not parsing. |
| `outgoing` | Split | Hot field-policy checks are core; writer appends to caller `Vec`, optionally invokes Date callback. |
| `packed` | Core | Hot prefix/entry/size operations on slices and stack words. Inline tests use arrays. |
| `parse` | Split | Core host and status/version grammar, limits and enum errors. Owned head parsers copy the target and use `Head` storage; test checks reservation. |
| `plain` | Alloc | Hot scan appends to caller `Vec`; tests build vectors. |
| `scan` | Alloc | Hot retained start line `Vec` and packed fields; appending incomplete input may grow them. |
| `selection` | Alloc | Hot packed `Vec`, user-supplied redaction names stored as `Box<[String]>`; reads borrow. |
| `kani_chunk_digit` | Test | Numeric assertion, no heap. |
| `kani_chunk_magnitude`, `kani_head`, `kani_http` | Test | Vec-backed round-trip, split and magnitude fixtures. |
| `h2/mod` | Core | Module wiring. |
| `h2/frame` | Split | Hot header/payload rules and borrowed views are core; codec buffers input/output in vectors. Inline tests exercise the codec. |
| `h2/frame_bytes` | Split | Hot lengths, offsets, header and padding rules are core; `gather` and incremental collection grow caller/codec `Vec`. |
| `h2/settings` | Core | Hot borrowed SETTINGS entries and scalar update; not every frame. |
| `h2/frame_properties`, `h2/frame_tests`, `h2/kani_frame` | Test | Vectors for packets, traces and split/encoder controls. |
| `h2/hpack/bits`, `h2/hpack/huffman`, `h2/hpack/tables` | Core | Hot Huffman expansion into a caller slice, tree and static tables; tree consistency test uses the static code list. |
| `h2/hpack/codes` | Test | Static codewords for unit/Kani tests; no heap. |
| `h2/hpack/bounds` | Alloc | Hot owned fields, byte/span arenas, dynamic entries and spare arenas; numeric accounting itself is scalar. |
| `h2/hpack/decode` | Alloc | Hot arena and dynamic-table operations, indirectly allocating on growth, rotating/swapping storage. |
| `h2/hpack/encode` | Alloc | Hot returned `Vec` and literal/prefix output appends. |
| `h2/hpack/mod` | Split | Core error and Huffman helpers; hot public encode/decode produce owned vectors and copy fields. |
| `h2/hpack/kani_hpack`, `h2/hpack/tests` | Test | Vec/codeword fixtures; unit tests also read files and format paths. |
| `h2/streams/limits`, `h2/streams/rules` | Core | Hot pace, progress, close and window arithmetic; inline limits tests need no heap. |
| `h2/streams/fields` | Alloc | Hot lazy `Box` of the HPACK decoder and projection to owned headers. |
| `h2/streams/input` | Alloc | Hot frame dispatch through the owned machine; no direct heap type in this file. |
| `h2/streams/machine`, `h2/streams/mod` | Alloc / split | Hot stream/order/idle vectors, field block scratch and lazy boxed decoder; limit/rule modules remain compiled. |
| `h2/streams/field_tests`, `h2/streams/tests` | Test | Owned fields, traces, body buffers, debug strings and stderr reporting. |
| `h3/mod` | Core | Module wiring and scalar error classification. |
| `h3/fields/check` | Alloc | Hot validation borrows slices of owned `Field` vectors, no direct allocation. |
| `h3/fields/join` | Alloc | Hot receiver delegates decoding to an owned `Vec<Field>` result; frame/stream cursor itself is scalar. |
| `h3/fields/length` | Alloc | Hot borrowed decimal validation, no direct heap; only owned field-section callers today. |
| `h3/fields/mod` | Alloc | Hot owned projection, cookie coalescing and header lifetimes; response serialization returns `Vec`. |
| `h3/fields/tests` | Test | Copies fields to owned vectors. |
| `h3/frame`, `h3/varint` | Split | Hot borrowed frame/varint decode, core validation; encode creates or appends to `Vec`. |
| `h3/settings`, `h3/streams` | Core | Stack ID list during SETTINGS; hot scalar stream transitions and borrowed frame parsing. |
| `h3/kani_frame_limit` | Test | Wire type and length control, no heap. |
| `h3/qpack/decode`, `h3/qpack/encode` | Alloc | Hot owned field/text and output vectors. |
| `h3/qpack/line` | Alloc | Hot literal/Huffman and static field projection to owned bytes; scratch for bounded expansion precedes the copy. |
| `h3/qpack/number` | Alloc | Hot prefix read is scalar but depends on HPACK bounds; emit appends to caller `Vec`. |
| `h3/qpack/mod` | Split | Hot owned field-section API; instruction state/errors and static table remain compiled. |
| `h3/qpack/stream`, `h3/qpack/table`, `h3/qpack/types` | Core | Hot instruction-byte validation; static pairs and enum errors. |
| `h3/qpack/exercise`, `h3/qpack/kani_qpack`, `h3/qpack/tests` | Test | Corpus/owned-codec exercise, Vec fixtures, and file I/O/owned text in unit tests. |

## Sans-I/O code that remains in std crates

These lists separate direct sites from a call into an owned or I/O adapter.
An opaque callback, destructor or waker can allocate even when a helper's
own statements do not. Native I/O modules are named to locate the boundary,
not audited for allocator use inside the OS or dependencies.

| `ritsu-ws/src` | Heap and non-core `std` sites; when |
| --- | --- |
| `frame/rules` | Hot bounds, header and mask/key rules, close codes and error enums: no heap or non-core `std`. |
| `frame`, `frame/mask` | Hot decoder owns `String`/`Vec` for messages and control data; close parsing copies a reason. Encoder and masked bulk copy extend caller `Vec`, can grow it. Header/state decisions and in-place mask use no heap. Mask unit tests allocate fixtures. |
| `frame/kani_frame` | Proof fixtures allocate a wire vector; no production site. |
| `utf8`, `message` | Hot incremental validator keeps pending bytes inline and pushes into caller `String`. Owned message variants carry `String`/`Vec`; close construction can own a reason and `to_bytes` allocates. UTF-8 tests use `String`. |
| `head`, `handshake` | Per upgrade, delegates to owned HTTP head parsing; borrowed lookup/validation is core, but handshake lists, options, accept key, response and debug redaction use `Vec`/`String`, optional origin hook `Box`. `io::Error` on the failure boundary. |
| `chunk`, `outgoing` | Hot reused `Vec` and `VecDeque` for output/control; appends may grow. A close builds a short temporary payload vector. |
| `port_steps`, `public_error` | No allocation in the move/signal decisions or enum; signals are callbacks, and contained handshake/I/O errors may own data. |
| `shutdown`, `waits` | Hot checks use scalars, `Poll` and `Duration`, plus non-core `Instant` and `io::Error` at outcome/time boundaries. No explicit growing storage. |
| `session` | Mixed: hot `Vec` input/key storage and `VecDeque` inbox, `Arc` timer retry setup and clock/transport operations. Size/progress decisions need only core. Inline tests allocate wire fixtures and use scripted I/O. |
| `connection`, `split`, `http`, `error`, `lib` | Adapter boundary: connection setup boxes timed upgrades and owns handshake bytes/protocol; split uses `Arc`/`Mutex`, `Instant` and transport; HTTP adapter formats rejections and boxes upgraded streams. Error wraps `io::Error`; root wiring only. |

| `ritsu-tls/src` | Heap and non-core `std` sites; when |
| --- | --- |
| `stream/meter` | Hot record-length accounting uses byte slices and counters. Inline test uses `Vec`; no production allocation. |
| `stream/window`, `stream/steps`, `stream/turn`, `stream/fanout` | Hot generic poll/offer/wake decisions use core `Future`, `Poll`, moves and counters. Callbacks and wake implementations are outside that statement. |
| `stream/fault`, `stream/session_steps`, `stream/send_slot` | Hot generic fault, session and slot decisions need no direct heap or non-core `std`; error conversion, locks, listener cloning and packet processing are adapter calls. |
| `stream/output`, `stream/transfer_slot` | Hot caller `Vec` for output appends and for moving an outstanding batch, not a new per-step allocation by the transfer enum itself. Writer callbacks may allocate. |
| `stream/loan`, `stream/wakers` | Hot lock and wake adapter uses `Mutex`, `Arc`/`Wake`, waker callbacks; attaching initial shared state is distinct from cloning a handle or waking it. |
| `stream/poll`, `stream`, `wire` | I/O boundary: transport errors, locks, shared `Arc`, boxed in-flight write future and owned/reused input and output buffers; metadata `Vec`/`String` at setup or access. Panic isolation uses `std`. Test probes allocate Arc-backed wakers. |
| `config`, `handshake`, `http`, `transport`, `lib` | Setup or adapter: config Arc/owned config data, error-to-String conversion, debug ALPN strings, handshake/HTTP boxes and formatting, generic transport split Arc/Mutex and `io` operations. Root wiring only. |

| `ritsu-core-proto/src` | Heap and non-core `std` sites; when |
| --- | --- |
| `state`, `task/rights`, `task/word`, `task/cell`, `publication`, `metrics/word` | Hot rights/word/slot/publication decisions: atomics, markers, pointer and memory operations, no direct heap or non-core `std`; generic value drops and platform/model atomics are outside the decision. |
| `mark_steps`, `seat`, `sleep`, `token`, `park_token`, `room/stock_word`, `runtime/arming`, `source/key` | Hot bit/epoch/credit/phase/key decisions, no direct heap. They depend on their parent's types (including modelable atomics), not an independent crate. |
| `task`, `task/requests`, `local`, `group`, `group/ordered`, `supervise` | Hot task storage owns Arc/Weak and sometimes Box, deferred deliverers collect a VecDeque or Vec, ordered results own a Vec; local jobs own Box and use thread locals. Wake invokes opaque work. `supervise` uses `Instant` and timer calls, no explicit heap. Panic isolation/task error conversion use non-core `std`. |
| `task/kani_pin` | Proof only; uses pointers and a fixed buffer, not production heap. |
| `runtime`, `runtime/queue`, `place`, `duty`, `marks` | Hot scheduling on owned/reused vectors, deques, worker slices and Arc/Rc; stable queue can grow, work transfer may collect a new Vec. Atomics/scalar decisions alone are core. Worker arena construction, diagnostics Strings and thread/time/lock machinery outside those decisions. |
| `runtime/lookout`, `runtime/inspect`, `metrics`, `probe` | Lookout has per-worker vector storage, `Instant` and scheduler wait/lock boundaries. Inspection, counters and probes optionally allocate String, maps, worker rows and Arc-wrapped state; diagnostics/test-clock paths, not default per-message costs. |
| `readiness`, `waiters`, `source/polling` | Hot bits/epochs and polling decisions, plus waiter storage (`VecDeque`, boxed directional lines, caller wake `Vec`) and retained `Arc` readiness. Registry and lock/wake boundaries. Inline waiter tests allocate reference traces. |
| `room`, `room/line`, `scope`, `scope/places` | Hot admission/wait queues and transfer batches (`BTreeMap`, `BTreeSet`, `Vec`, Arc/Weak, Mutex, clock), with cold diagnostic collection. `scope/places` itself just moves values and handles `Poll`. |
| `slab`, `closing`, `closing_steps`, `term`, `term/steps`, `runtime/retirement` | Slot reuse and visit walking, plus a growing slab Vec; shutdown/scope scan and waiter batches use Vec/BTreeMap, shared ownership uses Arc; native join/thread, channel and wall time on shutdown. `closing_steps` scans and detaches owned storage, but phase decisions are scalar. |
| `time`, `time/range`, `timers`, `timers/deadline`, `timers/detach`, `timers/queue` | Hot deadline and arm/update logic: `Instant`, alloc-free range/deadline arithmetic, but clock backend/lock, Box stores, BTreeMap entries and caller wake Vec for registration/expiry. Test-clock tests use executor callbacks. |
| `park`, `sys/alarm`, `sys/alarm/arm` | Hot native wait uses Mutex/Condvar; alarm decision uses `Instant` and a supplied kernel callback, no explicit heap. |
| `base`, `driver`, `executor`, `io`, `net`, `source`, `split`, `sys`, `sys/epoll`, `sys/kqueue`, `sys/plain`, `udp`, `unix`, `lib` | Host boundary: system clocks, threads, descriptors, poll/park/locks. Driver/source retain readiness in Arc, slabs/maps and reusable event/wake vectors; executor has once-init Arc/Weak and error strings; split can allocate shared ownership and append caller buffers. `lib` and `base` include or re-export real runtime adapters. |
| `driver_tests`, `removal_tests`, `room/model`, `runtime/model_tests`, `runtime/retry_tests`, `source/attempt_tests`, `sys/thread_tests`, `sys/model` | Test/model paths; vectors/maps, simulated or real synchronization, callbacks and test I/O. Not default runtime sites. |

Moving those applications' core leaves into new crates would entail new
interfaces around clocks, ownership, callbacks and proof roots. There is
no need to change those interfaces to check the independent HTTP leaf code.

## Link refusal trial

[no-panic 0.1.38](https://docs.rs/no-panic/0.1.38/no_panic/) leaves an
undefined symbol on a function's unwind edge and asks optimization to
remove it. Allocation does not have a corresponding scope-exit edge;
the Rust global allocator is process-wide and cannot unwind. The trial put
an undefined symbol in the allocator behind a scope flag and asked the
optimized link to discriminate. Acceptance required the heap-free control
to link, an allocation in a named cut to fail the link, and no instrumentation
in a normal release library. No code from the trial is wired into Cargo or CI.

The [fixture](../perf/no-alloc-link-trial.rs) exercises the WebSocket frame
encoder and the undated HTTP/1 head writer with reserved output, a ready
bounded channel receive, wake dispatch, and the first poll that arms a
`Timer`. Setup is outside the checked intervals. Copy it to a disposable
integration test in the checkout, without overwriting an existing file:

```sh
(
  testfile=crates/ritsu-ws/tests/no_alloc_link_trial.rs
  test ! -e "$testfile" || exit 1
  cp perf/no-alloc-link-trial.rs "$testfile"
  trap 'rm "$testfile"' EXIT
  cargo +stable test --release --locked -p ritsu-ws --test no_alloc_link_trial
  RITSU_LINK_REFUSE=1 RITSU_LINK_EMPTY=1 \
    cargo +stable test --release --locked -p ritsu-ws --test no_alloc_link_trial
  RITSU_LINK_REFUSE=1 \
    cargo +stable test --release --locked -p ritsu-ws --test no_alloc_link_trial
)
```

On stable 1.101.0, macOS ARM64, the baseline passed the one test (0);
both refusal links failed with the undefined `ritsu_link_trial_allocation`
(101), including the control with only `black_box(42)` inside the scope.
The linker retained the diagnostic in `__rust_alloc`, `__rust_realloc`
and `__rust_alloc_zeroed` even for that control. Changing the flag at runtime
cannot remove a relocation; a full-program ban also rejects ordinary std/test
setup. `nm` found no diagnostic or fixture symbols in the regular release
`libritsu_ws` archive and no diagnostic in the unarmed test binary. The
archived release library was the unmodified target built alongside the test,
not an instrumented feature build.

Looking only for a direct allocator symbol in the named function has the
opposite error. The optimized `wake` body ends in `br x2`, even when it
calls the allocating `Wake` implementation from the fixture through the
waker's vtable. Outlined vector growth, drop, lock internals and slow paths
also hide calls from a local scan. Inlining, LTO and known capacities can
remove an edge for one fixture or expose it in another; static link refusal
would also reject real fallback allocation when the fixture never takes it.
No result certifies any of the five paths allocation-free. The memory-assert
branch was at the common base `aa667bd4` when this started. Its subsequent
[scoped heap assertion trial](https://github.com/mkusaka/ritsu/blob/8cfbf7d7753a79e152c786be49065625f25f1615c24c723a0d3cff384f93c668/docs/memory-assertions.md)
contains no linker implementation to take over. The runtime meter remains
separate.

## Candidates not changed

The close output path builds a temporary payload of at most 125 bytes in
`ritsu-ws::outgoing::Frames::load`; the public `CloseFrame::to_bytes` must
still return a vector, but the internal caller could use bounded scratch.
Handshake response/debug formatting and the first Date stamp also build
short-lived owned text. No instruction or stack-frame comparison established
that those changes meet both limits, so none ships here. The timer tree,
stream tables, packed heads and decoded field blocks hold variable-sized
state or return ownership; moving them to a fixed buffer is not a local
replacement. For a future close trial compare empty, status-only and
123-byte reasons, both masked and unmasked, with reused output; require
non-increasing executed instructions and account for worst-case stack before
adopting. This lane does not change upload buffers, server/H2 storage or finish
gates; their sites are in the inventory above.
