# Dialing a name with a broken server or family

## Trial decisions

| Trial number | Rejected change | Reason |
| --- | --- | --- |
| 0320 | Always promote the alternate family | Trades one deadline miss for another (§1) |
| 0321 | Expand or split shared DNS workers | Already isolated; twice as many calls can outlive their callers (§2) |
| 0322 | Hold virtual time for every job | Prevents timer-driven release (§4) |
| 0323 | Add a prototype list API | No list caller on that path (§1) |

## Obligations before the trial

| Property | Production path | Evidence before trial | If wrong |
| --- | --- | --- | --- |
| A start consumes a fresh list index; at most eight live | `Attempts::{may_start,start,finish}`, `first_connected` | Production counter contracts and event client proved; async loop tested | Descriptor exhaustion or duplicate traffic |
| No further start after observed success or drop; dispose of losers | `first_connected`, `indexed` | Success step proved; future ownership and timer cleanup tested | Keep connections alive after cancellation |
| Expired or abandoned queued DNS work skips the system call; running work retains capacity | `FileSystem::look_up`, `Elastic::serve` | Tested, system return assumed | Occupy a worker without a waiting client |
| Resolver pressure does not consume shared file slots | `pool`, `route` | Class selection proved, pool identity tested | Starve unrelated file work |
| No virtual jump while runnable; external work can opt out of jumps | `time::run_until`, `hold_auto_advance` | Tested with tasks and a thread | Spurious application timeout or stalled test |

Compare resolver order with moving the first other-family address to second.
Require a gain for a broken family without losing a 400 ms success for a
single broken server, adding a simultaneous launch or increasing the cap.
No public network, host timing or inference about family failure rates.

## 1. Deadlines and broken families

Keep resolver order for now. The [prototype](../crates/ritsu-core-proto/src/net.rs)
accepts one `SocketAddr`, not a name or a list. Its `SocketBuilder` leaves the
limit to the OS unless wrapped in a timeout. There is no second address to
schedule there. Do not add a second client API for a measurement core.

[HTTP](../crates/ritsu-http/src/pool.rs) uses `ritsu::io::TcpStream`, not that
prototype. IP literals and localhost (v4 then v6) bypass DNS. Other names
need a supplied `FileSystem`; an empty answer fails. The pool allows 30 s
for admission separately, then by default 10 s for the connector **including
DNS**. Each TCP attempt gets 5 s. `connect_host` outside HTTP takes its own
per-attempt duration and has no built-in overall deadline. Both feed
`connect_any`, which promises list order, not family order. It starts the next
entry after 250 ms or immediately on failure, including timeout, up to eight
live. A ready result wins a simultaneous timeout. These are cooperative limits.

[Controlled test](../crates/ritsu/src/io/connect.rs): `moving_the_other_family_second_trades_one_deadline_for_another`
uses the production race, synthetic loopback labels and virtual timers. With
zero DNS cost and a 10 ms IPv4 answer after silent IPv6 entries:

| Silent prefix | Current result with 10 s budget |
| --- | --- |
| 1 | 260 ms |
| 4 | 1,010 ms |
| 8 | 5,010 ms; first timeout frees a slot |
| 16 | timeout |

With four and **400 ms left**, moving IPv4 second wins in 260 ms instead
of timing out. But if only the first server drops packets, the second IPv6
server answers in 10 ms and IPv4 takes 200 ms, the change loses: IPv4 would
finish at 450 ms, while the original order wins at 260 ms. This can also be
the remaining budget after DNS. Two starts by 400 ms cannot cover all three
candidates. Launching both backups costs a third socket and SYN in that
window. Reconsider if the owner accepts that cost or field evidence favors
family failures over isolated failures. This is a counterexample to dominance,
not evidence that the current order wins more often.

