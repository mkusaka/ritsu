# Native descriptor and worker histories

**Finding:** the GenMC fork registered a script it did not ship. The build now
repairs the CTest inventory before configuration and uses CTest's own parallel
runner. [Smoke 53352578466](https://github.com/mkusaka/ritsu/actions/runs/53352578466)
at `7aefadc6` passed two upstream unit tests on LLVM 23.1.8. The Rust IR cuts
completed 3/3 (`park`) and 2/2 (`seat`) executions under RC11/IMM; both models
rejected the relaxed controls (`stale token` and `stale seat`). The full upstream
suite was not run; its [known spin-fmutex discrepancy](checkers.md#reproduce-the-genmc-checks)
is still open. No runtime defect was established.

## Main baseline: 647cd1af

| Cut | Model-checked | Planted fault | Production evidence |
| --- | --- | --- | --- |
| [Descriptor](../scripts/models/Descriptor.tla) | 20 distinct TLC states; one descriptor, two driver identities, one copied old edge and one successor waiter. A may dispatch the copied edge before or after close, migration, or extraction. A fresh B edge can precede or follow subscription. Only B's edge notifies B's waiter; under fair delivery a ready, subscribed B either gets the call or is extracted. | Dispatch the saved A event to B, where the numeric key can match. TLC rejects the invariant and the eventual valid-edge claim; Apalache rejects the invariant. | [Native handoff](../crates/ritsu-core-proto/src/driver_tests.rs) uses a Unix socket pair and two actual worker threads. It checks A's close notification, `PollState` rebinding, equal numeric keys in different drivers, late dispatch of an injected A batch, an actual kernel edge to B, and removal of both registrations on extraction. Routing that same batch to B fails the exact wake assertion. [Shuttle](../crates/ritsu-core-proto/tests/runtime_shuttle.rs) samples the read/write, shutdown, extraction and cancellation race on simulated queues. |
| [Worker](../scripts/models/Worker.tla) | 21 distinct TLC states; one seat in each of two successive runtimes. Stop races thread entry, running before first park, and first park. Retiring, thread return and reaping are separate; a fresh generation starts after reap, with a new shutdown and no inherited token. Fair entry, wake, retirement, return and join imply reaping after shutdown. | Accept the logical exit report as a join while the thread has not returned. TLC rejects both safety and eventual reaping; Apalache rejects safety. | [Native lifecycle](../crates/ritsu-core-proto/src/runtime/retirement.rs) stops a thread held before `run_worker`, during a poll, and after observing its first park. It holds a TLS destructor after `Exits::leave` to distinguish logical exit from thread teardown, checks that the old spawner stays closed, then drops the runtime and checks the teardown receipt before starting a successor. [Loom](../crates/ritsu-core-proto/tests/runtime_loom.rs) checks startup/park against Drop with a one-preemption bound, no watcher. The existing partial-start fault test still covers failed worker/lookout starts. |

Main shares one event queue within a runtime. Moving a task between its workers
does not re-register the descriptor. The native registration migration here is
between workers of different runtimes: `Io::place_after` follows driver close
on `WouldBlock`, adds a new place, then final extraction takes down the old
and new registrations. Numeric keys are scoped to their driver; the copied
batch keeps that identity. The model abstracts key wrap, failed registration,
and actual kernel delivery/deletion. It assumes one successful registration at B;
it is not a proof of losing no edge across every kind of descriptor or option.

Main cannot respawn an exited worker in a live runtime. Replacement here is a
fresh runtime using the same worker number. A logical exit is only reported after
shutdown has started, so there is no fresh shutdown request from that state in the
model; shutdown is still outstanding through return and reap. This is external,
unbounded shutdown; self-shutdown, deadline/detach, callback or TLS nontermination,
failed OS starts and multiple workers are not part of the model. On macOS,
`JoinHandle::is_finished` was already true with a TLS destructor still held; it
is not a reap receipt.

**Proof boundary:** TLC checked finite safety and fairness-conditional progress;
Apalache checked safety through 12 transitions. The three exported paths per
model (21 descriptor and 28 worker post-states) are checked model histories.
The native and simulator cases independently exercise corresponding production
cuts, not all model paths. No new Rust refinement or executable proof was added.
The [park token and retirement results](core-park-proof.md) still prove their
named cuts only. This work does not prove Rust memory ordering for the whole
lifecycle, OS thread progress, readiness delivery, or elapsed time.

## Rerun on exp/replacement-candidate-3

On the exact candidate, rerun the native descriptor histories on Linux epoll
and macOS kqueue and the Shuttle migration schedule. In the Linux candidate's
shared and owned event-queue arms, check which queue owns a registration and a
copied event, including a late delivery during handoff; the main shared-queue
mapping does not validate the owned queues or active-reader path. Rerun the
native startup/first-park/exit/reap cuts, the startup-failure control, and the
Loom/Shuttle park and shutdown tests against the changed attendance, private
parks (including oversubscription), retirement and join paths. The abstract
checks can be reused if those cuts still implement the same transitions;
otherwise update the mapping and controls before relying on them. Rerun GenMC
`park` and the affected `sites` cuts if their production steps or ordering change.

## Reproduce

```sh
bash scripts/bootstrap.sh --models
TLC_WORKERS=4 python3 scripts/models/check.py --wide Descriptor Worker
cargo +stable test --locked -j4 -p ritsu-core-proto --lib system_model
cargo +stable test --locked -j4 -p ritsu-core-proto --lib a_failed_worker_or_lookout_start_unwinds_the_partial_runtime
cargo +stable test --locked -j4 -p ritsu-core-proto --test runtime_loom shutdown_races_the_first_park
cargo +stable test --locked -j4 -p ritsu-core-proto --test runtime_shuttle poll_state_outlives_the_driver
gh workflow run genmc.yml --ref test/model-gaps
```
