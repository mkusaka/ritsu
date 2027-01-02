# Direct HTTP/1.1 body reads

## Why a separate trial

[The earlier four-host pilot](https://github.com/mkusaka/ritsu/blob/ebb8936bbcfb13039223f1007fd7e14cfa061d06e39b4b3e78474adef9c07bf6/docs/upload-reads.md#pilot-results-and-verdict)
found 39–54% less server CPU on large fixed plaintext uploads and about
half the p99 descriptively, with unchanged held HTTP heap. The complete
change missed small instruction and TLS p99 guards. The [prior-art
comparison](https://github.com/mkusaka/ritsu/blob/ebb8936bbcfb13039223f1007fd7e14cfa061d06e39b4b3e78474adef9c07bf6/docs/upload-reads.md#where-the-read-size-comes-from)
explains why a large caller slice can bypass the refill without adopting
Hyper's adaptive connection allocation. The control is main at
`4297a1fca664b3e6622ec037b0ab884199b9cd1119aa64ff9fe19e6930615f6d`.

## Boundary and checks

`Exchange::read` starts with the old buffered decoder. On a refill only,
if the caller supplied more than one 16 KiB read page and the transport is
not broken, offer the least of caller room, the remaining body allowance,
the contiguous payload, and 64 KiB. Offers of one page or less take the
old buffered path. This is a protocol read quantum, not the kernel's
memory page size. `read_to_end` still collects through its original 4 KiB
scratch and does not instantiate the direct branch. The application must
supply a large slice to opt into direct reads; a length announcement does
not allocate server storage. TLS uses the same call and its existing
stream contract, not a bypass of TLS buffering or authentication.

The [server-input proof](http-server-proof.md#from-bytes-to-end) bounds the
offer before the next fixed-length body boundary or the end of the admitted
chunk. A chunk size line, delimiter, trailer and next head still go through
the old buffer and decoder. The decoder commits a positive direct receipt
as that same payload before the next suspension. EOF fails in a nonempty
direct window. Error, interruption, dropped pending reads, total waiting
allowance, and rate limits retain the existing gates. As before, the
boundary trusts ordered, cancel-safe `AsyncRead` byte effects; the proof
is not a claim about kernel or TLS scheduling.

The cut tests `direct_body_resumes_after_a_pending_poll_and_leaves_the_pipeline`
and `a_pending_direct_read_cannot_bypass_the_body_deadline` exercise a
pending cancellation, a following request, a chunk trailer and failure
latching. `scripts/http1-control.sh` widens the payload constraint by one
and requires Verus to reject the precise upper-bound postcondition. The
same planted edit failed the pipeline test with `framing byte exposed`
(exit 101); both runtime cuts pass without it. These are the guards for
the framing finding; the performance guards are below.

## Screen fixed before dispatch

Use [the hosted workflow](../.github/workflows/receive.yml) with
`direct_body_base` set to the main commit above. Run six free GitHub-hosted
x86-64 and six free ARM64 hosts on Rust 1.101.0. Build both product
revisions with the same fixtures and use a separate physical client core.
Record each host and take five closed rounds of 16 lanes, rotating main,
the same main binary with another process start, candidate, and Tokio.
Verify every byte and request identity. Reject any sample over 90% client
CPU or with incomplete replies. Compare candidate with main within each
host and keep Tokio separate. Require four common Ritsu rounds and a
median duplicate spread at most 5% and smaller than a claimed saving;
require at least three usable hosts per architecture and no valid miss.
Fixed and one-large-chunk 1 MiB uploads are separate cells, each over
plaintext and TLS. The adoption limits are at least 10% less server CPU
per MiB and p99 no more than 5% above main in each cell. The prediction is
that the plaintext fixed cell retains at least 30% of its CPU saving over
main; TLS might not benefit if record delivery caps the read.

Measure GET, 16 KiB collected POST, 16 KiB POST with a large caller slice,
and a 4 KiB chunk with a large caller slice separately under Callgrind.
The in-memory transport replays the production exchange with the actual
handler. Each run checks its reply count and records instructions for 256
and 512 exchanges. Compare the integer increment with both same-binary
starts; if the starts disagree, the host is not deterministic. Require
the exact same increment as main on at least two hosts of each
architecture, with zero reproducible increase. Drop chunk specialization
if it costs small chunks anything. This is a deterministic source-cost
check, not a kernel CPU or latency measurement.

The `slow_upload_memory_1000` census holds 500 then 1,000 connections at
an equal prefix (96 KiB sent before short arrivals) for both fixed and
chunked H1, and separately holds that many idle connections. Require every
socket open and its receive queue empty, with no reply or error. Under the
instrumented allocator compare live Rust bytes per added peer against
main: candidate growth must not exceed main at the same cut. Record RSS
separately. Require agreement of the two main samples and at least two
valid hosts per architecture, with no excess. The fixed thresholds stay
in force even if the screen is inconclusive. The results of this narrower
trial are not established by the earlier mixed-protocol pilot.

## First dispatch: the census sent the wrong bytes

[Run 53292627980](https://github.com/mkusaka/ritsu/actions/runs/53292627980)
sent `x` as the slow-upload body, which the fixture's handler rejects. On
the first finished x86-64 host the main arm refused all 500 uploads and the
census stopped before the candidate ran. No request body was corrupted and
no connection was cut. Locally both arms gave the same 500 refusals with
that fill; with the fixture's bytes both held 1,000 uploads and completed
them with verified bytes, fixed and chunked. The
`direct_body_survives_short_and_cancelled_reads_at_every_boundary` test
covers short and cancelled reads around the direct path.

Timing and instruction rows are written before the census and stay valid.
The census alone is repeated with `direct_body_memory_only` on the repaired
harness, with the same product sources and control commit; judge it from
that run's artifacts, and timing and instructions from the first run's.
