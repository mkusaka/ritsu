#!/usr/bin/env bash
# Run independent protocol controls and the pinned verus-tla experiment.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
root=crates/verus-async
mkdir -p .tools
tmp=$(mktemp -d .tools/temporal.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

# Run the same theorem against the original and a mutation. A parser error
# or an unrelated toolchain failure must never count as a rejected mutation.
"$verus" "$root/proofs/lifecycle.rs"
mkdir -p "$tmp/src" "$tmp/proofs"
cp "$root/proofs/lifecycle.rs" "$tmp/proofs/"
sed '/(State::Running, Event::Wake)/s/(State::Notified, Effect::None)/(State::Running, Effect::None)/' \
    "$root/src/machine.rs" > "$tmp/src/machine.rs"
if "$verus" "$tmp/proofs/lifecycle.rs" > "$tmp/mutant.log" 2>&1; then
    echo 'Wake-dropping mutant was accepted' >&2
    exit 1
fi
if ! grep -q 'postcondition not satisfied' "$tmp/mutant.log" ||
   ! grep -q 'wake_during_poll' "$tmp/mutant.log"; then
    cat "$tmp/mutant.log" >&2
    exit 1
fi
echo 'Negative control passed: dropping an in-poll wake violates wake_during_poll.'
if [[ ${1:-} == --negative-only ]]; then exit 0; fi

revision=ff97d67bd2dd1e3f277dbf182d4c907aa7b0eee8
digest=4029d04ac2ac78bf94dd99a0bea9b98accd77aa80344187c17817f7ac3902864
archive=".tools/verus-tla-$revision.tar.gz"
if ! echo "$digest  $archive" | sha256sum --check --status 2>/dev/null; then
    curl --retry 3 -fsSL "https://codeload.github.com/anvil-verifier/verus-tla/tar.gz/$revision" \
        -o "$tmp/archive.tgz"
    echo "$digest  $tmp/archive.tgz" | sha256sum --check
    mv "$tmp/archive.tgz" "$archive"
fi
mkdir -p "$tmp/upstream"
tar -xzf "$archive" --strip-components=1 -C "$tmp/upstream"
"$verus" --crate-type=lib --crate-name verus_temporal_logic \
    --export "$tmp/tla.vir" --compile --out-dir "$tmp" "$tmp/upstream/src/lib.rs"
"$verus" --extern "verus_temporal_logic=$tmp/libverus_temporal_logic.rlib" \
    --import "verus_temporal_logic=$tmp/tla.vir" "$root/temporal/fifo.rs"
# Serve the newest task instead. The queue function's own contract must fail.
sed 's/tasks.pop_front()/tasks.pop_back()/' crates/ritsu/src/dispatch_steps.rs >"$tmp/dispatch_steps.rs"
sed -e 's|"../../ritsu/src/dispatch_steps.rs"|"dispatch_steps.rs"|' \
    -e "s|\"../../ritsu/|\"$PWD/crates/ritsu/|" -e "s|\"../src/|\"$PWD/$root/src/|" \
    "$root/temporal/fifo.rs" >"$tmp/fifo.rs"
if "$verus" --extern "verus_temporal_logic=$tmp/libverus_temporal_logic.rlib" \
    --import "verus_temporal_logic=$tmp/tla.vir" "$tmp/fifo.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.1 == Some(old(tasks)@[0])' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a task queue that serves the newest wake first.'
"$verus" --extern "verus_temporal_logic=$tmp/libverus_temporal_logic.rlib" \
    --import "verus_temporal_logic=$tmp/tla.vir" "$root/temporal/permit.rs"

registration="$root/temporal/registration.rs"
tla_args=(--extern "verus_temporal_logic=$tmp/libverus_temporal_logic.rlib" --import "verus_temporal_logic=$tmp/tla.vir")
# Keep closed receive cancellation distinct from payload consumption.
sed '/closed_fifo.rs/!s|include!("|include!("'"$PWD/$root/temporal/"'|g' \
    "$root/temporal/permit.rs" >"$tmp/permit.rs"
sed 's/t.items.last is Read || t.items.last is Batch/t.items.last is Cancel || t.items.last is Batch/' \
    "$root/temporal/closed_fifo.rs" >"$tmp/closed_fifo.rs"
if "$verus" "${tla_args[@]}" "$tmp/permit.rs" --verify-only-module projection --verify-function close_descent >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'close_work(s)>0 && close_service()(s,t)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected counting cancellation as consumption of a buffered message.'
"$verus" "${tla_args[@]}" "$registration"
sed -e "s|include!(\"\.\./|include!(\"$PWD/$root/|g" -e 's/Handshake{owed:false,registered:false,in_flight:s.registered,..s}$/s/' "$registration" >"$tmp/bad_registration.rs"
if "$verus" "${tla_args[@]}" "$tmp/bad_registration.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'scheduled()(s,t) ==> cost(t)<cost(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo "Rejected a registered wake that fails to make progress."

# Keep local copies of the two changed bodies. Resolve all remaining
# includes against the same originals verified above.
mkdir -p "$tmp/temporal"
sed '/temporal\/observer.rs/!s|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    "$registration" >"$tmp/temporal/registration.rs"
cp "$root/temporal/observer.rs" "$tmp/temporal/"
sed -e 's|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    -e 's/self.pending.borrow_mut().delete_points_to(token);/let _=token;/' \
    "$root/temporal/observer_history.rs" >"$tmp/temporal/observer_history.rs"
if "$verus" "${tla_args[@]}" "$tmp/temporal/registration.rs" --verify-only-module observer \
    --verify-function '*complete*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'finish()(old(self).phase(token.key()),final(self).phase(token.key()))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a completed observer with a live acknowledgement.'
sed -e 's|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    -e 's/t.input==Input::Acknowledge(k)$/t.input is Acknowledge/' \
    "$root/temporal/observer_history.rs" >"$tmp/temporal/observer_history.rs"
if "$verus" "${tla_args[@]}" "$tmp/temporal/registration.rs" --verify-only-module observer \
    --verify-function generation_progress >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'due(s) && receipt_input(k)(s,t) ==> done(t)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected servicing one observer with an unrelated acknowledgement.'

# Check the actual cancellation and callback completion cuts. A failed
# callback cannot establish readiness without independent recovery.
sed '/temporal\/oneshot_session.rs/!s|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    "$registration" >"$tmp/temporal/registration.rs"
session_control() {
    local function_name=$1 change=$2 expected=$3
    sed "$change" "$root/temporal/oneshot_session.rs" >"$tmp/temporal/oneshot_session.rs"
    if "$verus" "${tla_args[@]}" "$tmp/temporal/registration.rs" --verify-only-module publication \
        --verify-function "*$function_name*" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken one-shot $function_name transition."
}
session_control cancel 's/rx.agree(self.ends.borrow());self.ends.borrow_mut().delete_points_to(rx);/rx.agree(self.ends.borrow());/' \
    'ensures final(self).inv()'
session_control interpretation 's/else if self.failed@ {Cut::Suppressed}/else if self.failed@ {Cut::Ready}/' \
    'self.cut()==Cut::Ready ==>'

session_control budget_poll 's/if metered .*Slot::Empty.*exhausted {/if false {/' \
    'out.0.is_none()=='

# A callback that lost the receiver to a panicking destructor must
# not be counted as successful when the wake returns to the sender.
sed '/temporal\/actor_reply.rs/!s|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    "$registration" >"$tmp/temporal/registration.rs"
sed -e 's|"../../ritsu/src/|"'"$PWD/crates/ritsu/src/"'|g' \
    -e 's/s.finish(Tracked(callback),error.is_none());/s.finish(Tracked(callback),true);/' \
    "$root/temporal/actor_reply.rs" >"$tmp/temporal/actor_reply.rs"
if "$verus" "${tla_args[@]}" "$tmp/temporal/registration.rs" --verify-only-module publication \
    --verify-function withdraw_actor_reply >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 's.edge@.in_flight==error.is_some()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected counting a failed actor callback as a successful wake.'

# Break the production function itself. Its own contract must reject it.
sed '/temporal\/oneshot_steps.rs/!s|include!("\.\./|include!("'"$PWD/$root/"'|g' \
    "$registration" >"$tmp/temporal/registration.rs"
mkdir -p "$tmp/steps"
sed 's|"../../ritsu/src/|"../steps/|' "$root/temporal/oneshot_steps.rs" >"$tmp/temporal/oneshot_steps.rs"
sed 's/claim(waiting)$/None/' crates/ritsu/src/oneshot_steps.rs >"$tmp/steps/oneshot_steps.rs"
if cmp -s crates/ritsu/src/oneshot_steps.rs "$tmp/steps/oneshot_steps.rs"; then
    echo 'The one-shot cleanup moved. Update this control.' >&2
    exit 1
fi
if "$verus" "${tla_args[@]}" "$tmp/temporal/registration.rs" --verify-only-module publication::steps \
    >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(waiting).is_none() && out.2 == Some(next)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a ready one-shot poll that keeps its observer registered.'

# Keep the budget decision and take inside the same critical section.
python3 - <<'PY'
from pathlib import Path

def compact(path):
    source = Path(path).read_text()
    return "".join("".join(line.split("//")[0].split()) for line in source.splitlines())

runtime = compact("crates/ritsu/src/oneshot.rs")
proof = compact("crates/verus-async/temporal/oneshot_session.rs")
guard = "metered&&!matches!(slot,Slot::Empty)&&crate::coop::exhausted()"
critical = (
    "letnext=prepare(cx.waker());letmutstate=shared.lock().unwrap();"
    "let(slot,waiting)=&mut*state;if" + guard + "{drop(state);"
    "retire_committed(Some(next));returncrate::coop::defer(cx);}"
    "let(result,prior,cleanup)=poll_once(slot,waiting,next);drop(state);"
)
assert runtime.count(critical) == 1
unread = (
    "let(response,observer)=retire(slot,waiting);drop(state);"
    "ifletSlot::Full(value)=response{crate::primitives::run_batch(std::iter::once(value),drop);}"
    "crate::primitives::retire_observer(observer);"
)
assert runtime.count(unread) == 1
assert runtime.count("self.poll_with(cx,true,Waker::clone)") == 1
assert runtime.count("self.poll_with(cx,false,Waker::clone)") == 1
guard = guard.replace("(slot,", "(&self.slot,").replace("crate::coop::exhausted()", "exhausted")
assert proof.count("if" + guard + "{") == 1
PY

python3 - <<'PY'
import re
from pathlib import Path

def source(name):
    data = (Path("crates/ritsu/src") / name).read_text()
    return re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", data))

drop = (
    "implDropforRegistry{fndrop(&mutself){"
    "crate::primitives::run_batch(self.slots.iter_mut().filter_map(Option::take),drop);}}"
)
guard = (
    "letfailure=visit_all(items,|item|{"
    "std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run(item)))"
    ".err().map(|payload|(payload,std::thread::panicking()))},"
    "|discard|{let_=crate::blocking::isolated(||drop(discard));},);"
    "ifletSome(payload)=failure{std::panic::resume_unwind(payload);}"
)
if source("executor.rs").count(drop) != 1 or source("primitives.rs").count(guard) != 1:
    raise RuntimeError("review sparse registry traversal and callback isolation")
PY

"$verus" crates/ritsu/proofs/visits.rs
mkdir -p "$tmp/visits/proofs/shared" "$tmp/visits/proofs/support" "$tmp/visits/src/primitives"
cp crates/ritsu/proofs/visits.rs "$tmp/visits/proofs/"
cp crates/ritsu/proofs/shared/visits.rs "$tmp/visits/proofs/shared/"
cp crates/ritsu/proofs/support/failure.rs "$tmp/visits/proofs/support/"
cp crates/ritsu/src/primitives/failure_steps.rs "$tmp/visits/src/primitives/"
sed 's/dispose(later);/();/' crates/ritsu/src/primitives/visit_steps.rs \
    >"$tmp/visits/src/primitives/visit_steps.rs"
if "$verus" "$tmp/visits/proofs/visits.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq '$dispose.ensures((f,),())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a callback loop that skips secondary panic disposal.'

cp crates/ritsu/src/primitives/visit_steps.rs "$tmp/visits/src/primitives/"
python3 scripts/mutate.py crates/ritsu/proofs/visits.rs "$tmp/visits/proofs/visits.rs" \
    'if let Some(job)=item {jobs.push(job);}' 'if let Some(job)=item {let _lost=job;}'
if "$verus" "$tmp/visits/proofs/visits.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(jobs@==occupied' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing an occupied registry slot before cleanup.'

recovery="$root/temporal/recovery.rs"
"$verus" "${tla_args[@]}" "$recovery"
sed -e "s|include!(\"../../ritsu/|include!(\"$PWD/crates/ritsu/|" \
    -e 's/claim_completion(slot,id,token)/None/' "$recovery" >"$tmp/bad_recovery.rs"
if "$verus" "${tla_args[@]}" "$tmp/bad_recovery.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.is_some() <==> ahead==0' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected consuming a terminal data CQE without retiring the slot."

if "$verus" "${tla_args[@]}" --cfg early_window_control --verify-root --verify-function project_disconnected_scan "$recovery" >"$tmp/window" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/window" ||
    ! grep -Fq 'assert(retired==ready)' "$tmp/window"; then
    cat "$tmp/window" >&2
    exit 1
fi
echo 'Rejected releasing a raw write one CQ window before its witness.'

"$verus" "${tla_args[@]}" "$root/temporal/blocking.rs"
"$verus" "${tla_args[@]}" "$root/temporal/driver.rs"
"$verus" "${tla_args[@]}" "$root/temporal/drain.rs"
# Preserve sibling includes and replace only the writer input or commit.
sed -e '/include!("writer_physical.rs")/!s|include!("|include!("'"$PWD/$root/temporal/"'|g' \
    "$root/temporal/drain.rs" >"$tmp/physical_drain.rs"
cp "$root/temporal/role_progress.rs" "$tmp/"
writer_control() {
    local name=$1 old=$2 new=$3 expected=$4
    python3 scripts/mutate.py "$root/temporal/writer_physical.rs" "$tmp/writer_physical.rs" "$old" "$new"
    if "$verus" "${tla_args[@]}" "$tmp/physical_drain.rs" --verify-root --verify-function "$name" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken writer $name transition."
}
writer_control drain_descent 'responsible(s)==Task::Done ||' \
    't.last==Operation::Other || responsible(s)==Task::Done ||' \
    'scheduled()(s,t) && outstanding(s)>0'
writer_control reserve_cut $'m.writer=reserve(&mut m.slot,m.refs);\n}' $'m.writer=None;\n}' \
    'drain_step()(s,DrainState{lock:*final(m),last:Operation::Reserve'
writer_control repoll_cut $'m.writer=reserve(&mut m.slot,m.refs);\n    m.writer.is_some()' false \
    'drain_step()(s,DrainState{lock:*final(m),last:Operation::Repoll'
writer_control settled '+(if s.callback.is_some() {1nat}else{0nat})' '+0nat' \
    '(outstanding(s)==0)==writer_settled()(s)'
writer_control admission_descent 'WriterDuty::Holder=>t.event==GateEvent::Release,' \
    'WriterDuty::Holder=>true,' 'service_writer()(s,t) && session_work(s)>0'
writer_control peer_cancel 'm.withdraw_gate(id)' '(None,None)' \
    'project(*old(m),*final(m),key,GateEvent::Cancel(id))'

"$verus" "${tla_args[@]}" "$root/temporal/transfer.rs"
"$verus" "${tla_args[@]}" "$root/temporal/ownership.rs"
"$verus" "${tla_args[@]}" "$root/temporal/listener.rs"
# Keep the actual queue and callback operations in the mutant.
sed -e '/include!("listener_handles.rs")/!s|include!("|include!("'"$PWD/$root/temporal/"'|g' \
    "$root/temporal/listener.rs" >"$tmp/listener.rs"
listener_control() {
    local name=$1 change=$2 expected=$3
    sed -e 's|include!("|include!("'"$PWD/$root/temporal/"'|g' -e "$change" \
        "$root/temporal/listener_handles.rs" >"$tmp/listener_handles.rs"
    if "$verus" "${tla_args[@]}" "$tmp/listener.rs" --verify-root --verify-function "$name" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken listener $name transition."
}
listener_control service_descent 's/Responsible::Callback=>t.last is Return,/Responsible::Callback=>true,/' \
    'event_input()(s,t) && service_work(s)>0'
listener_control dispatch_cut 's/last:ServiceInput::Visit(out.1.is_some())/last:ServiceInput::Visit(false)/' \
    'service_next()(s,Service{last:ServiceInput::Visit(false)'
listener_control withdrawal_descent 's/^        t.batch==s.batch$/        true/' \
    '!pending(s.ticket) ==> t.batch==s.batch'
listener_control withdraw_and_drain 's/let (retired,batch)=if before {/let (retired,batch)=if !before {/' \
    'out.0==(if before'
listener_control refresh_and_retire 's/finish_one(old,unwinding,isolated,ordinary)/finish_one(old,false,isolated,ordinary)/' \
    'unwinding ==> out.1.is_none()'
listener_control withdraw_and_retire 's/(outcome,Ghost(returned))/(outcome,Ghost(mid))/' \
    'pending(s.ticket) ==> resolved()(out.1@)'

# Validate the same poll-to-pop edge with a missing allocation transfer.
mkdir -p "$tmp/credits"
cp "$root/temporal/"{service,ownership}.rs "$tmp/credits/"
sed -i "s|../../ritsu/|$PWD/crates/ritsu/|g" "$tmp/credits/ownership.rs"
sed -e "s|../../ritsu/|$PWD/crates/ritsu/|g" \
    -e 's/(Some(storage::take(entries)),displaced)/(None,displaced)/' \
    "$root/temporal/loans.rs" >"$tmp/credits/loans.rs"
if "$verus" "${tla_args[@]}" "$tmp/credits/ownership.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.0.is_some()==!old(q)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a selected waiter that never receives the cached allocation'
"$verus" "${tla_args[@]}" "$root/temporal/parker.rs"

# Weaken the production operation while keeping the checked wrapper
# contracts unchanged. The iRC11 visibility controls run separately.
mkdir -p "$tmp/parker"
sed '/park_atomic.rs/!s|include!("|include!("'"$PWD/$root/temporal/"'|g' \
    "$root/temporal/parker.rs" >"$tmp/parker/parker.rs"
sed 's|../../ritsu/src/primitives/park_atomic.rs|weak_word.rs|' \
    "$root/temporal/park_atomic.rs" >"$tmp/parker/park_atomic.rs"
for operation in claim waiting finish advertise; do
    sed "/fn $operation(word)/s/Ordering::[A-Za-z]*/Ordering::Relaxed/" \
        crates/ritsu/src/primitives/park_atomic.rs >"$tmp/parker/weak_word.rs"
    if "$verus" "${tla_args[@]}" "$tmp/parker/parker.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
        ! grep -Fq "fn $operation(word)" "$tmp/log" ||
        ! grep -Fq 'Ordering::Relaxed' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected relaxed ordering for Parker $operation."
done

sed '/park_cycles.rs/!s|include!("|include!("'"$PWD/$root/temporal/"'|g' \
    "$root/temporal/parker.rs" >"$tmp/parker/parker.rs"
sed 's/debt:s.debt \&\& k!=self.generation@/debt:false/' \
    "$root/temporal/park_cycles.rs" >"$tmp/parker/park_cycles.rs"
if "$verus" "${tla_args[@]}" "$tmp/parker/parker.rs" --verify-root --verify-function '*deliver*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(self).signal==old(self).signal' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected stale notification clearing a newer wake obligation.'
sed 's/Stage::Sleeping=>t.event==Tick::Deliver(g) ||/Stage::Sleeping=>t.event==Tick::Publish ||/' \
    "$root/temporal/park_cycles.rs" >"$tmp/parker/park_cycles.rs"
if "$verus" "${tla_args[@]}" "$tmp/parker/parker.rs" --verify-root --verify-function advance_cycle >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'scheduled_at(g,Stage::Sleeping)(s,t) ==> awaiting' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a coalesced release counted as resumption.'

"$verus" "${tla_args[@]}" "$root/temporal/retirement.rs"
"$verus" "${tla_args[@]}" "$root/temporal/edge.rs"
"$verus" "${tla_args[@]}" "$root/temporal/cancellation.rs"
"$verus" "${tla_args[@]}" "$root/temporal/cursor.rs"
"$verus" "${tla_args[@]}" "$root/temporal/repoll.rs"
if "$verus" "${tla_args[@]}" --cfg unbounded_pending_control --verify-root --verify-function pending_reduces "$root/temporal/runnable.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures task_rank(t)<task_rank(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a Pending return that preserves its entire bound'
"$verus" "${tla_args[@]}" "$root/temporal/deadline.rs"

mkdir -p "$tmp/clock/src/io" "$tmp/clock/proofs"
cp crates/ritsu/proofs/deadline.rs "$tmp/clock/proofs/"
cp crates/ritsu/src/io/deadline_steps.rs "$tmp/clock/src/io/"
sed 's/Some(v)=>Some(Ok(v))/Some(v)=>if expired {Some(Err(error))} else {Some(Ok(v))}/' \
    crates/ritsu/src/io/race_steps.rs >"$tmp/clock/src/io/race_steps.rs"
if "$verus" "$tmp/clock/proofs/deadline.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'race_steps!(checked_race)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a timer taking precedence over a ready value'
"$verus" "${tla_args[@]}" "$root/temporal/join_set.rs"
"$verus" "${tla_args[@]}" "$root/temporal/stall.rs"

cp crates/ritsu/src/io/race_steps.rs "$tmp/clock/src/io/"
cp crates/ritsu/proofs/clock_owner.rs "$tmp/clock/proofs/"
sed 's/if empty \&\& !on_worker/if !on_worker/' crates/ritsu/src/io/clock_owner.rs >"$tmp/clock/src/io/clock_owner.rs"
if "$verus" "$tmp/clock/proofs/clock_owner.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures if $e' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected shutdown with live timer registrations'

if "$verus" "${tla_args[@]}" --cfg stuck_predecessor_control --verify-root --verify-function decrease "$root/temporal/repoll.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'driver(n)(s,t) ==> bounded' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a stuck FIFO predecessor'

if "$verus" "${tla_args[@]}" --cfg repeat_turn_control --verify-root --verify-function service_step "$root/temporal/repoll.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'round_action(n)(s,t) ==> by_turn' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected service that repeats a turn indefinitely'

sed -e "s|include!(\"../../ritsu/|include!(\"$PWD/crates/ritsu/|" \
    -e 's/retire_prefix(slots,true,dispose)/retire_prefix(slots,false,dispose)/' "$recovery" >"$tmp/skipped_drain.rs"
if "$verus" "${tla_args[@]}" "$tmp/skipped_drain.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(slots)@[(id%256) as int].is_none() <==> ahead==0' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected retaining a flight after observing its terminal drain."

"$verus" "${tla_args[@]}" "$root/temporal/victim_service.rs"
if "$verus" "${tla_args[@]}" --cfg skip_priority_control --verify-root --verify-function descent "$root/temporal/idle_scan.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'pass(peer)(s,t) ==> rank(peer,t)<rank(peer,s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping a priority scan under available service.'
if "$verus" "${tla_args[@]}" --cfg lost_visit_control --verify-root --verify-function advancing "$root/temporal/victim_service.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 's.visits>0 ==> effort(t)<effort(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a worker pass that loses a visit.'

if "$verus" "${tla_args[@]}" --cfg count_invalid_control --verify-root --verify-function active_turn "$root/temporal/stall.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
   ! grep -Fq '*active+i==before' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected counting an invalid CQE as batch progress.'

if "$verus" "${tla_args[@]}" --cfg erase_frozen_control --verify-root --verify-function through_freeze "$root/temporal/stall.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'after==0 <==> *final(active)==0' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected discarding outstanding ownership at timeout.'

if "$verus" "${tla_args[@]}" --cfg reopen_exit_control --verify-root --verify-function drain_phase "$root/temporal/retirement.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'wf1(model,drain_next(),drain_turn()' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected reopening owner service after handoff to retirement.'

cp crates/ritsu/proofs/connect.rs "$tmp/clock/proofs/"
mkdir -p "$tmp/clock/proofs/shared"
cp crates/ritsu/proofs/shared/attempt.rs "$tmp/clock/proofs/shared/"
sed 's/result.is_err()/result.is_ok()/' crates/ritsu/src/io/connect_steps.rs >"$tmp/clock/src/io/connect_steps.rs"
if "$verus" "$tmp/clock/proofs/connect.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out==Some($r) && *final($i)==*old($i)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected retrying a successful connection.'
"$verus" "${tla_args[@]}" "$root/temporal/connect.rs"
if "$verus" "${tla_args[@]}" --cfg reset_due_control --verify-root --verify-function account "$root/temporal/connect.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures budget(t)<=budget(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected resetting an expired attempt without advancing.'

"$verus" "${tla_args[@]}" "$root/temporal/probe.rs"
if "$verus" "${tla_args[@]}" --cfg same_probe_control --verify-root --verify-function decreases_on_attempt "$root/temporal/probe.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures rank(t)<rank(s)<=13' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected billing a repeated worker snapshot as service.'

"$verus" "${tla_args[@]}" "$root/temporal/tour.rs"
if "$verus" "${tla_args[@]}" --cfg stuck_cursor_control --verify-root --verify-function advance_tour "$root/temporal/tour.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures turns(t)<turns(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a sparse worker scan that never advances.'
shared_driver="$root/temporal/shared_driver.rs"
"$verus" "${tla_args[@]}" "$shared_driver"
if "$verus" "${tla_args[@]}" --cfg replenish_selected_control --verify-root --verify-function service_reduces "$shared_driver" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'score(t)<score(s)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected forwarding a selected turn without retiring its observer.'

future_service="$root/temporal/future_service.rs"
"$verus" "${tla_args[@]}" "$future_service"
if "$verus" "${tla_args[@]}" --cfg defer_tail_control --verify-root --verify-function '*defer' "$future_service" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(self).ready@==old(self).logical()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a deferred child restored behind a later publication.'
for control in poll_removed_control:child_step skip_transfer_control:relay_step; do
    anchor="proof fn ${control#*:}("
    if [[ $control == skip_transfer_control:* ]]; then anchor='&&& relay_ok(t)'; fi
    if "$verus" "${tla_args[@]}" --cfg "${control%:*}" --verify-root --verify-function "${control#*:}" "$future_service" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$anchor" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
done
echo "Rejected repolling a removed child and dropping a selected shared notification."

"$verus" "${tla_args[@]}" "$root/temporal/worker_idle.rs"
if "$verus" "${tla_args[@]}" --cfg ignore_visit_control --verify-root --verify-function work_descent "$root/temporal/worker_service.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures work_rank(t)<work_rank(s)' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a worker transition that discards a visit.'

# Single-observer cleanup must use the isolated adapter during an unwind.
printf 'mod finish_steps;\nfn main() {}\n' >"$tmp/finish.rs"
sed 's/^    if unwinding {/    if !unwinding {/' crates/ritsu/src/primitives/finish_steps.rs >"$tmp/finish_steps.rs"
if "$verus" "$tmp/finish.rs" --verify-only-module finish_steps \
    --verify-function finish_one >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures if unwinding { guarded.ensures' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected invoking an unguarded observer during unwind.'

# A queued refresh can repeat forever without handing off the guard.
if "$verus" "${tla_args[@]}" "$root/temporal/permit.rs" --cfg queued_repoll_control \
    --verify-only-module mutex_projection --verify-function '*decreases_on_service*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'serviced()(s,t) && obligation(s)>0 ==> obligation(t)<obligation(s)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected treating a queued mutex repoll as release service.'
# Cancellation cannot consume an observer already owned by a dispatcher.
if "$verus" "${tla_args[@]}" "$root/temporal/permit.rs" --cfg clear_withdrawal_debt \
    --verify-only-module mutex_projection --verify-function '*withdraw_target*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(t.debt==s.debt)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
if "$verus" "${tla_args[@]}" "$root/temporal/permit.rs" --cfg clear_withdrawal_debt \
    --verify-only-module credit_projection --verify-function '*withdrawal_frame*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'withdrawn(before,q,old,forward).debt==before.debt' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected clearing a pending callback when a selected waiter withdraws.'
if "$verus" "${tla_args[@]}" --cfg stale_cycle_control --verify-root --verify-function recurring_descent "$root/temporal/worker_turn.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'turn_rank(s,goal)>0 ==> turn_rank(t,goal)<turn_rank(s,goal),' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected a worker cycle that loses an epoch.'
if "$verus" "${tla_args[@]}" --cfg resume_after_stop_control --verify-root --verify-function epoch_ceiling "$root/temporal/worker_stop.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures valid_cycle(t),t.epoch<=cut,' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected resuming after terminal stop.'
if "$verus" "${tla_args[@]}" --cfg skip_post_control --verify-root --verify-function stage "$root/temporal/worker_resolution.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'dispatch(local_rank(s,goal),s.work.tour.words)==publisher(s),' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected skipping publisher service.'

# Only the selected predecessor can consume its pending reservation.
if "$verus" "${tla_args[@]}" "$root/temporal/permit.rs" --cfg wrong_predecessor_control \
    --verify-only-module mutex_projection --verify-function '*work_step*' >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(t.call==Call::Observe(i) || t.call==Call::Cancel(i))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected crediting a queued poll for a predecessor reservation.'
if "$verus" "${tla_args[@]}" --cfg drive_parked_control --verify-root --verify-function idle_disabled "$root/temporal/worker_idle.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures !enabled(active_role(true))(s),!enabled(active_role(false))(s),' "$tmp/log"; then
    cat "$tmp/log"
    exit 1
fi
echo 'Rejected charging dormant work to active service.'

"$verus" "${tla_args[@]}" "$root/temporal/group.rs"
if "$verus" "${tla_args[@]}" --cfg keep_group_due_control --verify-root --verify-function pay_group "$root/temporal/group.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(t.due.len()+1==s.due.len())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected retaining a TaskGroup obligation after returning its reservation.'
if "$verus" "${tla_args[@]}" --cfg hand_off_abandoned_control --verify-root --verify-function abandon_join_all "$root/temporal/group.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(prefix.1@==items@)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected handing a cancelled join_all prefix to an absent caller.'

"$verus" "${tla_args[@]}" "$root/temporal/vacancy.rs"
if "$verus" "${tla_args[@]}" --cfg repeat_detached_control --verify-root --verify-function pay "$root/temporal/vacancy.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'debt(t)+1==debt(s)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected leaving an issued callback in the shutdown batch.'
if "$verus" "${tla_args[@]}" --cfg lost_forward_control --verify-root --verify-function relay_decreases "$root/temporal/vacancy.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'remaining(t)<remaining(s)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected losing the capacity notification when a selected waiter leaves.'

# A buffered output still occupies capacity. Only terminal child events
# and delivery can discharge the admitted prefix.
ordered="$root/temporal/ordered.rs"
"$verus" "${tla_args[@]}" "$ordered"
for change in overcharge_output idle_child_control; do
    if "$verus" "${tla_args[@]}" --cfg "$change" --verify-root --verify-function descent "$ordered" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'backlog(t)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected ordered prefix mutation $change"
done

# Protect the last reserved unit and require an actual poll by its owner.
fair_queue="$root/temporal/fair_queue.rs"
"$verus" "${tla_args[@]}" "$fair_queue"
for change in steal_overdue ignore_retry forget_selection skip_reservation; do
    if "$verus" "${tla_args[@]}" --cfg "$change" --verify-root --verify-function descent "$fair_queue" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'remaining(t)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected fair queue mutation $change"
done

if "$verus" "${tla_args[@]}" --cfg admit_target_cancellation --verify-root --verify-function crossing "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'terminal(persistent)(s,t)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected treating a cancelled ticket as a successful grant"
if "$verus" "${tla_args[@]}" --cfg swap_refresh_control --verify-root --verify-function pending_session "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.0==wake,out.1==replacement' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected exchanging the retired and cancelled observers of a refreshed ticket"
if "$verus" "${tla_args[@]}" --cfg repeat_swap_control --verify-root --verify-function window_descent "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(window_rank(t)<window_rank(s))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected whole-queue swaps that do not consume interference allowance"
if "$verus" "${tla_args[@]}" --cfg skip_detached_writers --verify-only-module live_offer --verify-function '*dispatch_all*' "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(w@.is_empty())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected dropping the detached writer callbacks after the reader prefix"
if "$verus" "${tla_args[@]}" --cfg leak_secondary_control --verify-only-module live_offer --verify-function '*dispatch_all*' "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(dispose.ensures((discarded.unwrap(),),()))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected dropping secondary panic payloads outside the disposal adapter"
if "$verus" "${tla_args[@]}" --cfg swap_writer_observer_control --verify-only-module live_offer --verify-function '*first_exchange*' "$fair_queue" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(wr[id].value()==writer)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected recording a reader repoll clone as the offering writer"
priority_service="$root/temporal/priority_service.rs"
"$verus" "${tla_args[@]}" "$priority_service"
if "$verus" "${tla_args[@]}" --cfg reset_nonempty_control --verify-root --verify-function descent "$priority_service" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(rank(t)<=rank(s))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Rejected priority overtaking without spending an arrival serial"

# Restore loans.rs after the negative allocation-transfer control. Both
# clients must permit a selected waiter's repoll, even at zero budget.
sed "s|../../ritsu/|$PWD/crates/ritsu/|g" "$root/temporal/loans.rs" >"$tmp/credits/loans.rs"
for change in 's/if empty && needs_budget(.*) {/if empty {/' 's/if empty && needs_budget(.*) {/if false {/'; do
    sed -e "s|../../ritsu/|$PWD/crates/ritsu/|g" -e "$change" \
        "$root/temporal/ownership.rs" >"$tmp/credits/ownership.rs"
    if "$verus" "${tla_args[@]}" --verify-only-module credits "$tmp/credits/ownership.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq 'out.0' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected acquisition budget mutation $change"
done

if "$verus" "${tla_args[@]}" --cfg lose_selection_control --verify-root --verify-function relay_leave "$future_service" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1.is_some()==(s.waiting>0)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected withdrawal that strands a waiting clone of Shared.'

# Both completion (including unwind) and explicit removal must set the
# queued bit permanently. A stale publication can already be in flight.
sed -e 's/let _=self.flag.swap(Tracked(self.right.borrow_mut()),true);//' \
    -e 's|../../ritsu/src/future/shared_steps.rs|../../crates/ritsu/src/future/shared_steps.rs|' \
    -e 's|../../ritsu/proofs/support/future_registry.rs|../../crates/ritsu/proofs/support/future_registry.rs|' \
    "$future_service" >"$tmp/child_retirement.rs"
for method in complete_child remove_child; do
    if "$verus" "${tla_args[@]}" --verify-root --verify-function "*$method*" "$tmp/child_retirement.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'final(self).tracks(final(m))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $method without sealing the queued flag."
done

if "$verus" "${tla_args[@]}" --verify-root --cfg skip_driver_claim_control --verify-function claim_idle "$future_service" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.0.is_some()==s.notified' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected consuming a Shared notification without transferring the child.'
