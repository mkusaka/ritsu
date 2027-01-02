# Attribute HTTP/2 upload cost and TLS residency

This is a diagnostic, not the [promotion gate](http2-gate.md). Keep the 1 MiB
connection receive grant, 65,535-byte stream window, body cap, wire checks,
shutdown and worker count. No HTTP implementation change ships from this trial.

## What sent us here

[Rehearsal 53262806275](https://github.com/mkusaka/ritsu/actions/runs/53262806275)
used main `706f4478`, stable 1.101.0, the public listener, one worker and three
free x86-64 hosts. The 1 ms slowdown was detected on all three, both transports;
the x86-64 same-binary small-GET controls were within 3%. ARM64 finished later;
the plant was detected on all three hosts there too. ARM64 native H2/H1
cleartext upload CPU was 2.74× and H2/Hyper on Tokio was 1.46×; TLS idle and
held-stream RSS against Hyper on Tokio were 1.67× and 1.21×. The table below
is the original x86-64 readout: host-paired ratios, not an adoption verdict.

| Worst observation | H2 / H1 | H2 / matched Hyper on Ritsu | H2 / matched Hyper on Tokio |
| --- | ---: | ---: | ---: |
| 1 MiB cleartext upload, CPU / p99 / MiB per second | 3.33 / 3.79 / 0.20 | 1.30 / 1.22 / 0.79 | 1.37 / 1.23 / 0.77 |
| TLS idle connection RSS / additional RSS per parked stream | Not like for like for streams | 1.61 / 1.16 | 1.65 / 1.23 |

The upload had two complete hosts; five upload rows hit the peer CPU cap on
the third. The TLS RSS deltas used 32 warmed idle connections and then 16 live
streams per connection, not RSS divided by the number of sockets in a busy
process. Of the paced rows, 235/252 burst and 89/252 mixed missed launch lag;
none had a complete native duplicate pair on those hosts. Burst p99 launch lag
had a median of 936 µs and a maximum of 1,854 µs. Do not call that server p99.

## Criteria fixed before attribution

Use three free x86-64 hosts, locked stable release, a checked 1 MiB upload
on a warmed connection and the matched H2 controls on **both** runtimes.
H1 is the no-H2 reference, not a measure of irreducible protocol cost.
The Hyper-vs-native comparison on Ritsu holds the executor constant; the two
Hyper arms expose runtime and transport differences. Compare within hosts;
report heterogeneity and too-few-hosts separately. Do not add isolated
savings, count CPU samples as wakes, or infer syscall counts from `/proc/io`.

- **Wire and reads:** use a separate 16-MiB run, reconstruct the successful
  prefixes of send and receive calls on the single connection driver from a
  per-thread `strace`. Reject partial frames, any truncated trace or mismatch
  of upload bytes. Report frame type, direction, size histogram, SETTINGS and
  WINDOW_UPDATE, stream vs connection increments, positive socket reads,
  bytes/read and EAGAIN. Setup and the warm GET are included once; report
  SETTINGS as raw setup, not a recurring per-stream expense. `strace` changes
  packing, so compare its ratios separately from untraced CPU.
- **Wake work:** run the existing `warm_upload_counts` and `ready_upload_counts`
  replays separately. The first feeds 64 full DATA frames and gets 131 read
  polls, 34 writes, 33 grants, 65 handler wake calls, 65 driver signals and 66
  handler polls ([prior trace](http2-native-turns.md#one-less-probe-between-upload-pages)).
  A ready two-page burst and short remainders are the counterexamples. These
  are native replay notifications, not Linux scheduler events, live traffic
  counts, or Hyper wake counts. Keep any missing wake census explicit.
- **Profile:** sample server-only CPU clock with optimized DWARF symbols, using
  the [existing profiler](http2-measure.md#server-cpu-attribution-criteria-before-dispatch).
  Attribute the gap only if at least 1,000 samples/cell, no lost samples, and
  the same responsible group(s) explain at least half of the excess absolute
  µs/MiB on each qualifying host. Unsupported, unresolved or perturbing data
  do not establish a cause.
- **Copies and heap:** use separate Valgrind DHAT copy and allocation passes,
  comparing 16 and 32 MiB to remove fixed costs. Count intercepted copies by
  stack, not necessarily body bytes; inlined copies need source accounting.
  On the clear aligned native direct-read path the page itself goes into the
  mailbox and `read_chunk` takes ownership without a payload copy. Remainder
  realignment can move bytes; Hyper/h2's receive path and Compat's adapter have
  different ownership and copy boundaries. Classify body-copy sites explicitly.
  For TLS memory, take end-of-run live objects at each of empty, 32 warmed idle,
  512 parked and drained plateaus in separate identical processes. Subtract
  matching symbolized stacks and report bytes, live block count and implied
  block size per unit. Requested live bytes exclude allocator fragmentation,
  TLS/kernel state not tracked by the tool and resident mappings; they need not
  explain all of smaps RSS. Do not attribute a residual to the provider.

## First Linux readout

[Run 53271168081](https://github.com/mkusaka/ritsu/actions/runs/53271168081),
subject `d792c9bf`, stable 1.101.0, three free x86-64 hosts:
Xeon 8370C, Xeon 6975P-C and EPYC 9V45. All three jobs retained artifacts
but returned failure: the packet capture did not reconcile with the H2 DATA
byte total on any H2 arm. The one-worker upload peer also reached its CPU cut,
so none of the untraced H2 treatment percentages establishes an effect. Do
not omit these misses; the retry uses syscall-prefix reconstruction and two
client workers for uploads, as in the original rehearsal.

- **What H2 pays:** the native replay gave 131 read polls, 33 grants and 65/65
  handler wakes/driver signals per MiB on macOS and Linux. Keeping the replay
  body and 33 grants fixed, short remainders raised input reads/turns from
  128 to 160 and delivery wakes from 64 to 96. In the separate live profiles,
  native H2 used 172–188 successful `recvfrom` calls (5,580–6,091 body
  bytes per receive, excluding wire overhead), matched Hyper/H2 133–134, and
  Ritsu H1 129. Hyper still pays framing, stream and grant work; native's
  additional 38–55 reads over Hyper are not required by the wire protocol.
- **Symbolized CPU:** 1,150–3,484 CPU-clock samples per arm. Native H2 had
  602–873 µs/MiB sampled process CPU, Hyper/Ritsu 642–719, Hyper/Tokio
  628–706 and H1 278–309. Against Hyper/Ritsu, native used about 42–72
  more µs in runtime scheduling, 17–26 in budget/mail and 26–39 in the handler,
  but the total gap changed sign. The older 1.37× untraced gap is not explained
  by subtracting these traced windows. DHAT saw about 58.5 KB intercepted
  copies and 1.58 MB across 116 allocation calls per MiB for native H2, versus
  329–340 KB copies and 1.54 MB across 205 calls for Hyper/Tokio. These
  totals include non-body work; uninstrumented inlined copies are not covered.
  This makes copying a weaker suspect than repeated reads and delivery.
- **TLS heap:** at the idle plateau DHAT counted 72,854 B / 47.4 live blocks
  per native connection versus 43,504 B / 35 for Hyper/Tokio. The main
  native sites were the TLS receiver (one 18,432 B buffer), driver input
  page (16,384 B), reserved stream vector (12,000 B), and boxed accept-loop
  connection future (7,584 B). Hyper instead held h2 codec `BytesMut` blocks
  of 16,384 B and 8,192 B, with no Ritsu TLS receiver. Per held stream DHAT
  found 9,378 B/9.3 blocks native versus 8,478 B/4.0 on Hyper/Tokio: native's
  6,560 B guarded handler future (including this echo handler's record),
  488 B task and 352 B mailbox dominate; Hyper's read buffers grow in
  8,192 B blocks (7,680 B incremental per held stream). These requested
  sizes locate the allocations but are not an additive decomposition of RSS.
- **Pacing:** without changing either validity limit, the isolated pacer
  reduced mixed launch-lag misses from 89/252 to 4/252 and burst misses from
  235/252 to 187/252. This compares peer configurations (timer, affinity and
  one I/O worker), not timers alone. Mixed largely recovered; a 100-slot
  fan-out still needs calibration. Don't score burst or borrow the server
  sibling CPU for pacing.

## Upload retry: settings, credit and subdivision

[Run 53279040344](https://github.com/mkusaka/ritsu/actions/runs/53279040344)
passed on three free x86-64 hosts on the same production subject and stable
1.101.0. Socket-prefix reconstruction reconciled the full checked body on
all arms. H2 had exactly two SETTINGS frames in each direction (including
ACK), all at setup. The server's initial connection increment was 983,041 B,
bringing its 65,535 B initial window to 1 MiB. The read counts below are
positive syscalls, not poll calls; bytes/read include framing.

| Cleartext upload | DATA frames/MiB | Server WINDOW_UPDATE/MiB after setup | Positive reads/MiB; bytes/read | Paired server CPU / native H2 control (by host) |
| --- | ---: | ---: | --- | --- |
| Ritsu H1 | — | — | 129.1–129.2; 8,113–8,121 B | 0.275 / 0.319 / 0.381 |
| Native H2 | 96 | 33 | 160.2–160.5; 6,539–6,552 B | 1 / 1 / 1 |
| Hyper/H2 on Ritsu | 81 | 18.8 | 133.2–133.6; 7,853–7,875 B | 0.766 / 0.745 / 0.674 |
| Hyper/H2 on Tokio | 81 | 18.8 | 133.2–133.8; 7,846–7,875 B | 0.740 / 0.711 / 0.640 |
| Native, peer gives 8 KiB chunks | 160 | 33 | 255.1–256.6; 4,092–4,116 B | 1.326 / 1.366 / 1.092* |
| Native, adds one copy of every body byte | 96 | 33 | 160.2–160.9; 6,521–6,552 B | 1.030 / 1.026 / 1.039 |
| Native, releases ready stream credit immediately | 536–561 | 536–561 | 600.2–625.2; 1,685–1,755 B | 1.182 / 1.113 / 1.194* |

*Host 3 has only three clean CPU pairs for the short-chunk and immediate-grant
arms; all other cells in this table have seven pairs per host. Duplicate CPU
ratios were 0.994/0.998/1.002. Neither incomplete arm satisfies the three-host
confirmation rule. Report the observations, not a gate verdict.

Native's 96 DATA frames were 33 full 16,384 B, 31 pairs of 1 + 16,383 B
and one empty end. Hyper used 48 full frames, sixteen matching remainder
pairs of 1 + 16,383 through 16 + 16,368 B, and one empty end. Thus both H2
stacks pay DATA framing, credit and extra output relative to H1. On the same
Ritsu runtime, Hyper needed about four more reads than H1, while native H2
needed about 27 more than Hyper; those additional reads and grants are not
an inherent cost of H2. CPU includes more than protocol work, so the Hyper
comparison is an achievable reference, not a mathematical lower bound.

The short-chunk control increased DATA and receives without moving the grant
count. The eager-credit control made hundreds of one-byte DATA fragments
and more than 16× as many WINDOW_UPDATEs for no change to connection credit;
it changed the actual frame shape as well as the control count. Neither is
an upload CPU repair. An extra whole copy cost 2.6–3.9% CPU, far less than
native's 35–56% excess over Hyper/Tokio. This prices one added pass rather
than proving how many original bytes were copied. Per-turn notification
coalescing remains a scoped listener handoff, not a proven win.

### One change at a time

Use seven rotated, untraced pairs with a same-binary duplicate for tendencies, not a gate. Exclude a pair
from CPU attribution if the peer exceeds 80% of a CPU thread. Report the
median on each host and do not choose only the passing rounds. A directional
mechanism needs the targeted counter to move and a consistent CPU change on
at least three hosts; changes smaller than 3% are below the triage threshold,
not improvements for release. The profiles and traces are separate runs.

| Suspect | Exact diagnostic and falsifier |
| --- | --- |
| Stream flow-control cadence | In a disposable build only, pass `force || key.is_some()` to `grant_coalesced` in `credit::grant`; this returns already-consumed stream credit sooner, without adding credit or changing either window. Keep opening settings, frame rules and connection cadence unchanged. If stream WINDOW_UPDATE count does not move, the experiment has no leverage. If it moves but paired CPU doesn't, the extra grant work did not explain the tested gap. |
| Frame size | Change only the peer's body subdivisions from 16 to 8 KiB; do not change advertised frame size or SETTINGS. Verify the DATA size histogram and exact total. This prices the extra per-frame machinery together with any additional I/O/notification it actually induces; it does not by itself assign cost to decoding. |
| Copying | Keep `read_chunk`, add exactly one stack copy of each delivered body byte, and preserve use of the scratch range with `black_box`. The symbolized copy leaf prices an additional whole pass. If the baseline copy tool and source path disagree, reconcile inlined and non-body copies before assigning cost. |
| Handoff | The replay and on-CPU budget/handler groups locate delivery costs, but a causal live run needs a driver-only single change: collect up to two already-ready input pages before notifying the same waiting stream once, with no wait for a second page. `driver.rs` and `mail.rs` are owned by the listener lane; the patch is a handoff, not applied here. |

A DATA parser, stream identification, credit/state bookkeeping and some
window updates are common H2 work. H1's advantage is not all removable.
The amount common to H2 is bounded by what both Hyper controls actually do,
not by subtracting every sample in a function named `h2` from Ritsu's CPU.

## Repairs to consider, in order

1. **Coalesce ready delivery to a waiting upload.** This targets the
   per-page handler/driver and credit publication path, with the largest likely
   CPU upside given the earlier upload profile. In `driver.rs`, keep a bounded
   per-turn set of stream IDs whose page publication owes a notification;
   publish first, then notify once before the driver yields, parks, or needs
   the handler's credit to make progress. Don't refill externally held memory,
   delay EOF/reset/error/timeout notifications, or wait to batch. Re-run full
   and split pages, a lone ready page, sibling progress with one zero-window
   reader, reset/short I/O, and the existing final-credit stall cases. Require
   fewer actual signals and unchanged charges/cancellation/GOAWAY, plus a
   paired CPU signal. Hand this patch description to `feat/one-server-3`.
2. **Trim the largest idle TLS allocation that survives all plateau diffs.**
   Only pursue a Rust-owned retained capacity, not TLS parameters or bounds.
   If the residual is allocator retention, first reproduce in native RSS after
   drain; don't change buffer sizes based on a missing accounting row.

## Peer and invocation

Use the isolated wall-clock `protocol-pacer` from core `c9bc2c76`: 1 ns Linux
thread timer slack, sleep to within 25 µs, pin the named pacer outside the peer
I/O and server CPU sets, send scheduled `Instant`s to bounded queues, and keep
it live for both CPU snapshots. The one H2 adaptation is sending the same due
instant to a cohort rather than spacing all slots in the burst. This preserves
both checks from the [reusable-crates review](https://github.com/mkusaka/ritsu/blob/52d8967bd015a08f84ae8ef01eb408c37c9ea506f8/docs/reusable-crates.md):
latency starts at scheduled arrival, while client launch lag excludes time
already spent finishing a previous request on that slot. Keep the 500 µs p99
lag and 80% peer-thread limits. Do not extract a third pacer or a shared crate.

```sh
subject=$(git ls-remote origin refs/heads/main | cut -f1)
gh workflow run dissect.yml --ref YOUR_FIXTURE_BRANCH -f group=h2-attribution -f revision="$subject"
# Retry only the missing wire counts and upload pairs:
gh workflow run dissect.yml --ref YOUR_FIXTURE_BRANCH -f group=h2-attribution \
  -f revision="$subject" -f only=upload-verify
```

The run saves raw wire histograms, read outcomes, upload pair rows, symbolized
heap/copy stacks, profiles, replay counts and repaired paced sample rows per
host. Compare CPU percentages or RSS only against complete reference rows;
DHAT copy counts and retained allocation stacks explain separate questions.
EOF in a deliberately parked heap measurement is not treated as a successful
request: the separate checked duplex smoke covers completion.
