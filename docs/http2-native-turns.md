# One warm HTTP/2 reply: keep the handler off the driver

Both servers spawn one stream task. Hyper calls the service in the connection
but **polls its future in the stream task**. The important difference is at
the other end: hyper can finish that task before the socket write. Ritsu owes
`finish` a successful local flush, then must observe both endpoint return and
child completion. Do not run the first user poll on the driver or remove its
publication signal. Neither is a safe way to eliminate the receipt round trip.

## Retain the two cancellation waits

The [serial profile](https://github.com/mkusaka/ritsu/actions/runs/52693201838)
points to two separate costs. Both Ritsu arms make two extra receives; only
native pays for its response mailbox and repeatedly registers cancellation.
Below are sampled server µs/request for `reply125` plain (131,072 requests),
first / second x64 host. Compare within a host. The groups are leaf symbols,
not inclusive time or an accounting of every sample.

| Server | Total | HTTP/2 driver | Handler | Budget/mail | Allocation | Runtime scheduling |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| hyper on Tokio | 23.27 / 35.13 | 5.51 / 7.40 | .60 / 1.14 | 0 / 0 | .16 / .36 | 1.77 / 1.82 |
| hyper on Ritsu | 25.30 / 37.80 | 5.42 / 5.85 | .77 / 1.16 | 0 / 0 | .21 / .38 | 1.69 / 1.39 |
| Native | 26.20 / 37.77 | 2.31 / 2.74 | 1.80 / 2.65 | 1.26 / 1.14 | 1.31 / 2.03 | 2.45 / 1.77 |

- On both hosts, plain and TLS, hyper on Tokio made 1 receive (0 EAGAIN),
  both Ritsu arms 3 (2 EAGAIN). All made one send or writev, about one
  epoll wait and no futex per request. Ritsu retries after subscribing to
  close the readiness race; Tokio clears readiness on a short stream read.
  The extra calls are shared, not three driver turns entering the kernel.
  TLS totals in table order were 26.48 / 39.09, 27.54 / 41.78 and 28.02 / 42.35.
- Native's smaller driver group offsets some extra handler and allocation
  work. Both spawn once. Native takes one weak abort handle, waits for the
  flush (two handler polls versus one in the hyper schedule below), then
  joins once. Publication, endpoint return and completion plus input give
  four driver wakes; the last two child events coalesce here, not necessarily
  after handoff. The samples cannot price each operation or separate timer
  CPU. There are no warm timer enrollments in the frozen-clock probe.
- `WaitCancelled` poll and drop had 42 and 47 plain samples on host 1;
  ticket removal also appears among the top leaves. Do not assign every
  tree operation or allocation to cancellation. Test the narrower prediction:
  remove six token polls without adding driver polls, wakes or storage.

Run `driver_poll_counts` below. With neither token raised, each check polls
both waits. Against `c268d87c` with the same counter, warm token polls fell
**6 → 0** for one reply and **8 → 0** for 100. Serial stayed at 3 driver
polls, 4 wakes, 12 mailbox locks; burst at 104, 105, 1,299. Both had zero
self-wakes in serial, zero timer changes and a 3,728-byte test driver future
on stable 1.101.0 arm64. By inspection each of three parks previously dropped
two tickets and inserted two more: twelve queue lock acquisitions avoided.
This is not a CPU or tail result.

The initial wait still registers both tokens. A turn checks sticky flags
before doing work. A cancellation after that check either wakes the retained
observer or is seen when registering. A different waker refreshes the timer
and active tickets before parking; yielding already schedules another poll.
After stop, grace replaces the shutdown wait; abort still applies. The loop
scope drops both waits before linger. Skipping a poll leaves the ticket map
unchanged. [The cancellation proof](../crates/ritsu/proofs/cancellation.rs)
checks that either retaining or refreshing one pending ticket leaves the
current task in the cancellation batch, assuming `will_wake` identifies the
same task on a hit. [Source checks](../scripts/future-cuts.py) match the
wait scope, sticky checks and refresh guard and reject four wrong variants.
This does not prove the async loop or wake delivery. Tests replace the
waker, then cancel, and exercise the shorter grace deadline.

## Counting the driver after rearming

`cargo +stable test --locked -p ritsu-http --lib driver_poll_counts -- --nocapture`
counts the actual driver future from an idle read through the next idle wait.
The socket holds one GET or 100 GETs. Each child reads EOF, submits a head,
64 bytes and an empty end, then waits for its flush receipt. One worker runs
children between driver polls. Count all driver waker calls including input,
coalescing them before the next poll. Locks are mailbox acquisitions only.
With time frozen, count every protocol sleep poll (including refresh) and
withdrawal, excluding initial registration and connection destruction.

| Requests | Driver | Polls | Wakes (self) | Locks | Timer polls / withdrawals |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | db75c0f7 | 6 | 7 (4) | 14 | 2 / 2 |
| 1 | Rearm | 3 | 4 (0) | 13 | 0 / 0 |
| 100 | db75c0f7 | 105 | 107 (104) | 1400 | 2 / 2 |
| 100 | Rearm | 104 | 105 (101) | 1399 | 0 / 0 |

The three polls now admit and rearm, consume publication and flush, then
consume return and join before collecting. Return and join still wake
independently. A handed-off endpoint can outlive its task. A second read
can fill the same page but cannot start another decode in this poll. A full
page of input, two expanded heads, a second page and output still fit
16 + 128 + 16 + 96 KiB. The two-join limit explains why the burst still
yields often. Rearming inside the single-step replay lost its consumed-page
position; instead the run loop rearms only when the step has no work left.

An earlier alarm can wake the driver but cannot expire a later deadline.
Every turn checks the clock. Replace a spent alarm or one later than the
new minimum of the next one-second tick, frame/idle deadline, protocol-stream
limits and shutdown grace. Refresh the registration on a waker change.
Virtual-clock tests check the original wake at 1000 ms, a new 7 ms grace and
[staggered protocol-stream alarms at 50 and 70 ms](http-deadlines.md#independent-deadline-review).
These are tests, not a proof of async wake delivery or evidence about CPU or p99.

## Ready upload bursts

`cargo +stable test --locked -p ritsu-http --lib upload_counts -- --nocapture`
compares the paced POST below with 32 bursts of two pages. At 87c8a14b
we expect deferring notification to save nothing unless at least two
pages reach the same reader in a turn. Require fewer delivery wakes or
successful reads with unchanged updates, bytes, EOF and turn bounds.
Count only body delivery (initial poll included, no reply); poll on wake,
rearm once when input remains, collect credit between bursts. These are
socket replay counts, not scheduler or latency measurements.

1. With both 16 KiB DATA frames ready, 128 successful reads took 128
   input turns with 64 delivery wakes, 65 handler polls and 33 updates.
   A second layout splits the second page at one byte as at a window
   boundary: 192 reads, 160 turns, 96 wakes, 97 polls and 33 updates.
2. `Driver::input` decodes one buffer. A full payload fills it. `run`
   can rearm after collection but cannot decode that read until next turn.
   Even the prefetched one-byte DATA ends its own delivery turn.
3. Moving `notify_one` to the loop exit thus still wakes once per delivery.
   For multiple small frames a waiting reader is already taken on the
   first notification unless it runs and waits again concurrently.
4. Waiting across turns for another page would delay a lone page, possibly
   behind credit that only consumption can release. Decoding another buffer
   would change the fairness and collection rules. Keep immediate delivery;
   the paced test checks a wake before the next frame is supplied.

### Carry the next header after a short payload

Against d76f3d53 predict one fewer receive per ready short remainder,
not fewer turns. In the split layout the count fell from **192 to 160**;
160 input turns, 96 wakes, 97 polls and 33 updates stayed fixed. Both
full-page schedules above and below were unchanged. The 32 splits are
synthetic: a peer waiting for credit may have no next header ready.
These counts cannot predict how often that happens on a real connection.

`PollRead` takes one contiguous destination. A full page has no spare
nine bytes; enlarging every page that can move to a reader would change
memory accounting. Instead `read_into` uses the existing space after
non-final direct DATA below half a page. Only the input pass offers room
for a header, never the rearm. Save at most nine bytes on the stack before
the mailbox can take the page. Put them back, even after stream reset,
with the receipt deadline and leave decoding until after collection. No
extra read, decode or wait for a slow peer. The existing codec handles a
split header; `remainder_keeps_every_prefix_of_the_following_header`
checks all nine nonempty prefixes across a pause and a cancelled read.

The executable `ledger::split_header` proof covers the exact suffix and
payload boundary given valid slice lengths. The negative control in
`scripts/h2-output-control.sh` copies the prefix instead. Poll lengths,
the driver's save and restore, scheduling and credit timing are tested,
not established by this proof.

## One less probe between upload pages

The warm 1 MiB POST now takes **205 mailbox locks instead of 268** at
`ac75428d`. Predict one fewer empty probe at each of 63 nonfinal page
boundaries; require fewer locks with unchanged I/O, signals, handler polls
and charges. On stable 1.101.0 run `cargo +stable test --locked -p ritsu-http
--lib warm_upload_counts -- --nocapture`. Both runs took 131 reads, 34 writes,
66 handler polls, 65 wakes and 65 driver signals. The test checks 33 window
updates on this schedule, endpoint size against the old fields and final
budget. This is not a timing result.

The [x64 profile](https://github.com/mkusaka/ritsu/actions/runs/52693201838)
explains why an input change alone cannot cover both transports. Hosts 1–2,
4,096 uploads per cell, rounded ranges per request. Receives exclude EAGAIN;
bytes are 1 MiB divided by that count, not measured buffer sizes. Writes
count sendto or writev, not frames. The last three columns are sampled server
microseconds, not comparable counts of runtime events.

| Plain | Receives | Bytes | EAGAIN | Writes | Handler | Budget/mail | Runtime scheduling |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| hyper on Tokio | 133–134 | 7841–7902 | 10–22 | 18–22 | 7 | 0 | 24–28 |
| hyper on Ritsu | 133–136 | 7717–7906 | 35–63 | 18–23 | 4–6 | 0 | 16–18 |
| Native | 168 | 6225–6230 | 54–64 | 29 | 38–45 | 11–22 | 39–67 |

Native spends 38–74 more sampled microseconds in kernel networking than
hyper on Ritsu plain, but under TLS it takes **72–73** successful receives
versus 152–163 there and 149–175 on Tokio. Native TLS still spends 39–49
on the handler and 45–72 scheduling versus 5–6 and 14–17 on Ritsu.
The profiles do not count hyper handler polls, wakes or page charges. Neither
near-zero plain copy samples nor zero samples in a native-specific group
establish zero work. See [bulk counts](http2-measure.md#bulk-body-counts):
16 KiB moved and 28 window updates with short remainders, a different peer
schedule. Keep separate header reads after full pages and collect before the next full page:
reading ahead previously raised updates to 48. There is no spare page in
the single input buffer. Keep all 64 reservations and refunds in this replay.

After taking the last queued page before EOF, the sole reader waits for a
stored or future signal instead of locking just to find the queue empty.
`ledger::take` proves the hint exactly for one queued page and no EOF. The
negative control removes the EOF check. Notification delivery is not part
of that proof: DATA, trailers, discard and close signal after publication.
A stale signal only triggers another locked check. The endpoint clears the
hint before waiting, byte reads or sending, since another wait could consume
the signal. No hint crosses cancellation of the wait. A byte read leaving a
suffix and a cancelled wait are tested in `chunk_wait_rechecks_after_cancellation_and_mixed_reads`.

## First receipt check

Against `7e49c22c`, predict one fewer mailbox acquisition per terminal send
without a stored signal. Require a reduction on both serial paths with no
extra polls, reads, writes or lost receipts. Stable 1.101.0:
`cargo +stable test --locked -p ritsu-compat --features hyper --test h2_driver -- counts hundred_ready_replies --nocapture`.

| Schedule | Mailbox locks before → after | Handler / driver polls or explicit turns | Reads (Pending) | Writes |
| --- | ---: | ---: | ---: | ---: |
| Warm 64 B plain | 13 → 12 | 2 / 4 | 5 (4) | 1 |
| Warm 64 B TLS | 13 → 12 | 2 / 4 | 6 (5) | 1 |
| Upload MiB plain, explicit turns | 269 → 268 | 66 / 131 | 131 (2) | 34 |
| 100 ready | 1300 → 1200 | 200 / 61 | one input batch | 10 |

Only locks changed. These are tests, not timings. The breakdown below is
from the source and schedule, not an allocator or kernel trace.

1. A warm GET takes one EOF lock, three enqueue locks (head, static body,
   end), three driver takes, flush, receipt, endpoint return, collection
   and close. Previously add a receipt probe just after enqueue. The slot
   was Ready at publication. Flush and close both notify after unlocking;
   `Notify` stores an early signal for the single waiter. A stale upload or
   space notification can still cause a pending check. Never infer success
   from a wake. Keep the guard and recheck after each signal, including the
   first. See the [proof boundary](http2-output-proof.md).
2. In the isolated driver probe input wakes admission, publication wakes
   selection and flush, then return and join independently wake retirement:
   four calls, three polls. Flush wakes the handler once between publication
   and completion. The paired transport harness counts four driver polls,
   not three: one ready read, a drained-page rearm and three more Pending
   probes, plus one below TLS. It counts polls, not their wake sources.
   There is no extra isolated driver turn between publication and write.
   Rearm follows a drained batch only when the step would park; skipping it
   can miss input while the child waits for DATA. Keep separate return and
   join for handoff. Gathering three takes under one guard would span stream
   rotation, credit checks and possible space wakes, or need extra storage
   for unselected commands. Keep the per-frame bounds and never wake locked.
3. `warm_upload_counts` starts after SETTINGS and hands the endpoint out of
   the joined child. One POST admission read, 64 pairs of reads (split first
   page, then header and payload), two Pending reads for flush and cleanup.
   Each read is one explicit driver turn. The first handler poll waits, 64
   DATA wakes deliver pages and the last poll after the flush wake completes.
   The 65 driver signals are 64 consumption publications (the last merges
   with the response) and return, not 65 measured executor wakes. Add to the
   serial locks one joined-child collection, 64 page installs, 64 takes,
   64 empty probes before delivery and 63 separate consumption collections;
   the final consumption shares response collection. EOF still needs a check
   for loss or closure. The 34 writes include window grants and the reply.
4. Both use the [storage ledger](#native-work-ledger): decoded field storage,
   request strings, mailbox and Notify, submitted task, reply and signal,
   response fields, encoded head and command copy. Static DATA and empty end
   need no payload box. The upload adds queue storage and 64 replacement
   page allocations, each reserved before transfer and refunded on take.
   The page spans turns and may stay queued behind a stalled reader. Folding
   its two claims and two refunds would leave retained storage uncharged.
   Like hyper 1.13.1 `body/incoming.rs` and h2 0.4.21 `proto/streams/streams.rs`
   (`poll_data`, `release_capacity`), distinguish delivery and credit return;
   here the owner must also collect the cumulative offset. See the [comparison](#comparison-boundary)
   for runtime allocation and locking scope. No new connection state.

## Comparison boundary

Source walk at `41644f91`, [h2bench](../perf/receive/src/bin/h2bench.rs):39–137,
163–228 and [its lockfile](../perf/receive/Cargo.lock). Count a warm plain
`GET /small` on one Linux worker, a complete HEADERS with END_STREAM, no
other input until rearmed, positive credit, one full write, no expiry,
contention, interruption, migration, Date rollover or exhausted poll budget.
Start with a read waiter, finish back at idle. Take the normal worker I/O
path with no maintenance turn due during the reply. Count changes between
connection D and handler H, not kernel context switches. A root admission
poll is shown separately. Counts are **source predictions** for this schedule,
not Linux measurements or a claim about the [CPU gap](http2-measure.md).
The [older socket probes](http2-serial-trace.md) observed the hyper sequence
on both runtimes, **not** the native driver. No native strace job exists:
`dissect.yml` runs the native group separately from its tracing tools.

| Work per reply | Native before rearming | hyper on Tokio |
| --- | ---: | ---: |
| Stream spawns | 1 | 1 |
| D / H polls through write | 3 / 1 | 2 / 1 |
| D / H polls through rearm | 6 / 2 | 2 / 1 |
| D ↔ H switches through write / through rearm | 2 / 4 | 2 / 2 |
| D / H waker calls including input and self-wakes | 7 / 1 | 2 / 1 |
| Read polls ready / pending | 1 / 5 | 1 / 3 |
| Socket reads successful / empty; writes | 1 / 2; 1 | 1 / 0; 1 |
| Response frames; copies of 64 B into framing storage | 3; 1 | 2; 1 |
| Protocol timer enrollments / withdrawals | 2 / 2 | 0 / 0 |

## Native sequence

Bare paths here are under `crates/ritsu-http/src/h2`. R denotes
`crates/ritsu/src`, P denotes `crates/ritsu-http-proto/src/h2`.

1. **D1, input wake.** `driver.rs:161–216,441–459,532–589` reads, admits,
   spawns, collects and sets `again` because the read left `wire.end != 0`.
   It polls join, then self-wakes without polling the mail or timer waits.
   `mod.rs:124–156,187–201` only clears end on the next pending read.
2. **Admission root, D2.** Submission wakes the worker root. It appends H
   behind already requeued D, then takes a local step (R `runtime.rs:571–604,
   773–825`, `executor.rs:515–530,631–656`, `dispatch_steps.rs:27`). D2
   misses twice on TCP, installs the read waiter and parks on join, ready,
   deadline, abort and shutdown. No other child is runnable.
3. **H1.** `api.rs:436–455,178–196,269–298,306–326,331–355` enters the
   monitored handler, probes EOF and submits head, static body and empty
   end. `mail.rs:360–367,407–417,480–522` marks dirty three times but only
   the first swap notifies D. H waits for a receipt.
4. **D3.** The armed branch (`driver.rs:575–578`) starts a turn *without*
   consuming the selected notification. Dropping the waiter returns its
   permit (R `primitives.rs:631–643`, `primitives/signals.rs:79–81`).
   Collect clears the signal latch, takes the head, gathers body and end,
   writes and flushes, then wakes H (`driver.rs:305–338,381–425,464–496`,
   `mod.rs:43–60,237–277`). The next ready poll takes that returned permit
   and self-wakes D. H was queued first.
5. **H2.** Receipt succeeds (`slot.rs:47–62`). Endpoint drop records return
   and signals again (`mail.rs:388–398`), storing a permit, not waking a
   waiter. Completion pushes the join key and calls D's waker even though D
   is already queued. These are distinct from the initial publication.
6. **D4, D5, D6.** D4 collects before joining, so the child still prevents
   retirement. Join now succeeds, marks the record dirty, checks for a
   second result and yields (`driver.rs:298–303,315–338,579–604`, R
   `coop.rs:143–151`). D5 removes and closes the stream (`driver.rs:85–90`,
   `mail.rs:369–379`), consumes the stored return permit and self-wakes.
   D6 parks. Thus D calls are input + four self-wakes + publication + join.
   A following request can overlap these last turns; do not multiply by
   4,096 to predict a benchmark total.

### Native work ledger

- **Transport.** R `io/worker.rs:279–307,312–359`, `io/linux.rs:80–99,
  232–294`: one sleeping epoll wait for input, table lock per descriptor
  event, dispatch read to both waiter sets (`io/readiness.rs:49–52`,
  `io/edge.rs:45–56`, `io/polling.rs:99–113`, `primitives.rs:162–178,406–439`:
  edge, event holder and queue locks, one selected reader). `io/split.rs:50–60,292–319,336–357`,
  `io/readiness.rs:136–160,227–257`: D1 consumes the old selection, D2
  subscribes between attempts (holder and queue locks), D3–6 refresh that
  ticket under lock without receiving. The home check takes the stable
  path (`io/readiness.rs:179–191`, `io/worker.rs:444–464`). One scalar TCP send, no syscall for plain flush. No per-reply
  epoll registration. A park checks the next deadline under lock, reads
  `Instant`, programs timerfd only for an earlier alarm, and samples again
  after wait for expiry. Each of eight task polls and one root poll checks
  poller age (`worker.rs:312–330`, elapsed unless the count fires first);
  a due maintenance check adds a nonblocking wait and expiry scan.
- **Input storage.** Read into a retained page. Copy frame header and payload
  to the codec (P `frame.rs:572–603`, `frame_bytes.rs:83–85`), compressed
  fragment to block (`streams/input.rs:318–319`), decode four pseudo-fields
  (`streams/fields.rs:43–78`, `hpack/decode.rs:148–205`, `hpack/bounds.rs:
  119–137`): field vector, four name and four value buffers, 8 KiB local
  scratch for literals. Move value storage into request strings where
  possible. No new dynamic entry for the warmed indexed authority and
  non-indexing path. `mail.rs:311–345` clones the empty regular headers,
  shrinks admission credit and allocates Mail and its Notify pool (R
  `primitives/signals.rs:44–55`). No input body page. Live queues reuse
  capacity; ticket maps can allocate nodes (R `primitives.rs:76–143`).
- **Task.** R `runtime/join_set.rs:47–53,70–72`, `runtime.rs:386–396,
  571–604,773–816`: one inbox lock to submit and one to admit; allocate
  reply Arc (`runtime/reply.rs:90–96`), boxed job, Signal Arc and pinned
  guarded future (`executor.rs:515–530`, HTTP `transport/futures.rs:24–39`).
  Abort handle is weak, not a new task. `runtime.rs:139–160,182–222`
  destroys the payload, returns capacity and resolves; no full-pool or
  vacancy waiter (`runtime/vacancy.rs:48–65`). `executor.rs:63–105,157–220,
  537–579` takes the signal lock on each begin and poll result (16), task
  wake (8) and child job drop (1); ready lock per insertion, root wake and
  dequeue, including the root's local step and park recheck. The queued join
  wake does not insert twice. Both jobs are Submitted: one reply lock per
  begin, one child resolution and two member polls (`runtime/reply.rs:60–81,
  153–167`). Join ready locks: two pushes, two successful takes, three
  miss/register/drop triples (D1–3), 13 total (`runtime/children.rs:69–130`,
  `runtime/ready.rs:34–45,70–73,88–109`).
- **Mail.** Nine mutex acquisitions from publication through receipt:
  three enqueue + two receipt tests (`mail.rs:485,517`), three command
  takes + flush (`driver.rs:315,389,420`). Add EOF, endpoint drop, D4/D5
  collection and close for **14** in this schedule. Notify pool locks are
  separate (R `primitives.rs:453–461,575–643`): ready has two pending
  registrations at two locks each, two withdrawals including the previous
  idle wait, two releases and two stored takes. Changed has one pending
  registration, one resumed poll and two releases including close. Monitor
  request/return are counters (HTTP `monitor.rs:156–160,179–184`).
- **Output.** `mail.rs:553–605` builds validation scratch, a field vector,
  three owned names, decimal status/length strings, a 29-byte Date copy
  (one `SystemTime::now`, P `../date.rs:15–24`) and encoded Vec. Static
  status + raw length and Date cost 1 + 5 + 32 bytes (P `hpack/encode.rs:
  98–107,131–193`). Copy that head to the command, retain the static 64 B
  without copying, no allocation for empty end (`mail.rs:193–216`). The
  [16 response budget updates](http2-api.md#serial-reply-cost) exclude
  admission. Copy head and body once into retained output with three 9-byte
  prefixes (`credit.rs:74–123`, P `frame.rs:875–878`): 129 bytes.
- **Time.** Six turn ticks and six constructed sleeps, but only D2/D6
  poll their timers and register both cancellation waits. Withdraw the
  preceding idle and D2 registrations. Eight monotonic reads in the driver
  path, four deadline mutations under lock, eight cancellation queue locks,
  zero fires (`driver.rs:20–25,532–589`, R `time.rs:80–87`, `io/time.rs:
  46–67,326–343`, `io/deadlines.rs:31–75`, `sync.rs:126–146`). Poller
  reads above are additional; clock reads need not enter the kernel.

## hyper 1.13.1 on Tokio 1.55.0

Paths relative to each locked crate's `src`; S is h2 0.4.21
`proto/streams/streams.rs`. No handshake, keepalive or adaptive window timer.

1. **D1.** Tokio `runtime/io/driver.rs:197–216,455`, `runtime/io/scheduled_io.rs:
   251–295,318–354`: Mio poll (Linux epoll), waiter lock and connection wake.
   `io/poll_evented.rs:195–254,312–321` reads once and clears short-read
   readiness; three pending read polls register under the waiter lock, not
   three empty receives. hyper `proto/h2/server.rs:266–319` accepts, calls
   `reply` (one Box at h2bench:103–111), submits H, polls accept again.
   h2 `server.rs:425–444,519–521`, `proto/connection.rs:340–359,388–423`
   drive two flushes here and one on D2. Each pass checks reset expiry
   (S:182; no clock with empty reset queue, `proto/streams/recv.rs:1080–1083`),
   then locks stream state and send buffer for staging and again for reclaim
   (S:202,226,990,1027), never across flush. `next_incoming` locks once per
   pass (S:143). HEADERS, take request and clone receive handle each lock
   (S:393,1394,1635); absent length adds end check (hyper `body/incoming.rs:
   118`, S:1524).
2. **Storage and dispatch.** tokio-util 0.7.20 `codec/length_delimited.rs:
   559–571` splits read storage; h2 `codec/framed_read.rs:165,437–450`,
   `hpack/decoder.rs:338–341,469,529` share indexed bytes and expand the
   path into Huffman scratch. URI uses shared authority/path (`server.rs:
   1710,1754`); slab and ID map insert can grow (`proto/streams/store.rs:
   104–106`). hyper-util 0.1.22 `rt/tokio/executor.rs:114–117` spawns H.
   Tokio `runtime/task/core.rs:259`, `runtime/task/list.rs:127–145,202–211`,  `util/sharded_list.rs:77–90,127–129`: boxed task cell, owned
   shard lock on bind and removal. Local scheduling can use the LIFO slot
   (`runtime/scheduler/multi_thread/worker.rs:672–742,1342–1418`).
3. **H1.** hyper `proto/h2/server.rs:452–484,517–533` polls the service.
   EOF polls data and trailers, clears receive buffer and drops its handle
   (`body/incoming.rs:186–208`, h2 `share.rs:481–487`, S:1533,1554,1593,
   1654, one lock each). Insert cached Date clone (one wall read, hyper
   `common/date.rs:28–32,63–69`) and exact length into response header map.
   Send response takes both locks and clones a send handle (S:1313,1318,
   1635). First queued output wakes D (`proto/streams/prioritize.rs:135`).
   hyper `proto/h2/mod.rs:147–193,200–242` checks reset twice, takes static
   Bytes, reserves one, checks capacity and sends DATA with END_STREAM
   (S:1445 twice, 1409,1421,1205,1210). Capacity notification can wake H
   itself (`proto/streams/stream.rs:306–341,368–371`); Ready wins, no second
   poll. Drop send and response handles (S:1654 each). No join waiter or
   flush receipt (`runtime/task/harness.rs:197–226,336–392` in Tokio).
4. **D2.** Final read pending, encode into retained write buffer (h2
   `hpack/encoder.rs:101–137,256`, `codec/framed_write.rs:72,138–175,
   240–268`, `frame/data.rs:201–207`). Below 256 bytes copy DATA once,
   not a separate payload allocation. One vectored write, three total flush
   polls. Warm indexed Date sample: 7 + 64 + 18 = 89 bytes. Park/maintenance
   is not a stream timer: Tokio `runtime/scheduler/multi_thread/worker.rs:
   827–915,963–1015`, `stats.rs:86–100` there and `runtime/metrics/batch.rs:
   212–224` sample busy intervals; `runtime/time/mod.rs:261–301` checks
   timer state under lock and samples time when processing the wheel.

These are application and runtime operations, not allocator internals,
physical memory traffic, futex counts or watchdog activity. Buffer growth,
extra readiness bits, worker maintenance and TLS record boundaries can change
counts. No timings were taken.

## Rejection and next test

An inline first poll would still return Pending on the successful 64-byte
path: no flush is possible until the driver regains control. At best this
moves H1 into D, leaving one spawn, one receipt wake and two D/H switches.
The spawned continuation would also need its own waker rather than a
receipt routed to the driver. A first poll that never returns would now
hold the connection even with a free worker. Catching unwind does not help. Suppressing publication instead
leaves D2 asleep with no further input and H waiting for D3. Suppressing
endpoint return on the assumption that join suffices also fails: a handed-off
endpoint can outlive its joined task. See `handed_off_endpoint_keeps_its_receipt_after_handler_join`
and `dropping_finished_exchange_does_not_abort_handler`. Keep both signals.

Revisit if a driver-only change can remove a post-flush turn without an
extra timer registration, a lost return or a longer admission burst. Check
that count first, then use the [native screen and its exclusions](http2-measure.md#native-screen-rules-fixed-before-replay)
on both architectures. A smaller turn count alone is not CPU evidence.

## Bulk output options

Keep the present queue as control until the [server profile](http2-measure.md#server-cpu-attribution-criteria-before-dispatch)
shows a cost worth removing. These are predictions, not measurements of new
code. In the `6f5d44a0` single-download count trace, native took 34 handler
polls, 38 driver polls, 33 handler wakes, 204 mailbox locks and 400 budget
updates; the `e2b89eef` trace took 34/35 polls, 33 wakes, 203 locks and
400 updates. With paired static admission (`37fe1d3e`), 187 locks and 352
updates still bought no reduction in those polls or wakes. The hyper control took 3/4 polls but **273** stream/buffer locks
(not the same lock scope). Do not infer contention from acquisition counts.
`h2bench::native_reply` offers sixteen 64 KiB static slices, then finishes.
At 16 KiB per DATA and two pages including active output, that is 64 payload
frames and at least 32 fills, excluding headers, stalls and terminal work.
One full-page claim and refund on three counters costs six updates, or 384
for 64 independent pages. Pair admission can already reduce claims without
changing the fill bound. These are not counts of successful system calls.

The [pinned source comparison](research-http2.md) suggests borrowing slicing,
not buffering policy. hyper `16ac4b5f` polls capacity before pulling more
body; h2 `ea0a5d52` can split a buffered DATA and requeue the stream. Its
send threshold is not our hard bound. nginx `32aaa20e` links shadow buffers
under both windows. H2O `52a34761` schedules eligible streams into a write
and resumes producers on completion. Neither event loop has to safely poll
arbitrary Rust handlers on behalf of all siblings. None establishes our
[flush, credit and refund obligations](http2-output-proof.md).

Ranked by removable handoffs under the current contract, then by risk:

1. **One external body descriptor, sliced by the driver.** For embedded assets
   or independently resident cache entries, submit one immutable range and
   cursor per write: 64 body publications → 16 for this producer, or one for
   a contiguous MiB. With one outstanding descriptor, 15 or zero inter-body
   refills replace roughly 31; not a promise of one driver poll. Fewer enqueue
   locks and notifications, still 64 DATA and potentially all 384 page updates
   if charged per slice. Bound descriptors and outstanding work; only truly
   external storage qualifies. An Arc pinning otherwise reclaimable memory
   counts, even for a short subslice. Today even static **queued bytes** count:
   require agreement on that distinction, or keep the remainder application-owned.
   Prove cursor/ordered-prefix conservation on short writes, charge active
   slices before use, refund once on reset, rotate per frame under both windows
   and cover the last byte by the terminal receipt. First replay a static
   64 KiB range with a one-byte window, reset midway and a ready sibling;
   count publications and peak retained bytes before considering an API.
2. **Notify once for two free pages.** For continuous file/proxy producers
   this could cut 64 single-page refill notifications to 32, but the observed
   33 wakes already include terminal work. Expect nearly zero saving here;
   still 64 admissions and the same charges. First count wakes that find only
   one slot free. Replay a stalled second page and a short tail: preserve the
   waiter until notified, allow one-page progress under global pressure, never
   defer terminal, cancellation or reset wakes. FIFO and refunds stay; wake
   progress is tested, not implied by the slot proof.
3. **Poll locally while alone.** For cooperative streaming handlers this
   could turn about 33 cross-task resumes into local polls, not remove the
   34 handler polls, page locks or charges. A first poll alone saves at most
   one switch. Trace a pending flush, handed-off endpoint, panic and arrival
   of a second stream during a slow poll. Require exclusive pinned polling,
   durable waker handoff and cancellation, no lock across user code and the
   same terminal receipt. A blocking handler denies input and sibling service
   even on a spare worker; reject unrestricted inline polling as above.
4. **Raise the cap for a few streams.** A 64 KiB allowance could halve fills
   to 16 for owned file or proxy data, not frames or per-page updates, and
   only with more queue capacity. It violates the 32 KiB rule even alone;
   admitting a sibling cannot revoke accepted bytes. Reject under this contract.
   Cheapest check: replay the occupancy ledger on paper with a stalled writer
   and a new sibling. A policy change would require new queue/active/terminal
   bounds, connection and server admission, refund and fairness arguments;
   it would not relax final flush.
