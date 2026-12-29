#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
VERUS="$verus" python3 crates/verus-memory/check-arena.py
mkdir -p .tools
tmp=$(mktemp -d .tools/storage.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i.bak 's/Some(generation + 1)/Some(generation)/' "$tmp/src/storage_steps.rs"
"$verus" crates/verus-memory/proofs/storage.rs
if "$verus" "$tmp/proofs/storage.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out.unwrap() == generation + 1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: reuse must advance the generation.'

# Isolate the count mutation so an earlier generation failure cannot mask it.
cp crates/verus-memory/src/storage_steps.rs "$tmp/src/"
sed -i.bak 's/^    if previous == 1/    if previous == 2/' "$tmp/proofs/support/count_steps.rs"
if "$verus" "$tmp/proofs/storage.rs" >"$tmp/log" 2>&1; then
    echo 'Early reclamation was accepted' >&2
    exit 1
fi
if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'out == if previous == 1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: early final-release right rejected.'

cp crates/verus-memory/proofs/support/strong_steps.rs "$tmp/proofs/support/"
sed -i.bak 's/^    previous == 1$/    previous == 2/' "$tmp/proofs/support/strong_steps.rs"
"$verus" crates/verus-memory/proofs/strong.rs
if "$verus" "$tmp/proofs/strong.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == (previous == 1)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: early physical deallocation rejected.'

cp crates/verus-memory/proofs/support/{count_steps,strong_steps}.rs "$tmp/proofs/support/"
# Forgetting the successor silently strands all later free cells.
sed -i.bak 's/\*free = slot.next.take();/*free = None;/' "$tmp/src/arena_steps.rs"
"$verus" crates/verus-memory/proofs/arena.rs
if "$verus" "$tmp/proofs/arena.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'src/arena_steps.rs' "$tmp/log" || ! grep -Fq 'ensures match *old(free)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: reuse must preserve the free-list tail.'

# The production lookup must use the supplied arena identity.
cp crates/verus-memory/src/arena_steps.rs "$tmp/src/"
python3 scripts/mutate.py crates/verus-memory/src/arena_layout.rs "$tmp/src/arena_layout.rs" \
    'key.arena,' 'self.id,'
if "$verus" "$tmp/proofs/arena_key.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures out == if valid_key(self, key)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a foreign key cannot borrow the local identity.'
# The public Arena borrows must check the owner and return only the selected cell.
arena_access_control() {
    python3 scripts/mutate.py crates/verus-memory/src/arena_layout.rs "$tmp/src/arena_layout.rs" "$1" "$2"
    if "$verus" "$tmp/proofs/arena_key.rs" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Negative control passed: rejected Arena mutation in $1"
}
arena_access_control 'match self.index(key) {
            Some(index) => self.slots[index].value.as_ref()' 'match self.index(Key { arena: self.id, ..key }) {
            Some(index) => self.slots[index].value.as_ref()' 'valid_key(self, key)'
arena_access_control 'self.slots[index].value.as_ref()' 'self.slots[0].value.as_ref()' 'resident(self, key)'
arena_access_control 'self.slots[index].value.as_mut()' 'self.slots[0].value.as_mut()' 'resident(old(self), key)'
arena_access_control 'arena: self.id,' 'arena: 0,' 'ensures inserted(old(self), final(self), value, out)'
arena_access_control 'self.len += 1;' 'self.len += 0;' 'ensures inserted(old(self), final(self), value, out)'
arena_access_control 'self.len -= 1;' 'self.len -= 0;' 'ensures removed_key(old(self), final(self), key, out)'
arena_access_control 'index, &mut self.free);' '0, &mut self.free);' 'ensures removed_key(old(self), final(self), key, out)'
arena_access_control 'free: None,' 'free: Some(0usize),' 'out.free.is_none()'
arena_access_control 'slot.value.as_ref()' 'None' 'ensures out.is_some() == slot.value.is_some()'
cp crates/verus-memory/src/arena_layout.rs "$tmp/src/"

# A successful CAS must make the allocated ID unavailable immediately.
sed -i.bak 's/let \$next = \$id + 1;/let $next = $id;/' "$tmp/src/arena_id.rs"
"$verus" crates/verus-memory/proofs/arena_key.rs
if "$verus" "$tmp/proofs/arena_key.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(perm).value()==id+1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: arena ID allocation must advance.'

cp crates/verus-memory/src/arena_id.rs "$tmp/src/"
sed -i.bak 's/Err(actual) => id = actual/Err(actual) => id = 0/' "$tmp/src/arena_claim.rs"
if "$verus" "$tmp/proofs/arena_key.rs" --verify-root --verify-function claim_identifier >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'arena_claim!(project_claim)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: arena ID retry uses the returned counter.'
cp crates/verus-memory/src/arena_claim.rs "$tmp/src/"

# A stale peak loses the first backing cell.
python3 scripts/mutate.py crates/verus-memory/proofs/admission_progress.rs "$tmp/proofs/admission_progress.rs" \
    'if depth>peak {peak=depth;}' 'if depth<peak {peak=depth;}'
"$verus" crates/verus-memory/proofs/admission_progress.rs
if "$verus" "$tmp/proofs/admission_progress.rs" --verify-root --verify-function peak_usage >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(peak==q.cells.len())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: admission storage accounts for each new peak.'

python3 scripts/mutate.py crates/verus-memory/proofs/admission_progress.rs "$tmp/proofs/admission_progress.rs" \
    'if id==target {' 'if id!=target {'
if "$verus" "$tmp/proofs/admission_progress.rs" --verify-root --verify-function serve_link >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(k==pos)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: service cannot discharge another physical link.'

python3 scripts/mutate.py crates/verus-memory/proofs/admission_progress.rs "$tmp/proofs/admission_progress.rs" \
    'append_job(q,value,movable,Ghost(rest),Ghost(free),Ghost(mobile));' \
    'append_job(q,value,false,Ghost(rest),Ghost(free),Ghost(mobile));'
if "$verus" "$tmp/proofs/admission_progress.rs" --verify-root --verify-function refill_job >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'assert(q.newest==id)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a reused link takes the replacement mobility.'

# The destination may steal only if it has no queued work of either kind.
python3 scripts/mutate.py crates/verus-memory/src/admission_links.rs "$tmp/src/admission_links.rs" \
    'self.len == 0' 'self.movable == 0'
if "$verus" "$tmp/proofs/links.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures out == (self.stored() == 0)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: pinned jobs also make the destination nonempty.'

# Spending a free-list head must initialize that exact existing cell.
python3 scripts/mutate.py crates/verus-memory/src/admission_links.rs "$tmp/src/admission_links.rs" \
    'self.cells[id] = link;' 'self.cells.push(link);'
if "$verus" "$tmp/proofs/links.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures appended' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a recycled index is initialized in place.'

# Removing the final node must repair the tail, including after reuse.
python3 scripts/mutate.py crates/verus-memory/src/admission_links.rs "$tmp/src/admission_links.rs" \
    'self.tail = left;' ''
"$verus" crates/verus-memory/proofs/links.rs
if "$verus" "$tmp/proofs/links.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'ensures detached' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: removing the tail repairs the endpoint.'

# Owner claims must strip the pinned bit from the returned slot ID.
python3 scripts/mutate.py crates/verus-memory/src/packed_steps.rs "$tmp/src/packed_steps.rs" \
    '(word & 127) as u8' '(word & 255) as u8'
"$verus" crates/verus-memory/proofs/packed.rs
if "$verus" "$tmp/proofs/packed.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1 == Some((word & 127) as u8)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: packed pop must strip the affinity bit.'

# Ordinary byte tickets must preserve their high bit.
cp crates/verus-memory/src/packed_steps.rs "$tmp/src/"
python3 scripts/mutate.py crates/verus-memory/src/word_steps.rs "$tmp/src/word_steps.rs" \
    'ticket & 127, ticket >= 128' 'ticket & 127, false'
"$verus" crates/verus-memory/proofs/words.rs
if "$verus" "$tmp/proofs/words.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'stamp(word, ticket)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: inline tickets retain all eight bits.'

# A drained closed word must not ask its consumer to retry.
cp crates/verus-memory/src/word_steps.rs "$tmp/src/"
sed -i.bak 's/8 => Err(RecvError::Closed)/8 => Err(RecvError::Empty)/' "$tmp/src/word_reply.rs"
"$verus" crates/verus-memory/proofs/word_cas.rs
if "$verus" "$tmp/proofs/word_cas.rs" --verify-root --verify-function receive_status >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'Err(RecvError::Closed)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a drained closed word is terminal.'

# A middle steal must keep all pinned tickets below the selected lane.
sed -i.bak 's/(word \& lower)/(word \& 0)/' "$tmp/proofs/support/splice_steps.rs"
if "$verus" "$tmp/proofs/packed.rs" --verify-root --verify-function steal_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'spliced($w,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a steal preserves lower pinned tickets.'

# A different unused lane cannot count as progress by another worker.
cp crates/verus-memory/src/word_reply.rs "$tmp/src/"
cp crates/verus-memory/proofs/support/splice_steps.rs "$tmp/proofs/support/"
sed -i.bak 's/len(b)<=k<7/len(b)<k<7/' "$tmp/proofs/word_cas.rs"
if "$verus" "$tmp/proofs/word_cas.rs" --verify-root --verify-function different >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'a[k]==b[k]' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: unused ticket lanes must remain canonical.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    retry=crates/verus-memory/irc11/retry.rs
    "$IRC11_VERUS" crates/verus-memory/irc11/arena.rs
    if "$IRC11_VERUS" --cfg retry_relaxed_control "$retry" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'xs[j].end.contains(cuts[publish].start)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: failed CAS acquisition retains publication.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    "$IRC11_VERUS" crates/verus-memory/irc11/transport.rs
    cp -r crates/verus-memory/{src,irc11} "$tmp/"
    sed -i.bak 's/Acquire, AcqRel, Acquire/Acquire, AcqRel, Relaxed/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/transport.rs" --verify-root --verify-function retry_sees_publish >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'snapshot_sees_publish(q,first,last' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: weakening the production CAS failure order breaks observation.'
fi

cp crates/verus-memory/proofs/support/splice_steps.rs "$tmp/proofs/support/"
# A priority thief must not pick the newest eligible ticket.
sed -i.bak 's/if oldest { oldest_movable(b) }/if oldest { victim(b) }/' "$tmp/proofs/support/splice_steps.rs"
if "$verus" "$tmp/proofs/packed.rs" --verify-root --verify-function steal_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'selected($b,i,$o)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a priority probe must choose the oldest movable ticket.'

dispatch=crates/ritsu/proofs/steal_dispatch.rs
"$verus" "$dispatch"
if "$verus" "$dispatch" --cfg skip_steal_retag --verify-root --verify-function steal_ready >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.owner==thief' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the stolen reservation belongs to the destination.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    "$IRC11_VERUS" crates/verus-memory/irc11/worker_credits.rs
    dir="$tmp/credits/crates"
    mkdir -p "$dir"/{verus-memory,ritsu/src/runtime,ritsu/proofs,verus-async}
    cp -r crates/verus-memory/{irc11,proofs} "$dir/verus-memory"
    cp -r crates/verus-async/{proofs,src} "$dir/verus-async"
    cp crates/ritsu/proofs/returns.rs "$dir/ritsu/proofs"
    cp crates/ritsu/src/runtime/return_{steps,handshake}.rs "$dir/ritsu/src/runtime"
    sed -i.bak 's/parked_full.swap(true/parked_full.swap(false/' "$dir/ritsu/src/runtime/return_handshake.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_returns.rs" --verify-root --verify-function scan >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq '!ok ==> final(s).action.is_some()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a saturated scanner must leave the return gate armed.'
    cp crates/ritsu/src/runtime/return_handshake.rs "$dir/ritsu/src/runtime"
    sed -i.bak '/service(\&cell,\&mut live/d' "$dir/verus-memory/irc11/worker_returns.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_returns.rs" --verify-root --verify-function repeat >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(live==0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: delayed publication requires another scanner turn.'
    cp crates/verus-memory/irc11/worker_returns.rs "$dir/verus-memory/irc11"
    sed -i.bak '/proof {consume(c,h);}/d' "$dir/verus-memory/irc11/worker_credits.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-root --verify-function return_credit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'balance(final(c),final(s),live)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: publication must consume the unique return right.'
    sed -i.bak 's/\*live += 1;/\*live += 0;/' "$dir/ritsu/src/runtime/return_steps.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-only-module math --verify-function admit_live >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq '*final($x)==*old($x)+1' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a newly accepted job increments the live count.'
    cp crates/ritsu/src/runtime/return_steps.rs "$dir/ritsu/src/runtime"
    cp crates/verus-memory/irc11/worker_credits.rs "$dir/verus-memory/irc11"
    sed -i.bak '/drain(\&cell,\&mut live,Tracked(\&mut s),Tracked(\&mut joined));/d' "$dir/verus-memory/irc11/worker_credits.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-root --verify-function lifecycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.n==0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: terminal credit reconciliation requires a drain.'
fi
