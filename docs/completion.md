# Simulated completion ownership

The [simulated driver](../crates/ritsu/src/sim.rs) follows the ownership rule of
completion I/O. It serializes calls through exclusive access. A cancellation
race therefore has two possible orders. The table states the intended owner.

| Starting state | Event | Buffer owner after the event |
| --- | --- | --- |
| Prepared | Cancel | Reply with cancellation recorded |
| Prepared | Submit | Driver with an in-flight operation |
| In flight | Cancel | Driver until completion or quiescence |
| In flight | Complete | Reply with the cancellation flag at completion |
| Reply | Cancel or duplicate completion | Same reply |
| Reply | Receive or discard | Caller or disposal path, outside the protocol |
| Prepared or in flight | Quiescent teardown | Disposal path |

A reply includes the value in transit after removal from the map. If the
receiver has closed, the failed send followed by disposal counts as reply
creation followed by release. Reclamation means the protocol relinquished
ownership. A caller may continue to use a received buffer.

## Evidence

There is no proof of this driver. A separate state model existed until
2026-12-27, but nothing tied it to the code, so a change here could not fail
it. The [I/O tests](../crates/ritsu/tests/io.rs) exercise both cancellation
orders. The driver panics when its operation IDs run out, and that path has no
test. The [ring owner](uring.md) has proofs of its own that include production
code. They do not cover the simulator.
