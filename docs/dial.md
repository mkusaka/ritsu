# Dialing a name with a broken server or family

## Trial decisions

| Trial number | Decision | Reason |
| --- | --- | --- |
| 0340 | Adopt stable family interleaving | One interval to reach the second family regardless of prefix length (§1) |
| 0341 | Reject expanding or splitting shared DNS workers | Already isolated; twice as many calls can outlive their callers (§2) |
| 0342 | Reject holding virtual time for every job | Prevents timer-driven release (§4) |
| 0343 | Reject a prototype list API | No list caller on that path (§1) |

## Obligations before the trial

| Property | Production path | Evidence before trial | If wrong |
| --- | --- | --- | --- |
| Every input index exactly once, stable within each family | `Order::next` in `connect_steps` | Original identity order tested; prove cursor partition and increasing indices | Skip a reachable server or repeat traffic |
| First stays first, then alternate while both remain | `Order::next` | Not implemented before trial; prove earliest eligible choice | A silent family can exhaust the deadline |
| A start consumes a fresh list index; at most eight live | `Attempts::{may_start,start,finish}`, `first_connected` | Production counter contracts and event client proved; async loop tested | Descriptor exhaustion or duplicate traffic |
| No further start after observed success or drop; dispose of losers | `first_connected`, `indexed` | Success step proved; future ownership and timer cleanup tested | Keep connections alive after cancellation |
| Expired or abandoned queued DNS work skips the system call; running work retains capacity | `FileSystem::look_up`, `Elastic::serve` | Tested, system return assumed | Occupy a worker without a waiting client |
| Resolver pressure does not consume shared file slots | `pool`, `route` | Class selection proved, pool identity tested | Starve unrelated file work |
| No virtual jump while runnable; external work can opt out of jumps | `time::run_until`, `hold_auto_advance` | Tested with tasks and a thread | Spurious application timeout or stalled test |

The original trial required both 400 ms successes below. The adopted rule
prioritizes a broken family: reach the alternate family in one interval,
without simultaneous starts or a higher cap. Accept one extra interval for
the second server of the preferred family when only the first is broken.
No public network, host timing or inference about family failure rates.

## 1. Deadlines and broken families

The [prototype](../crates/ritsu-core-proto/src/net.rs)
accepts one `SocketAddr`, not a name or a list. Its `SocketBuilder` leaves the
limit to the OS unless wrapped in a timeout. There is no second address to
schedule there. Do not add a second client API for a measurement core.

[HTTP](../crates/ritsu-http/src/pool.rs) uses `ritsu::io::TcpStream`, not that
prototype. IP literals and localhost (v4 then v6) bypass DNS. Other names
need a supplied `FileSystem`; an empty answer fails. The pool allows 30 s
for admission separately, then by default 10 s for the connector **including
DNS**. Each TCP attempt gets 5 s. `connect_host` outside HTTP takes its own
per-attempt duration and has no built-in overall deadline. Both feed
`connect_any`. Its former list-order start promise changes even for explicit
lists. `first_connected` starts the first entry, then alternates families one
at a time, exhausting any remaining suffix in that family's order. This keeps
resolver preferences within each family. Each live attempt, including the
first and duplicate entries, occupies one of eight shared slots. Scanning
uses no slots. Starts are 250 ms apart or immediate on failure, including
timeout. A ready result wins a simultaneous timeout. These are cooperative limits.

[Controlled test](../crates/ritsu/src/io/connect.rs): `one_delay_for_a_silent_family_can_cost_a_deadline_for_one_broken_server`
uses the production race, synthetic loopback labels and virtual timers. With
zero DNS cost and a 10 ms IPv4 answer after silent IPv6 entries:

| Silent prefix | Original order, 10 s budget | Interleaved |
| --- | --- | --- |
| 1 | 260 ms | 260 ms |
| 4 | 1,010 ms | 260 ms |
| 8 | 5,010 ms; first timeout frees a slot | 260 ms |
| 16 | timeout | 260 ms |

The original column is the pre-change trial. With an immediate answer the
new test also checks exactly 250 ms in all four cases.

With four and **400 ms left**, moving IPv4 second wins in 260 ms instead
of timing out. But if only the first server drops packets, the second IPv6
server answers in 10 ms and IPv4 takes 200 ms, the change loses: IPv4 would
finish at 450 ms, while the original order wins at 260 ms. This can also be
the remaining budget after DNS. Two starts by 400 ms cannot cover all three
candidates. Launching both backups costs a third socket and SYN in that
window. With a 300 ms IPv4 response, the second IPv6 server wins at 510 ms
instead of 260 ms. This is a counterexample to dominance, not a frequency estimate.

[RFC 8305 §§4–5](https://www.rfc-editor.org/rfc/rfc8305#section-4) recommends
interleaving and a 250 ms default delay. This race uses both but waits for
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
duplicate values are not deduplicated. All-failure reports the last **input**
entry's error even if it finished before the stagger or another start.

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

The [ordering proof](../crates/ritsu/proofs/connect.rs) consumes the production
`Order::next` until exhausted. Each step removes exactly the earliest remaining
index of the preferred family if possible, otherwise of the other family,
then prefers the opposite of the chosen family. Two forward cursors scan each
entry at most twice in total, with no allocation. The proof client's vector
records a permutation of indices, stable within families, with the original
first and (if present) the first other-family address second. The negative
control in `scripts/temporal.sh` suppresses the family switch.

The [family bit](tcb.md#address-family) and standard collection contracts are
trusted. Counter and dispatch proofs do not prove the async loop, clock
progress, resolver, OS socket lifetime or a performance distribution. The
random list test checks starts, outcomes and cleanup across 2,000 seeds;
`stable_starts_and_original_last_error` checks both paths and duplicate entries.
