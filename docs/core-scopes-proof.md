# New core: scopes, groups and reusable slots

**Expiry is not a join.** `Scope::close` closes configured rooms, not live tasks.
Dropping a scope clone does nothing. `Scope::over` reports the deadline even
if a child is still computing; `overdue` can name it. Dropping a group requests
abort without waiting. Only a successful drain should imply no outstanding
children. A stronger promise for all these exits would require a new API or a
change in behaviour, not a proof annotation.

## Obligations

T = production test, M = bounded schedule check, P = Verus on the named body.
An open row is not established by its tests. Paths refer to
[core source](../crates/ritsu-core-proto/src) and [tests](../crates/ritsu-core-proto/tests).

| Property | Production functions | Evidence today | What a hostile workload could cause if it fails |
| --- | --- | --- | --- |
| No forgotten child across entry, expiry, panic, abort, drop or shutdown | `Spawner::start`, `Limit::{enter,stop,leave}`, `Term::{enter,end,leave}`, `Rest::stop` | Open; M `term_check`, T `scope::tests`, `limit` | Work runs beyond its accounting or escapes cancellation |
| No premature successful group drain; dropped waits keep children | `TaskGroup::{join_next,join_all}`, `JoinSet::join_next`, `Handle::drop` | Open; M `group_check` (ready set), T `groups` | Caller reclaims resources still in use or hangs waiting for a lost child |
| Refusal returns the unpolled future and both places; no limit exceeded or credit stranded | `Scope::{try_spawn,reserve,charge,block}`, `Spawner::spawn_charged`, `Place`, `Permit` and `Charge` drops | Open; T `scopes`, `limit` | One client exhausts another's capacity or bypasses a quota |
| Inherited work shares the right term; cancellation and waiter delivery happen once in order | `Scope::current`, `Limit::stop`, `Term::portion`, `Over::{poll,drop}`, `Rest::finish` | Open; M `term_check`, T `scopes`, `scope_time` | A nested task evades its limit or a waiter never learns of expiry |
| Supervisor terminates a run before restarting | `supervise::add_spawned`, `watch` | Open; T `supervise` | Two runs act on the same resource |
| Exactly one result receiver or disposer, including detached and aborted tasks | `Handle::poll_member`, `JoinSet::add`, `TaskGroup::join_next`, `DetachOnDrop::drop` | Open; P separate [task and ready-set steps](proof-coverage.md#children-of-a-joinset), T `groups` | Lost or duplicated completion, payload retained indefinitely |
| A slab never issues a live index twice | `Slab::{insert,remove,get,has_room}` | Open; T indirect `closing_check` | A stale removal or a new admission displaces another live task |

## Proof boundary

Check the serialized membership and waiter maps, then the concrete free list.
Keep locks, atomics, task destruction, user callbacks, clock and delivery
outside these Verus contracts. Check orders with the production Loom clients;
those schedules cannot establish all interleavings. See [trusted boundaries](tcb.md).
