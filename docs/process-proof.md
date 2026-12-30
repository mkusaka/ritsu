# Child signalling proof

## Feasibility

The handle uses exclusive mutable access. Its nonblocking wait and kill
operations can be checked against arbitrary wait outcomes and a generation
of child identity. Mechanically project the production methods into Verus
with a small checked process stand-in. Successful reap and wait error
must permanently disable signalling. An orphan transfer must remove the
process from the handle before another owner may reap it. Cancellation of
a call to async kill can happen before the first poll or after the
synchronous start operation.

A Unix PID alone is not a capability. This claim requires exclusive
reaping of the child by this handle until ownership transfer and ordinary
zombie retention. An external waitpid or automatic reaping between the
last check and kill could invalidate the PID. Neither the mutable borrow
nor readiness notifications protect against that race. The kernel,
standard library effects, signal disposition and scheduling of a reaper
thread are outside Verus. A pidfd used for readiness does not make a
separate PID-based kill atomic with the check.

## What runs

`bash scripts/check.sh runtime-proofs` runs `scripts/process-proof.py`. It reads
`src/process.rs` and `src/process/orphan.rs` from the ritsu crate.
The projection inlines `running`, expands error propagation, substitutes
opaque status and error representatives, and returns the value moved to
`orphan::adopt` at the tail of Drop. It checks the actual retention
predicate separately and composes it with Drop.

Each process has a fixed identity, an arbitrary pair of wait results
a signal-attempt count and the last named signal attempted. The first wait result covers a direct call,
the second covers the extra check on drop. A signal requires an active
process and a successful pending check. The handle postconditions hold
for arbitrary valid states, even if a check happened earlier. Lost and
Exited are absorbing for both methods. Only pending processes can move
to the reaper and retained orphans keep the same identity and signal
count. The wait stand-in and its environment model the assumptions above.
Child construction, caller cancellation, OS actions, reaper scheduling
and the global vector are outside the proof.

The named signal path checks both `Child::send_signal` and
`Handle::signal`. The lookup is an arbitrary optional signal number.
An invalid lookup returns an error without touching the handle. A valid
lookup must forward that exact number on a pending wait, including when
the attempted system call returns an error. The projection replaces the
specific call using `Pid::from_child(process)` with a checked method on
that process. Rustix validation, PID extraction and kernel delivery are
external. The same exclusive reaping assumption applies to both paths.

The async kill prefix follows `start_kill` through the first iteration
of `wait`, ending at the watcher branch or an earlier return. A failed
start must skip the wait and preserve stdin. A successful start closes
stdin and checks the same child again. The public `try_wait` removes the
watcher on a terminal state and preserves it on a pending check. The
projected return value keeps the status for inspection. An empty status
means control reached watcher handling. This is an internal cut before
registration or suspension. Cancellation before polling has no effects.
The proof does not model compiler-generated async storage, callback
delivery, the continuation after the cut or actual file descriptor close.

The script also rejects skipping the initial kill, keeping a watcher
after exit and removing either fresh wait. Changing the
forwarded number, leaving a lost
child marked Running or retaining an already reaped child fails a
specific verification obligation. Linux integration coverage includes
an externally reaped child before `start_kill`, cancelled waits,
background reaping and kill on drop. Reproduce with

```sh
cargo nextest run -p ritsu --features process --lib --test process -E 'binary(process) | test(/^process::/)'
```

## Pool boundary

The [process-wide worker pools](blocking-proof.md#permit-histories) are
shared between runtimes. They do not own the child handle or schedule
its orphan reaper. Their FIFO service assumption gives no guarantee of
child exit, reaper progress or cleanup at process exit.

## Process groups

`signal_group` and `kill_group` are projected as well. The stand-in for
`signal_led_group` requires an unreaped leader but no preceding wait, because
the group number stays reserved until the leader is reaped. The proof shows
that a group signal never follows an exit or loss known to the handle, does
not reap, and comes first when a handle with `kill_on_drop` is dropped. The
script checks that swapping the group signal and the kill is rejected, since
the kill may reap the leader. That the kernel reserves the number, membership
of the group and the lookup for a lost leader are assumptions. Tests cover a
running leader, a zombie leader with a live descendant and a reaped leader.
