# Shared driver checks

## Verification decision

The selected-driver implementation coalesces inner wakes, prefers the
previous driver, and forwards an unconsumed notification on withdrawal.
The historical wake-all argument cannot justify this behavior. A finite
protocol check against the reviewed Rust statements is feasible without
changing the implementation. Track three live identities, the waiting
set, pending callback deliveries, the selected observer, the last driver
and any in-flight poll. Three identities permit withdrawal followed by
a second handoff, competing drives and re-registration while busy.

Check every reachable state, including arbitrary repetitions. A wake
during a poll must select its driver until the poll finishes. If a
notification remains and a waiter exists, there must be a selected
live observer with a pending delivery. Completion must account for all
registered observers, including any already selected callback.
This bound does not establish arbitrary-clone correctness. Mutex
linearization, reliable callback delivery, eventual service or drop,
normal return from user code and unbounded identity assignment remain
assumptions. The model can guide a later unbounded Verus proof.

## Running the check

Run `python3 scripts/shared-driver.py` from the repository root. It uses
the same normalized body extraction as the future set checks. The
checker compares the relay, registration, drop and publication cuts,
then explores the transitions until there are no unseen states. Three
source controls remove selection, selected-ID clearing and drive.
Three model controls remove driver preference, forwarding on withdrawal
and the terminal batch.

The model uses three distinct IDs available from the start. Not polling
an ID until later represents delayed subscription. Each ID can be
withdrawn once. A poll may be unsolicited. Each selected callback stays
due until a poll or withdrawal, even when another clone takes the drive
first. The terminal check evaluates leave and the waiter drain together
at publication. Interleavings after publication and failures during
delivery are outside this check. This is bounded model checking and a
source comparison, independent of the earlier wake-all proof.

The integration case `shared_turn_survives_merged_aborts_a_self_wake_and_tail_reuse`
in `crates/ritsu/tests/ticket_executor.rs` fills a physical ticket word
with real Shared observers. Successive aborts suppress polling and
transfer the pending turn. The survivor self-wakes inside its poll.
The test counts the exact owner ticks through final publication to a
second observer and then delivers old wakes after slot reuse.
