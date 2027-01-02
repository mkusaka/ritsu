# Attribute HTTP/2 upload cost and TLS residency

This is a diagnostic, not the [promotion gate](http2-gate.md). Keep the 1 MiB
connection receive grant, 65,535-byte stream window, body cap, wire checks,
shutdown and worker count. No HTTP implementation change ships from this trial.

## What sent us here

[Rehearsal 53262806275](https://github.com/mkusaka/ritsu/actions/runs/53262806275)
used main `706f4478`, stable 1.101.0, the public listener, one worker and three
free x86-64 hosts. The 1 ms slowdown was detected on all three, both transports;
the same-binary small-GET controls were within 3%. No ARM64 sample had arrived at
the x86-64 readout. These are host-paired median ratios, not an adoption verdict:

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

- **Wire and reads:** use a separate 16-MiB run, capture only its loopback port,
  fail a capture that drops packets or lacks the exact upload byte count.
  Report frame type, direction, size histogram, SETTINGS and WINDOW_UPDATE,
  stream vs connection increments, positive socket reads, bytes/read and
  EAGAIN. Setup and the warm GET are included once; report SETTINGS as raw
  setup, not a recurring per-stream expense. `strace` can change packing.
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
```

The run saves raw wire histograms, read outcomes, upload pair rows, symbolized
heap/copy stacks, profiles, replay counts and repaired paced sample rows per
host. Compare CPU percentages or RSS only against complete reference rows;
DHAT copy counts and retained allocation stacks explain separate questions.
EOF in a deliberately parked heap measurement is not treated as a successful
request: the separate checked duplex smoke covers completion.
