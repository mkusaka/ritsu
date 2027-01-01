#!/usr/bin/env bash
# Roots for affected selection: proofs/files.rs proofs/recovery_window.rs
# proofs/pool.rs proofs/pool_places.rs proofs/permit_history.rs
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .tools
base=$(mktemp -d .tools/blocking.XXXXXXXX)
trap 'rm -rf "$base"' EXIT
tmp=$base/ritsu
mkdir "$tmp"
cp -R crates/ritsu/{src,proofs} "$tmp/"
# Only what the proofs read. A whole copy would open every file of the package.
mkdir "$base/verus-memory"
cp -R crates/verus-memory/{src,proofs} "$base/verus-memory/"
reject() {
    local source=$1 root=$2 module=$3 routine=$4 before=$5 after=$6 reason=$7
    python3 scripts/mutate.py "crates/ritsu/src/$source" "$tmp/src/$source" "$before" "$after"
    local scope=(--verify-only-module "$module")
    if [[ $module == root ]]; then scope=(--verify-root); fi
    if "${VERUS:-.tools/verus-x86-linux/verus}" "$tmp/proofs/$root.rs" "${scope[@]}" \
        --verify-function "$routine" >"$tmp/log" 2>&1 || ! grep -Fq "$reason" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected $routine: $before -> $after ($reason)"
    cp "crates/ritsu/src/$source" "$tmp/src/$source"
}
reject file_access.rs files file_access access \
    'Transfer::Cancelled(buffer) => (buffer, Err(interrupted()))' 'Transfer::Cancelled(buffer) => (buffer, Ok(0))' 'postcondition not satisfied'
reject file_access.rs files file_access access \
    'read(context, buffer, len)' 'read(context, buffer, 0)' 'Call to non-static function fails to satisfy `callee.requires(args)`'
reject uring/recovery_steps.rs recovery_window recovery_steps disconnect \
    'abandon(entry.reply.take());' 'abandon(entry.reply.take()); batch[i] = None;' 'invariant not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps _VERUS_VERIFIED_reap \
    'retire_prefix(slots, confirmed, release)' 'retire_prefix(slots, true, release)' 'postcondition not satisfied'
reject uring/recovery_steps.rs recovery_window recovery_steps _VERUS_VERIFIED_reap \
    'claim_batch(slots, tag, token)' 'claim_batch(slots, tag % 256, token)' 'assertion failed'
reject blocking/locked.rs pool locked 'State::admit' \
    'if self.threads == 0 {' 'if false {' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::next' \
    'timeout_exit(expired, self.queue.len() == 0)' 'expired' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::returned' \
    'self.idle += 1;' 'self.idle += 0;' 'postcondition not satisfied'
reject blocking/locked.rs pool locked 'State::resize' \
    'self.limit = limit;' 'self.limit = 1;' 'invariant not satisfied'
reject primitives/credit_steps.rs pool_places credit_steps give \
    '*free = available;' '*free = 0;' 'postcondition not satisfied'
reject primitives/credit_steps.rs permit_history credit_steps cancel_credit \
    'if transfer {' 'if false {' 'postcondition not satisfied'
reject primitives/credit_steps.rs permit_history credit_steps give \
    'if handoff {' 'if false {' 'postcondition not satisfied'
reject blocking/elastic_steps.rs permit_history steps take_job \
    'queue.pop_front()' 'queue.pop_back()' 'postcondition not satisfied'
reject blocking/elastic_steps.rs permit_history steps route \
    'Class::Resolver => resolver,' 'Class::Resolver => general,' 'postcondition not satisfied'
reject sleeper_steps.rs pool sleeper_steps signal \
    'count > 0' 'false' 'postcondition not satisfied'
# Reproduce the two unlock cuts with a worker-only obligation. No worker
# has yet been selected; the producer is still carrying the notification.
service=../proofs/support/worker_service.rs
reject "$service" pool root unlock_gap \
    'a.wait().parked<1 || a.wait().notice(send).due>0' 'a.wait().parked<1' 'assertion failed'
reject "$service" pool root elastic_gap \
    'a.parked<s.threads || a.notice(next.is_ok()).due>0' 'a.parked<s.threads' 'assertion failed'
reject "$service" pool root fixed_push \
    'refused.is_none() && sleeper_steps::signal(registered)' 'false' 'postcondition not satisfied'
reject "$service" pool root deliver_notice \
    'due:(a.due-1) as nat,..a.wake()' 'due:(a.due-1) as nat,..a' 'postcondition not satisfied'
reject "$service" pool root record_reply \
    'requires log.no_duplicates(),!log.to_set().contains(i),' 'requires log.no_duplicates(),' 'assertion failed'
reject "$service" pool root after_reply \
    'h.running.contains(i),done.contains(i),' 'h.running.contains(i),' 'postcondition not satisfied'
reject "$service" pool root shared_reply \
    'publish(reply,result)' 'Err(result)' 'postcondition not satisfied'
reject "$service" pool root private_reply \
    'settle(reply,result)' '(reply,None,None)' 'postcondition not satisfied'
reject "$service" pool root refused_reply \
    'let _=close(slot);' 'let _=slot;' 'postcondition not satisfied'
# Also break the composition, keeping all individual production contracts true.
reject ../proofs/permit_history.rs permit_history root after_poll \
    'let _=dispose::<J,P,W>(p,Err(d),Ghost(d.grant@.key()),Ghost(s.queue@),Ghost(h));' '' 'postcondition not satisfied'
reject ../proofs/permit_history.rs permit_history root admit_shared \
    'let (source,w)=dispose::<J,P,W>(p,Ok(r),Ghost(a.grant@.key()),Ghost(s.queue@),Ghost(h));' 'let (source,w)=(r.pool,None);' 'postcondition not satisfied'
reject ../proofs/permit_history.rs permit_history root serve_shared \
    'let (source,w)=dispose::<J,P,W>(p,Ok(a),Ghost(a.grant@.key()),Ghost(s.queue@),Ghost(h.pop()));' 'let (source,w)=(a.pool,None);' 'postcondition not satisfied'
reject ../proofs/permit_history.rs permit_history root submit_file \
    'let (source,w)=dispose::<J,P,W>(p,Ok(r),Ghost(a.grant@.key()),Ghost(q@),Ghost(h));' 'let (source,w)=(r.pool,None);' 'postcondition not satisfied'
reject ../proofs/permit_history.rs permit_history root finish_file \
    'if j.lost {' 'if j.cancelled { return false; } if j.lost {' 'postcondition not satisfied'
reject ../proofs/permit_history.rs permit_history root dispatch_file \
    'if shutdown { let _=channel::seal(closed); }' '' 'postcondition not satisfied'
reject blocking/elastic_steps.rs pool_places steps offer_job \
    'queue.push_back(job);' 'queue.push_front(job);' 'postcondition not satisfied'
reject channel_steps.rs pool jobs::channel_steps consume \
    'queue.pop_front()' 'queue.pop_back()' 'postcondition not satisfied'
reject channel_steps.rs pool jobs::channel_steps seal \
    '*closed = true;' '*closed = false;' 'postcondition not satisfied'
reject ../../verus-memory/src/transitions.rs pool transitions publish \
    '*slot = Slot::Full(value);' '*slot = Slot::Closed;' 'postcondition not satisfied'
