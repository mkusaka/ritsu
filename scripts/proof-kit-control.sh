#!/usr/bin/env bash
# Break one production operation at a time. Require the intended obligation,
# not merely a nonzero exit. Keep the same include graph as the real roots.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
tmp=$(mktemp -d .tools/proof-kit.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
kit=verus-async/proofs
stream=ritsu-tls/src/stream
queue=ritsu/src/primitives
h2=ritsu-http-proto/src/h2/streams
mkdir -p "$tmp/"{verus-async/src,ritsu-http-proto/proofs,"$stream","$queue","$h2"}
mkdir -p "$tmp/$kit/shared" "$tmp/ritsu/proofs/"{support,specs}
cp "crates/$kit"/{tls_poll,acquire_poll,wake_work,lifecycle}.rs "$tmp/$kit/"
cp "crates/$kit"/shared/{poll,work}.rs "$tmp/$kit/shared/"
cp crates/ritsu/proofs/{credit,grant,wait_queue,inline_event,listener}.rs "$tmp/ritsu/proofs/"
cp crates/ritsu/proofs/specs/{tickets,credits}.rs "$tmp/ritsu/proofs/specs/"
cp crates/ritsu/proofs/support/failure.rs "$tmp/ritsu/proofs/support/"
cp crates/ritsu/src/permit_steps.rs "$tmp/ritsu/src/"
cp "crates/$queue"/{wait_steps,grant_steps,credit_steps,reset_steps,listener_steps,inline_event_steps,empty_event,failure_steps}.rs "$tmp/$queue/"
cp "crates/$stream"/{steps,send_slot,output}.rs "$tmp/$stream/"
cp crates/ritsu-http-proto/proofs/h2_streams.rs "$tmp/ritsu-http-proto/proofs/"
cp "crates/$h2"/{input,machine,limits,rules}.rs "$tmp/$h2/"

reject() {
    local name=$1 root=$2 file=$3 old=$4 new=$5 expected=$6
    shift 6
    python3 scripts/mutate.py "crates/$file" "$tmp/$file" "$old" "$new"
    if "$verus" --triggers-mode silent "$tmp/$root" "$@" >"$tmp/log" 2>&1 ||
       ! grep -Eq 'error: (postcondition not satisfied|assertion failed)' "$tmp/log" ||
       ! grep -Fq "$expected" "$tmp/log"; then
        echo "Wrong result: $name" >&2
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $name: $expected"
    cp "crates/$file" "$tmp/$file"
}

tls=$kit/tls_poll.rs
steps=$stream/steps.rs
# One retry is not evidence of emptiness. First check the SAME broken loop
# against a deliberately restricted source, then remove only that restriction.
old=$'if !source.checkpoint_and_push() {\n            return Poll::Pending;'
bug='if !source.checkpoint_and_push() && !source.checkpoint_and_push() { return Poll::Ready(Ok(0));'
python3 scripts/mutate.py "crates/$steps" "$tmp/broken" "$old" "$bug"
sed -e '/uninterp spec fn confirmed/a\
pub(super) uninterp spec fn hits<S>(s:S) -> nat;
' -e '/!out ==> suspension/a\
        hits(*final(self)) == hits(*old(self)) + (if out { 0nat } else { 1nat }), hits(*final(self)) <= 1,
' -e '/^    fn \(take\|deferred\|process\)(/i\
    #[cfg_attr(verus_only, verus_spec(ensures hits(*final(self)) == hits(*old(self))))]
' "$tmp/broken" >"$tmp/$steps"
"$verus" --triggers-mode silent "$tmp/$tls" --verify-only-module steps --verify-function more
echo 'Weak environment accepted the double-interruption bug (one checkpoint interruption at most).'
reject 'second interruption as empty' "$tls" "$steps" "$old" "$bug" 'event(*old(source)' --verify-only-module steps --verify-function more
reject 'waiting as EOF' "$tls" "$steps" 'Poll::Pending => return Poll::Pending,' 'Poll::Pending => return Poll::Ready(Ok(0)),' 'event(*old(source)' --verify-only-module steps --verify-function more
reject 'suspension before registration' "$tls" "$steps" 'if !source.checkpoint_and_push() {' 'if dst.len() == 1 || !source.checkpoint_and_push() {' 'suspension(*final(source))' --verify-only-module steps --verify-function more
# Also exercise the policy independently of the production Pending-to-empty faults.
for use in Reuse Idle End; do
    reject "unknown permits $use" "$tls" "$kit/shared/poll.rs" '|| report == Outcome::Empty' \
        "|| action == Use::$use || report == Outcome::Empty" 'permits(report,action)' --verify-only-module poll --verify-function safety
done
reject 'lost TLS sender loan' "$tls" "$stream/send_slot.rs" 'self.available = held.take();' 'self.available = None;' 'final(self).available == *old(held)' --verify-only-module send_slot --verify-function '*restore'
reject 'retained descriptor registration' "$tls" "$queue/inline_event_steps.rs" 'Some(head.take().unwrap().1)' 'None' 'members(*head,tail@)' --verify-only-module inline_event_steps --verify-function cancel_event
reject 'ignore a budget interruption' "$kit/acquire_poll.rs" "$queue/credit_steps.rs" 'ticket.is_none() && free > 0' 'false' 'due == (ticket.is_none()' --verify-only-module credit_steps --verify-function needs_budget
reject 'missing permit observer' "$kit/acquire_poll.rs" "$queue/credit_steps.rs" 'subscribe(q, next, ticket, wake);' '' 'out.0 == final(ticket).is_none()' --verify-only-module credit_steps --verify-function poll_credit
reject 'stale observer on spurious repoll' "$kit/acquire_poll.rs" "$queue/wait_steps.rs" 'std::mem::swap(old, &mut prior);' '' 'final(map)@ == old(map)@.insert(id, value)' --verify-only-module wait_steps --verify-function refresh
reject 'ignore grant between polls' "$kit/acquire_poll.rs" "$queue/credit_steps.rs" '(true, Some(unused))' '(false, Some(unused))' 'out.0 == final(ticket).is_none()' --verify-only-module credit_steps --verify-function poll_credit
reject 'lost selected permit' "$kit/acquire_poll.rs" "$queue/credit_steps.rs" 'if transfer {' 'if false {' 'final(q)@, *final(free), out.1, coalesce)' --verify-only-module credit_steps --verify-function cancel_credit

root=ritsu-http-proto/proofs/h2_streams.rs
reject 'uncharged PING reply' "$root" "$h2/input.rs" $'self.control()?;\n                    return Ok(Action::Pong(bytes));' 'return Ok(Action::Pong(bytes));' 'step(*old(self)' --verify-only-module input --verify-function '*process'
reject 'uncharged SETTINGS reply' "$root" "$h2/input.rs" $'self.control()?;\n        Ok(Action::Ack)' 'Ok(Action::Ack)' 'step(*old(self)' --verify-only-module input --verify-function '*settings_frame'
reject 'uncharged RST_STREAM' "$root" "$h2/machine.rs" 'self.control()?;' '' 'passive(*old(self)' --verify-root --verify-function '*reject'
reject 'refund without completion' "$root" "$h2/machine.rs" 'self.awaiting.get_or_insert(self.now);' 'self.controls = 0;' 'slots(*final(self)) == slots(*old(self))' --verify-root --verify-function '*settings_written'
reject 'two refunds per completion' "$root" "$h2/machine.rs" 'self.controls -= 1;' 'self.controls -= if self.controls > 1 { 2 } else { 1 };' 'slots(*final(self)) + 1 == slots(*old(self))' --verify-root --verify-function '*control_sent'
reject 'second enqueue without a claim' "$kit/wake_work.rs" verus-async/src/machine.rs '(next, effect, enqueue)' '(next, effect, enqueue || matches!(event, Event::Wake))' 'm.step(states[i]' --verify-root --verify-function wake_bound