[RFC 8305 §§4–5](https://www.rfc-editor.org/rfc/rfc8305#section-4) recommends
interleaving and a 250 ms default delay. This race uses the delay but waits for
one complete platform answer. [Tokio 1.55.1](https://docs.rs/crate/tokio/1.55.1/source/src/net/tcp/stream.rs)
tries sequentially after blocking name resolution (`net/addr.rs`).
[hyper-util 0.1.22](https://docs.rs/crate/hyper-util/0.1.22/source/src/client/legacy/connect/http.rs)
splits by preference and defaults to a 300 ms fallback. [Chromium 130.0.6723.58](https://chromium.googlesource.com/chromium/src/+/refs/tags/130.0.6723.58/net/socket/transport_connect_job.cc)
starts IPv6 first when available and arms IPv4 after 300 ms (`kIPv6FallbackTime`
in the corresponding header), or earlier on failure. Neither two-family design
is a drop-in replacement for an ordered list of arbitrary addresses.

## 2. Resolver pressure

[Shared workers](../crates/ritsu/src/blocking/shared.rs) already reserve
independent classes: resolver 8 workers and 64 queued, files 32 and 256,
general 512 by default and 1,024. Submitters beyond the queue await a permit;
those futures are **not** bounded by queue capacity. A private `FileSystem::new`
uses one pool for both: one stuck lookup on one worker also stops file service.
Shared isolation is about worker slots, not CPU or OS resources.

Deterministic saturation model: let workers take their jobs before filling the
queue. Every system call takes 60 s; all callers time out at 30 s. At 30 s
the running calls still occupy every assigned worker, and queued closures have
not been dequeued. The following prints running, queued and waiting just before
timeout, then free workers just after timeout:

```python
for workers in (4, 8, 16):
    for offered in (8, 80):
        running = min(workers, offered)
        queued = min(64, offered - running)
        print(workers, offered, running, queued, offered - running - queued, workers - running)
```

For 80 callers the splits are 4/64/12, 8/64/8 and 16/64/0. All three leave
zero free until 60 s. Sixteen helps an eight-call burst but doubles the maximum
number of abandoned system calls. Keep eight, not claimed optimal. A new global
share would duplicate the existing one. Follow the [security review](security-design.md):
keep untrusted concurrency below eight, accounting for calls still running,
not just active waiters. A separate private pool can isolate one tenant.

## 3. Cancellation and accounting

[Resolution](../crates/ritsu/src/fs.rs) uses a 30 s **system** deadline including
admission, checked before and after the blocking call. Dropping before admission
leaves no job. Once queued, the closure and permit remain until dequeue. A
worker seeing an expired deadline or no caller skips the lookup. Cancellation
racing past that check cannot interrupt the OS; the worker remains busy until
return, with no runtime upper bound. The queue permit is returned before work,
not on reply. Idle shared threads normally retire after 10 s. `Scope::block`
keeps a scoped job charge through completion; `FileSystem::resolve` does not
pass through that API. HTTP counts a logical opening, not each speculative
socket or an abandoned DNS call.

Dropping the race releases its attempt futures and timers; success drops the
losers before return. No detached retries. This does not retract a SYN or a
connection already seen by a peer. Each list **index** starts at most once;
duplicate values are not deduplicated. All-failure reports the last list
entry's error, not necessarily the last completion.

## 4. Virtual time

`a_running_blocking_job_does_not_hold_virtual_time` waits for a worker to
signal entry, then advances one virtual hour **before** releasing it. A runnable
task prevents that jump; an external job does not. This matches the documented
idle rule but can surprise a test racing a virtual outer timeout against real
DNS. The internal lookup timer alone does not jump. Use `hold_auto_advance`
while waiting for external progress. An implicit hold would deadlock the test
where the timer itself releases the job.

## Reproduce

```sh
cargo +stable test --locked -p ritsu --features test-clock --lib -- io::connect:: lookup independent_work_classes a_full_queue_makes_submitters_wait
cargo +stable test --locked -p ritsu-core-proto --features test-clock --test test_clock -- a_running_blocking_job a_hold_stops time_stands_still
cargo +stable test --locked -p ritsu-core-proto --lib connection_refuses_jobs
cargo +stable test --locked -p ritsu-http --test client -- the_pool timeouts_and_cancellation
python3 scripts/run-proofs.py --fresh crates/ritsu/proofs/{connect,elastic}.rs
```

No production change or new theorem. The existing proofs check the counter
and dispatch rules, not async execution, virtual clock progress, the system
resolver, OS socket lifetime or a performance distribution. The random list
test checks starts, outcomes and cleanup across 2,000 seeds.
