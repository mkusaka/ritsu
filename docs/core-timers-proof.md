# Timers of the new core

The unit of delivery is one registration, not a task or a distinct waker.
[Timers](../crates/ritsu-core-proto/src/timers.rs) names it by store and
`(Instant, serial)`. There is no reusable slot or in-place deadline reset.
A moved [sleep](../crates/ritsu-core-proto/src/source.rs) renews the waker
in its original store. A new registration can use another store. Cancellation
cannot recall an already detached waker; the receiving task must recheck time.

## Obligations

| Property | Production operation | Evidence today | If it fails |
| --- | --- | --- | --- |
| Each live due key is delivered once unless cancelled | `take_due`, `cancel`, driver wake batch | Open; `timers_loom` races one removal | A peer can strand a timeout or amplify work |
| Stale cancellation or renewal cannot affect a replacement | `add`, `renew`, `cancel`, `Sleep::drop` | Open; serial freshness assumed | One request can suppress another's wake |
| The alarm covers the earliest live deadline through additions, moves, resets and removals | `publish`, `first`, `Alarm::update`, `Driver::hasten` | Open; `alarm_loom` models the kernel | An earlier timeout can sleep through a later wait |
| Fire in deadline order, then serial order within a store | `take_due` | Open; ordered tree assumed | Earlier work can starve behind newer work |
| Count occupied stores, retain no cancelled registrations | `add`, `publish`, `cancel`, `take_due` | Open; `timers_loom` checks count visibility | Repeated cancellation can exhaust memory or prevent sleep |
| A deadline beyond the clock range neither panics nor fires early | `time::later`, `after_begin`, `take_due` | Open; `runtime::a_time_without_an_end_is_no_failure` tests a normal clock origin | A huge timeout can panic a worker or expire prematurely |

Verus can check the locked tree transitions with ordered time values. Clock
arithmetic, kernel behavior, mutex and atomic visibility, callback delivery
and eventual service need separate evidence. Shutdown `take_all` deliberately
detaches even future registrations and stops maintaining the count.
