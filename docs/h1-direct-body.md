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

Use [the hosted workflow](https://github.com/mkusaka/ritsu/blob/36a4d1227f6cb526476471f9ff6fbb7e6e09fb41ebd568952d51f845ac589c66/.github/workflows/receive.yml) with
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

All 12 host logs failed only in step 5, at `slow_upload_memory_1000`
with `incomplete slow-upload prefix`. The artifact step succeeded on all
12, and each artifact contains the full timing and instruction rows but
only idle memory. Judge memory from the repaired run alone. The repair
`22368081` changes the harness and adds a test, not the product sources
measured at `ea6b90a3`. [Full Checks 53297978793](https://github.com/mkusaka/ritsu/actions/runs/53297978793)
passed at `22368081`; that does not satisfy the performance bars.

## Results: drop the direct read

Use `python3 -B perf/h1_direct_screen.py --judge ARTIFACT_DIR` separately
on the `h1-direct-*` artifacts of each run. For timing, compare the Ritsu
arms in common valid rounds, then take medians within each voting host and
across voting hosts. Negative CPU and p99 deltas are improvements. The
rate is closed-loop checked uploads/s (also MiB/s here), not a separate
adoption bar. Tokio does not vote.

| Arch | 1 MiB cell | Votes / 6 | CPU/MiB Δ | p99 Δ | Rate main → candidate (paired Δ) | CPU misses | p99 misses | Hosts outside either bar |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| x86-64 | Fixed plaintext | 5 | +6.61% | +5.53% | 1,372 → 1,268 (−6.25%) | 4 | 3 | 4 |
| x86-64 | Fixed TLS | 6 | −6.63% | −3.35% | 1,102 → 1,176 (+7.03%) | 6 | 0 | 6 |
| x86-64 | Chunked plaintext | 6 | +11.37% | +12.06% | 1,482 → 1,289 (−10.22%) | 5 | 4 | 5 |
| x86-64 | Chunked TLS | 6 | −6.83% | −4.22% | 1,100 → 1,181 (+7.25%) | 6 | 0 | 6 |
| ARM64 | Fixed plaintext | 5 | −14.33% | −14.92% | 2,605 → 3,139 (+15.61%) | 0 | 0 | 0 |
| ARM64 | Fixed TLS | 2 | +4.54% | +2.36% | 2,131 → 2,025 (−5.06%) | 2 | 1 | 2 |
| ARM64 | Chunked plaintext | 6 | −17.09% | −16.67% | 2,587 → 3,127 (+19.50%) | 1 | 0 | 1 |
| ARM64 | Chunked TLS | 2 | +2.38% | +3.59% | 2,108 → 2,064 (−2.08%) | 2 | 1 | 2 |

Every voting host had all five common rounds. The largest voting-host
median duplicate spread was 2.57% for CPU and 3.03% for p99. For fixed
plaintext, one x86-64 and one ARM64 host had p99 duplicate spread above
5% (6.02% and 5.76%); neither voted. For both ARM64 TLS cells four hosts
had no common round at the client CPU limit. The two that did vote still
missed. No voting host saved 30% absolute CPU on fixed plaintext; only
ARM64 fixed plaintext passed both adoption bars. ARM64 chunked plaintext
had a 9.36% CPU saving on one host, short of 10%.

Small requests use the Callgrind increment from 256 to 512 exchanges.
Only exact duplicate controls vote; entries below are candidate minus main
instructions per 256 additional exchanges on those hosts.

| Case | x86-64 votes / 6 | x86-64 instruction deltas | ARM64 votes / 6 |
| --- | ---: | --- | ---: |
| GET | 4 | −294, −294, +1,574, −294 | 0 |
| Collected 16 KiB POST | 1 | +8,161 | 0 |
| 16 KiB POST with a large caller slice | 1 | +16,501 | 0 |
| 4 KiB chunk with a large caller slice | 1 | +11,261 | 0 |

None meets exact equality on two hosts per architecture. ARM64 is not
decidable on instructions by itself, but the x86-64 increases are valid
misses, including the small chunk that rules out keeping chunk specialization.

### Slow-upload memory

The repaired [census 53297984055](https://github.com/mkusaka/ritsu/actions/runs/53297984055)
had six x86-64 and four ARM64 artifacts at the one inspection; the other
two ARM64 jobs were running and were not polled. All recorded cuts held the
expected socket count, with no replies, errors or closed peers; the upload
cuts require empty receive queues. Compare live Rust heap growth from 500
to 1,000 peers, not total heap divided by 1,000. The table separates exact
control votes from descriptive medians over all available hosts. RSS is
process-resident memory at 1,000 peers, not the allocator gate.

| Arch | State | Exact votes / available | Voting heap excess (B/added peer) | Median paired heap Δ, all hosts (B/added peer) | Median RSS main → candidate (MiB) |
| --- | --- | ---: | --- | ---: | ---: |
| x86-64 | Idle | 2/6 | 0, −14.34 | 0.00 | 14.51 → 14.25 |
| x86-64 | Fixed | 1/6 | +50.18 | +63.74 | 39.79 → 90.07 |
| x86-64 | Chunked | 3/6 | +62.98, +77.31, +49.47 | +62.72 | 40.01 → 90.33 |
| ARM64 | Idle | 4/4 | 0, 0, 0, 0 | 0.00 | 12.83 → 12.71 |
| ARM64 | Fixed | 1/4 | +67.31 | +65.98 | 37.87 → 88.73 |
| ARM64 | Chunked | 1/4 | +70.24 | +64.55 | 38.12 → 88.96 |

Idle passed. The slow cells with only one exact vote lack enough controls
to establish a pass and still have a valid excess; x86-64 chunked alone
has three valid excesses. Keep the buffered path. A new trial would need
to eliminate the small and held-upload costs before repeating the full
matrix; idle heap and passing framing checks cannot substitute for it.
