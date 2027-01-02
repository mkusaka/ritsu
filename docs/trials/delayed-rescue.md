# Keep a task on its worker and rescue it late

- Board ID: `delayed-rescue`; latest stage: Parked · not built.
- Rounds: 1; latest result: not known. The brief's form is predicted to miss; the only form left is unpriced.
- Next: price a takeable started task in the present core and a timed idle sleep before any prototype.

## Round 1, 2027-01-03

### Plan

**Hypothesis.** A woken task stays in its last worker's queue and costs no
ring or remote push while that worker progresses. A peer takes it only
after (a) the worker's current poll outlasts a bound, or (b) its backlog
depth or oldest age passes a bound. This should keep most of pinning's CPU
saving and still serve a short task within 3 ms behind a blocked poll.
Variant, if needed: each worker also keeps its own event queue, as present
Ritsu does, and the observer serves a stuck worker's queue.

**Differences.**

| Earlier design | Difference here |
| --- | --- |
| [0485](../task-core-sticky.md#reject-the-split-without-a-local-offer), last worker, no offer | There the local task was invisible to peers. Here it is takeable from the wake; only the ring is delayed. |
| [0486](../task-core-sticky.md#fewer-moves-almost-the-same-cpu), last worker plus offer | There both sides were published and told at once. Here a wake on a progressing owner tells nobody. |
| [Pinning](../tokio-burst-gap.md#round-four-where-the-cpu-goes) | A pinned task never moves. Here a peer may take it. |

**Base and controls.** Moving base `853ea328`, present Ritsu, Tokio 1.55.0,
free GitHub ARM64 hosts, Rust 1.101.0, `burst-5000-64` and `burst-5000`
(1,000 connections). Refuted by CPU above 1.03 of present or Tokio at either
depth, echo p99 above 1.05 of moving, held p99 above 3 ms, or more than 2.7
calls per sleep.

**Lost-work invariant.**

- Every runnable is in a per-worker queue that a peer can lock. No worker
  holds that lock or a private batch across a poll, waker or destructor.
- A worker publishes a poll sequence number before each poll (a store to its
  own line). An observer reads it and writes nothing unless it rescues.
- While any worker is outside its wait, at least one thread that is not in
  user code has a timed wait of at most T. Two equal readings with a
  nonempty queue allow a take. Held time is then at most 2T plus dispatch,
  so T is about 1 ms.
- The observer may sleep without a time limit only after it publishes
  "asleep", fences, and rechecks that all workers wait. A worker leaving its
  wait publishes "busy", fences, and rings a sleeping observer. All idle
  then means no timed wait and no periodic syscall.
- With own event queues, the observer must also collect the stuck worker's
  sockets and timers and make those tasks takeable.

This needs the OS to run the observer within the slack, which the present
help also needs. It gives no hard time bound, and no unbounded new premise.

**Breaking schedules.**

1. The observer reads all workers idle and sleeps. A worker wakes, queues X
   locally and polls Y, which blocks on X. Without the recheck and fence pair
   X is lost. This is the planted fault a Shuttle model would need.
2. The observer calls a waker that blocks. No timed wait is left. This is the
   [alarm attendance counterexample](https://github.com/mkusaka/ritsu/blob/b911b6e1af0623c03e56f0a6d2cafe755bab6d105298651fce82a6c5a58f0ea2/docs/audit-candidate-3.md#high-a-timer-that-nobody-attends),
   so the observer must never run user code.
3. Events for a blocked worker's sockets stay in its event queue. Taking only
   from its run queue never sees them.

**Prediction from the archive.** [Run 53314051854](https://github.com/mkusaka/ritsu/actions/runs/53314051854)
(four N2, one V3), scheduler traces of all five hosts. An episode runs from a
worker's switch-in to its next voluntary switch-out, so it bounds both a poll
and a queue entry's age. Tracing slows the server.

| Trace, connections | Episode p99.9 µs | Over 1 ms per 1,000 replies | Depth over 8 per 1,000 replies |
| --- | ---: | ---: | ---: |
| Present, 64 | 77 | 0 | 0 |
| Present, 1,000 | 87 | .052 | 0 |
| Pinned, 64 | 111 | .003 | .022 |
| Pinned, 1,000 | 129 | .037 | .012 |
| Moving, 64 | 85 | 0 | .003 |
| Moving, 1,000 | 112 | .031 | 0 |

Depth is replies sent in one episode. So millisecond rules fire at most about
.05 times per 1,000 replies: in normal load the design is a never-steal
design. A bound of tens of microseconds needs an awake peer or a ring on
push, which is the 0486 cost again.

- **Echo p99, brief's form (shared event queue): miss.** It times like the
  pinned arm, 1.24 / 1.23 times moving at 64 / 1,000, against 1.05. The pinned
  arm had .20 event-only wakes per reply (a peer collected for a sleeping
  owner), and neither rule fires to fix that.
- **Echo p99, own event queues: pass only with even placement.** Present,
  with half the connections on each worker, is 0.97 / 1.03 times moving
  ([round five](../tokio-burst-gap.md#paired-cpu-and-echo-latency)). Nothing
  below 1 ms repairs an uneven placement.
- **Held p99:** about 2 ms with T = 1 ms, if the observer is as above.
- **CPU.** See [Check](#check), which replaces the estimate first written here
  from the fixed 1 ms looks.

**A limit of the evidence.** The pinned control pinned each connection to the
worker that ran `accept`. In the traced 64-connection windows one worker
got 84–100% of sends in six of ten. Timed windows did not record placement.
So the 64-connection saving and p99 may mix in uneven placement; [Check](#check)
bounds its part.
Present, evenly placed, used 10.47 µs against moving's 11.67 with equal or
better p99 than moving at 64.

### Do

Not built. No prototype, model run, host run or timing. The prediction used
the [round four](../tokio-burst-gap.md#round-four-where-the-cpu-goes)
artifacts: per-thread `sendto` counts and switch episodes from the traces,
and the timed `samples.jsonl`.

### Check

| Cell and unit | Control | Trial | Duplicate spread | Verdict |
| --- | --- | --- | --- | --- |
| CPU, shared event queue (pinned arm, lookout included), N2 | Present, Tokio | about 0.9× present | not recorded | passes on N2 |
| CPU, own event queues, ARM64 | Present, Tokio | not recorded | not recorded | unpriced |
| ARM64 echo p99, shared event queue | Moving | 1.23–1.24×, predicted from pinning | not recorded | predicted miss |
| ARM64 echo p99, own event queues | Moving | 0.97–1.03×, predicted from present | not recorded | predicted pass, even placement only |
| Held p99 | 3 ms | about 2 ms, predicted | not recorded | undecided |
| Calls per sleep | 2.7 | not recorded | not recorded | undecided |

**How much p99 is imbalance?** Little. With one worker, total imbalance, p99
was only 1.027 / 1.025 times moving. At 1,000 connections the traced pinned
windows were nearly even (top share .51–.66), yet the saving and p99 matched
the 64 cell. The ten traced 64-connection windows show no separation between
even and lopsided p99 (traced, descriptive only). The pinned penalty
therefore goes with the shared event queue's .20 event-only wakes per reply.

**CPU by form.** The pinned arm is the moving base with only the spawn call
changed, and its four threads include the lookout. Its CPU already carries the
observer: below present and Tokio on N2. For own event queues on a present
base, the [native moving row](../help-cost.md#results) is 13.25 against 12.78
µs with looks off (2.0 ms held), and fixed 1 ms looks cost 14.06. The native
0.47 µs difference alone exceeds 3% of present's 11.34 µs there, but it was
measured on another core, with patrol work. It does not price this form. A
takeable started task is not priced either. The observer in this form must
not call wakers itself: it would hand collected events to a woken worker.

**Is the gap specific to N2?** No. On the one V3 host of run 53314051854,
moving was 1.17 / 1.12 times present at 64 / 1,000, against about 1.10 on
N2, and pinned still 1.12 / 1.04 times present (1.01 / 0.98 times Tokio). N2
pinned was below present. [The earlier V3 hosts](../task-core-sticky.md#control-readout) also
missed by more than N2. So on V3 the excess is larger and moving connections
explains less of it. One V3 host in this run cannot say what explains the
rest. That needs at least five V3 hosts with paired present, moving and
evenly placed pinned arms, recorded per-worker placement and refill counts.

### Act

Do not build. Staying put is cheap on N2 even when evenly placed, but the
brief's form has a predicted p99 miss from its shared event queue. The own event queue
form is not a small prototype: present keeps started tasks in a thread-local
executor and driver that no peer can take from, and the moving base has one
shared event queue. It is a third core, and the archive does not price it.
Whether both properties are possible is therefore **not known**. No
production change. [Decision 0683](../decisions.md#decisions). Reopen after two measurements: the CPU cost of a takeable
started task in present, and of a timed idle sleep that own events cancel.
A repeated pinned control must place connections evenly and record it.

Archived branch: [`31f5c17a`](https://github.com/mkusaka/ritsu/commit/31f5c17a9bf547bd01228c5c84a2f462c87e115f7f014b4e502cece1ceb29238).
