# HTTP/1.1 allocation trials

Fixed Content-Type saves one allocation and 49 requested bytes on every
ordinary text reply and matches the local idle census. Adopt it after the
[hosted screen](trials/h1-content-type.md#round-4-2027-01-04) passed all 42
timing cells. Reuse of handler or head storage failed the idle budget; the
static-body API still needs serial and idle confirmation.

## Criteria fixed before measurement

Use the memory-assert merge as control and official stable 1.101.0. Keep one
connection and compare serial keep-alive (including a genuinely pending idle
read) against a ready train. Use one and ten fields, 1 KiB upload, 1 KiB reply
and the literal text/JSON constructors. Check complete wire replies. Compare
allocator calls, requested bytes and retained idle bytes separately from
server-only Callgrind slopes. An early/late slope drift over 5% makes an
instruction result inconclusive. Accept only an allocation saved on the
intended workload, no increase in instructions or idle live bytes, and no
regression by the existing paired HTTP/1.1 screen (CPU/request and p99, with
separate builds and host/peer validity controls). A sleep/wake or buffering
artifact is not an allocation saving. Keep the four interventions separate.

- **Handler slot:** try safe `Pin<Box<Option<F>>>` and `Pin::set`, clearing the
  slot under the existing panic boundary. Release the box as soon as waiting
  for a head would suspend. Predict one allocation saved per subsequent ready
  request, none across real idle waits. Check idle layout as well as live bytes.
- **Fixed fields:** use the same ordered packed records without a new owned
  entry for the two fixed content types; the first edit may materialize them.
  Predict one allocation saved, without changing case, order or replacement.
- **Head storage:** recycle only after the owned exchange returns; never
  delay a detached exchange or retain an unbounded peer-chosen capacity. As
  with the handler, actual idle release may consume all serial savings.
- **Static body:** compare equal 1 KiB replies with and without copying a
  literal to a `Vec`. Keep the contiguous/vectored write decision and HEAD
  handling, and require a source-compatible ordinary owned response path.

Rust's pinned `Option` can be replaced only by dropping it in place. It avoids
an allocator contract or `unsafe` lifetime argument. Hyper 1.13.1's HTTP/1
[dispatcher](https://docs.rs/crate/hyper/1.13.1/source/src/proto/h1/dispatch.rs)
keeps its service future inline, and the measured reference response uses
`Bytes::from_static`. Ritsu keeps arbitrary application futures out of the
idle frame and has a public `Vec` body, so neither design transfers directly.

## Local results and disposition

Control `f8ac0e85` is `9807ea79` plus the meter at `be698377`. The other two
lanes were inspected at `7c5ca89f` (upload reads) and `aaa11997` (listener);
this candidate changes neither their transport nor their listener/H2 paths.
The Mac is arm64. The Linux counts and profiles below used an ARM64 OrbStack
guest on that Mac (Valgrind, two server workers for profiles). These are one
physical host, not a substitute for the hosted screen.

| Independent intervention | Allocations / bytes | Ir per reply, early → late (control / trial) | Idle | Verdict |
| --- | --- | --- | --- | --- |
| Safe handler slot, drop storage on a pending head read | TCP serial text: 5.000 / 1,387 → 4.458 / 701, on the subset where the next read did not suspend; scripted ready train: 5.032 / 1,387 → 4.063 / 395 | Empty GET train: 6,912 → 6,913 / 6,313 → 6,214; serial drifted | +16 bytes in the TCP idle census both before and after the first request | Reject: release loses the guaranteed serial allocation saving and the frame still grows. |
| Fixed Content-Type records | TCP serial text: 5 / 1,387 → 4 / 1,338, and 5 / 1,841 → 4 / 1,792 for ten fields; Mac meter: 5 / 1,403 → 4 / 1,354 | Text serial: 9,889 → 9,728 / 8,872 → 8,835; text train: 8,195 → 8,250 / 7,502 → 7,437 | Same frame size and no live header backing while idle; the tuned TCP census matches at 2,833.960 new and 3,353.520 used bytes per connection | Keep on the trial branch with tighter allocation gates; hosted timing and idle confirmation required before merging. |
| Return the target and packed fields from `Exchange::drop`, cap each at 1 KiB and release before idle reads | TCP serial text: 5 / 1,387 → 5 / 1,394; scripted train: 5.032 / 1,387 → 3.094 / 1,348 | Empty GET train: 6,917 → 7,053 / 6,676 → 6,695; serial drifted | +88 bytes in the TCP idle census even after the buffers were released | Reject: the return and parser scratch state itself costs idle memory. |
| Separate `Response<&'static [u8]>` from owned `Response<Vec<u8>>` | Scripted 1 KiB train: 4.063 / 2,387 → 3.063 / 1,363 | 1 KiB train: 7,451 → 7,392 / 7,069 → 7,196; serial control drifted | Same scripted future size; +12 live bytes in the forced-serial snapshot, no change at depth 32 | Open: confirm idle and serial instructions, then screen the same API on the listener integration. |

The reuse probes separate a forced-pending scripted idle poll (not all reads
in the closed-loop TCP workload go pending) from batches of 32. Scripted
allocation windows were 64 batches after one warm batch. They include any
active transport/timer costs, not just the targeted allocation. The slot
owns its pin while awaiting the handler so cancelling still destroys the
handler before releasing the request count; the forwarding async block keeps
constructor panic inside the guarded poll. Only `Pin::set` replaces the
payload. No new unsafe code or proof assumptions were needed. The owned
request buffers are not reclaimed until the exchange actually returns.

The first fixed-fields revision saved the text allocation but raised late
empty-train instructions from 6,956 to 7,096. The retained revision avoids a
flattened token iterator and skips the empty Date lookup. Repeating the
empty control gave 8,406 → 8,415 / 8,318 → 8,364 serial and 6,957 → 6,936 /
6,980 → 6,881 train: serial and the late train slope fall, the early train
slope rises by 23 instructions. Do not call the latter a resolved win. A
literal is already a packed record; editing materializes it before applying
ordinary append/replace/retain, and the wire encoder still checks the entire
header list. Tests compare ordering, case folding and an invalid edit with
owned headers. The framing proof checks the shared packed view and
materialization; the static records themselves are tested against their
ordinary packed equivalents.

Reproduce the local TCP allocations with the release `counts http` binary from
`perf/baseline`. Run the warmed site probe with `cargo +stable test --locked
-p ritsu-tls --features memory-check --test memory_cost -- --nocapture` (also
`--release`). For the hosted timing screen use the exact candidate commit,
its ancestral meter merge as `present`, and `profile_shape=text1`. Include
`text1-paced,text1-window,get1-serial,get1-train,reply1k-paced` to measure the
literal and unrelated responses. The local one-guest timing attempts used
the screen peer and server-CPU clock but missed start or end windows, or
failed the peer limits. A fixed-completion diagnostic used the same wire
checks, 32 warm batches, 8,192 measured replies per process and six pairs
with alternating order. The [raw pairs](../perf/http1-allocations-local.csv)
yield the separate-arm medians below, shown only to indicate scale: just the
control text CPU/request ranged from 69 to 492 µs. Neither
set is CPU/request or p99 acceptance evidence.

| Diagnostic only | Server CPU per reply, µs (control → trial) | Client p99, ms (control → trial) |
| --- | ---: | ---: |
| Handler slot, empty train | 32.7 → 51.1 | 93.1 → 92.0 |
| Fixed fields, serial text | 157.8 → 99.5 | 21.3 → 15.2 |
| Head buffers, empty train | 27.3 → 23.0 | 40.6 → 38.1 |
| Static body, serial 1 KiB | 176.5 → 129.0 | 23.0 → 15.2 |
