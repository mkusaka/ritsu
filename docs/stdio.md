# Standard input

## Scope

The input buffer is serialized by one mutex. Verus can check its actual
next action from the unread range, terminal result and outstanding-read
bit. It can also check how a completed read partitions results into bytes,
EOF and errors. The source, thread pool and notification implementation
remain separate boundaries. A blocked operating system read can wait
indefinitely.

A reader copies only the selected prefix. With no bytes or terminal
result it submits at most once, then registers interest while still
holding the mutex. Submission failure leaves the flag clear. A pending
reader owns no bytes, so cancelling it removes its observer without
changing the position. A source panic becomes a single error and releases
the in-flight flag. The next request may start a fresh read.

`crates/ritsu/proofs/stdio.rs` verifies the action and result bodies
and composes cancellation with a subsequent delivery. The source check
in `scripts/future-cuts.py` binds those steps to the slice copy, window
advance, submit, registration, publication, unlock and notification.
These checks assume the standard slice copy, pool job admission, Rust
lock exclusion and callback isolation contracts. They do not establish
fair selection among competing readers.
