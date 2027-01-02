# What holds up a precise timer?

## Alarm coverage

**The previous trial did not fix the audit finding.** At `0fe551e5` an
outside minimum called a worker, but a worker registering a foreign timer
could still mistake a remembered, cancelled minimum for a timed wait. In
[the flipped regression](../crates/ritsu-core-proto/tests/lookout.rs) from
`4eebd5f3`, the lookout is in a callback, both workers have parked, then
one registers a 20 ms alarm and blocks. With the stale deadline it got no
wake for one second (exit 101). With the repair a sleeper delivers the wake
both with and without that prior deadline. This is a test of service while
the callback is blocked, not a latency measurement.

`covers` accepts a committed event wait or a timed lookout wait that owns
an early enough deadline. `leave_wait` clears the latter before callbacks.
`follow` still remembers the next minimum, but remembering alone cannot
suppress attendance. [Loom](../crates/ritsu-core-proto/tests/lookout_park.rs)
races registration against returning to a timed wait under the gate. The old
predicate fails the call-or-wait assertion (101); the new one passes.

Limit each gated scan to **32 removals per store**, including rescue, sweep
and departure from the event wait. With two workers and an outside store
that is at most 96 removals per shared driver. A single global allowance
could repeatedly bypass another store. Republish the first remaining key
before unlocking and retain the use credit. After an alarm callback check
the regular patrol time before taking another batch. Normal delivery outside
the gate still drains all due entries. [The 33-tie schedule](../crates/ritsu-core-proto/tests/timers_loom.rs)
races a later insertion against the first cut and checks both minima and
final token release. The old tied-key control also ran outside a Loom model
when included by the integration binaries (101); run it inside Loom instead.

Reproduce each named test with `cargo +stable test --locked -p ritsu-core-proto
--features replacement-candidate --test BINARY NAME -- --exact`:

| Binary | Name | Exit after repair |
| --- | --- | ---: |
| `lookout` | `a_blocked_alarm_callback_still_lets_later_timers_call_a_sleeper` | 0 |
| `lookout_park` | `a_callback_is_not_a_wait_even_with_a_remembered_deadline` | 0 |
| `timers_loom` | `a_full_gate_batch_preserves_the_next_due_key_and_its_credit` | 0 |
| `timers_loom` | `a_tied_or_later_key_is_not_known_to_be_detached` | 0 |

These are bounded schedules and a native test. [The store contract](core-timers-proof.md#from-a-due-position-to-a-request)
does not prove driver progress, publication refinement, a time bound on lock
acquisition or allocation, or termination of user callbacks.
