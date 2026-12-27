#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
VERUS="$verus" python3 crates/verus-memory/check-owner.py
mkdir -p .tools
tmp=$(mktemp -d .tools/storage.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/bits \& bits.wrapping_sub(1)/bits/' "$tmp/src/box_steps.rs"
sed -i 's/Some(generation + 1)/Some(generation)/' "$tmp/src/storage_steps.rs"
for model in box_queue storage; do
    "$verus" "crates/verus-memory/proofs/$model.rs"
    if "$verus" "$tmp/proofs/$model.rs" >"$tmp/log" 2>&1; then
        echo "Mutation survived: $model" >&2
        exit 1
    fi
    case "$model" in
        box_queue) expected='choose_slot(bits).1 < bits' ;;
        storage) expected='out.unwrap() == generation + 1' ;;
    esac
    if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Negative control passed for $model: $expected"
done

# Isolate the count mutation so an earlier generation failure cannot mask it.
cp crates/verus-memory/src/storage_steps.rs "$tmp/src/"
sed -i 's/^    if previous == 1/    if previous == 2/' "$tmp/src/count_steps.rs"
if "$verus" "$tmp/proofs/storage.rs" >"$tmp/log" 2>&1; then
    echo 'Early reclamation was accepted' >&2
    exit 1
fi
if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'out == if previous == 1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: early final-release right rejected.'

cp crates/verus-memory/src/strong_steps.rs "$tmp/src/"
sed -i 's/^    previous == 1$/    previous == 2/' "$tmp/src/strong_steps.rs"
"$verus" crates/verus-memory/proofs/strong.rs
if "$verus" "$tmp/proofs/strong.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == (previous == 1)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: early physical deallocation rejected.'

# Loading without clearing would let another consumer reconstruct the box.
cp crates/verus-memory/src/box_steps.rs "$tmp/src/"
sed -i 's/let claimed = box_swap!(take cell,T,sc .*;/let claimed = cell.load(Tracked(\&slot));/' "$tmp/proofs/cell.rs"
"$verus" crates/verus-memory/proofs/cell.rs
if "$verus" "$tmp/proofs/cell.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'duplicate == empty' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: duplicate pointer claim rejected.'

# index_progress imports the remaining index proofs. Verify the full
# chain once, then check the targeted mutations in the temporary copy.
"$verus" crates/verus-memory/proofs/index_progress.rs
# Keep the production mask transition for the affinity-specific check.
cp crates/verus-memory/src/box_steps.rs "$tmp/src/"
sed -i 's/n >= 1 \&\& b\[0\] < 128/n >= 1/' "$tmp/src/index_steps.rs"
if "$verus" "$tmp/proofs/index.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'Some(i) => chosen' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a thief cannot claim a pinned ticket.'

# A losing CAS must discard its ticket and recompute from the winner's word.
cp crates/verus-memory/src/index_steps.rs "$tmp/src/"
sed -i 's/Err(actual) => Err(actual)/Err(_actual) => Ok($response)/' "$tmp/src/commit.rs"
if "$verus" "$tmp/proofs/index_atomic.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'encoded(after)==perm.value()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a failed CAS cannot expose its candidate.'

# A candidate selected before close cannot authorize a write after the seal.
cp crates/verus-memory/src/commit.rs "$tmp/src/"
sed -i 's/Err(winner) => Err(winner)/Err(_winner) => Ok(Some($id))/' "$tmp/src/commit.rs"
if "$verus" "$tmp/proofs/transport_close.rs" --verify-root --verify-function rejected_reservation >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'Err(old(bits).value())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a stale reservation cannot grant a sealed credit.'

# Omitting the final release strands a credit even after a successful drain.
cp crates/verus-memory/src/commit.rs "$tmp/src/"
sed -i '/^    release_slot(/d' "$tmp/proofs/index_lifetime.rs"
if "$verus" "$tmp/proofs/index_lifetime.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'free_bit(bits.value(),i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the last slot credit must be restored.'

# A load leaves stale pointer state in a cell the mask already marks free.
cp crates/verus-memory/proofs/index_lifetime.rs "$tmp/proofs/"
sed -i 's/let p=box_swap!(take q.cells\[id as usize\],T,sc .*;/let p=q.cells[id as usize].load(Tracked(\&cell));/' "$tmp/proofs/index_history.rs"
if "$verus" "$tmp/proofs/index_history.rs" --verify-root --verify-function extract >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'correct_cell(q,r,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: every released slot must be empty.'

# Rejection after placement also needs an empty cell before reuse.
cp crates/verus-memory/proofs/index_history.rs "$tmp/proofs/"
sed -i 's/let reclaimed=box_swap!(take q.cells\[id as usize\],T,sc .*;/let reclaimed=q.cells[id as usize].load(Tracked(\&cell));/' "$tmp/proofs/index_history.rs"
if "$verus" "$tmp/proofs/index_history.rs" --verify-root --verify-function insert >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'correct_cell(q,r,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: rollback cannot return a box while leaving its pointer in the slot.'

# A producer cannot publish a credit whose staged pointer is absent.
cp crates/verus-memory/proofs/index_history.rs "$tmp/proofs/"
sed -i 's/box_swap!(put q.cells\[id as usize\],p,sc /box_swap!(put q.cells[id as usize],core::ptr::null_mut::<T>(),sc /' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function store_step >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'bound(q,r,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a staged slot requires its owned pointer.'

# A dispatch that never serves its live slot is insufficient for drain.
cp crates/verus-memory/proofs/index_overlap.rs "$tmp/proofs/"
sed -i 's/Some(k) => k<7 .*/Some(k) => k<7,/' "$tmp/proofs/support/slot_progress.rs"
if "$verus" "$tmp/proofs/index_progress.rs" --verify-root --verify-function finish >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'at(r,j+1)<at(r,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a dispatch without service cannot imply drain.'

# Advance by exactly one, including when the last physical cell wraps.
cp crates/verus-memory/src/storage_steps.rs "$tmp/src/"
sed -i 's/physical(\*head, 1, slots.len())/physical(*head, 0, slots.len())/' "$tmp/src/ring_steps.rs"
"$verus" crates/verus-memory/proofs/ring.rs
if "$verus" "$tmp/proofs/ring.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'src/ring_steps.rs' "$tmp/log" ||
    ! grep -Fq 'ensures if *old(len) == 0' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: dequeue must advance the ring head.'

# Reusing the previous hole would overwrite the element just moved.
cp crates/verus-memory/src/ring_steps.rs "$tmp/src/"
sed -i 's/hole = next;//' "$tmp/src/erase_steps.rs"
"$verus" crates/verus-memory/proofs/erase.rs
if "$verus" "$tmp/proofs/erase.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
    ! grep -Fq 'mut hole' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the movable gap must follow the shifted job.'

# Forgetting the successor silently strands all later free cells.
sed -i 's/\*free = slot.next.take();/*free = None;/' "$tmp/src/arena_steps.rs"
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
sed -i 's/let \$next = \$id + 1;/let $next = $id;/' "$tmp/src/arena_id.rs"
"$verus" crates/verus-memory/proofs/arena_key.rs
if "$verus" "$tmp/proofs/arena_key.rs" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'final(perm).value()==id+1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: arena ID allocation must advance.'

cp crates/verus-memory/src/arena_id.rs "$tmp/src/"
sed -i 's/Err(actual) => id = actual/Err(actual) => id = 0/' "$tmp/src/arena_claim.rs"
if "$verus" "$tmp/proofs/arena_key.rs" --verify-root --verify-function claim_identifier >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'arena_claim!(project_claim)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: arena ID retry uses the returned counter.'
cp crates/verus-memory/src/arena_claim.rs "$tmp/src/"

# Skip final group release in the retirement-first branch. The arena
# must reject the premature attempt to consume the cleanup authority.
cp crates/verus-memory/src/{arena_id,count_steps,strong_steps}.rs "$tmp/src/"
sed -i 's/^        lease_group(\&counter,Tracked(\&mut groups),lease,key,trace)$/        Some(key)/' "$tmp/proofs/slab.rs"
"$verus" crates/verus-memory/proofs/slab.rs
if "$verus" "$tmp/proofs/slab.rs" --verify-root --verify-function retire_entry >"$tmp/log" 2>&1 ||
    ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'g.count.value()==0' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: outstanding lease groups prevent reclamation.'

# Retrying forever with the same stale count need not make progress.
cp crates/verus-memory/proofs/slab.rs "$tmp/proofs/"
sed -i 's/\&\& (r.attempt)(j).unwrap().1==count(r,i),/,/' "$tmp/proofs/slab_progress.rs"
"$verus" crates/verus-memory/proofs/slab_progress.rs
if "$verus" "$tmp/proofs/slab_progress.rs" --verify-root --verify-function complete >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'count(r,retry+1)<count(r,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: group retries must refresh the observed count.'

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

# Ignoring the current head changes FIFO order after wrapped growth.
sed -i 's/let from = physical(head, i, source.len());/let from = i;/' "$tmp/src/grow_steps.rs"
"$verus" crates/verus-memory/proofs/grow.rs
if "$verus" "$tmp/proofs/grow.rs" --multiple-errors 4 >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'fn grow_and_push<T>' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: growth must respect wrapped FIFO order.'

cp crates/verus-memory/src/grow_steps.rs "$tmp/src/"
sed -i 's/Some(4usize)/Some(0usize)/' "$tmp/src/grow_steps.rs"
if "$verus" "$tmp/proofs/grow.rs" --verify-root --verify-function capacity_for >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'src/grow_steps.rs' "$tmp/log" ||
   ! grep -Fq 'out.unwrap() > n' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: empty growth must allocate at least one seat.'
cp crates/verus-memory/src/grow_steps.rs "$tmp/src/"

# Owner claims must strip the pinned bit from the returned slot ID.
sed -i 's/word \& 127/word \& 255/' "$tmp/src/packed_steps.rs"
"$verus" crates/verus-memory/proofs/packed.rs
if "$verus" "$tmp/proofs/packed.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1==Some(($u&127) as u8)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: packed pop must strip the affinity bit.'

# Ordinary byte tickets must preserve their high bit.
cp crates/verus-memory/src/packed_steps.rs "$tmp/src/"
sed -i 's/ticket >= 128/false/' "$tmp/src/word_steps.rs"
"$verus" crates/verus-memory/proofs/words.rs
if "$verus" "$tmp/proofs/words.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'stamp($w,$t)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: inline tickets retain all eight bits.'

# A drained closed word must not ask its consumer to retry.
cp crates/verus-memory/src/word_steps.rs "$tmp/src/"
sed -i 's/8 => Err(RecvError::Closed)/8 => Err(RecvError::Empty)/' "$tmp/src/word_reply.rs"
"$verus" crates/verus-memory/proofs/word_cas.rs
if "$verus" "$tmp/proofs/word_cas.rs" --verify-root --verify-function receive_status >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'Err(RecvError::Closed)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a drained closed word is terminal.'

# Two remaining credits include one active owner beside the anchor.
sed -i 's/^    if remaining == 1/    if remaining == 2/' "$tmp/src/weak_steps.rs"
"$verus" crates/verus-memory/proofs/weak.rs
if "$verus" "$tmp/proofs/weak.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures if remaining == 1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a live owner prevents weak detachment.'

# A bypass at two would strand the anchor with zero active owners.
cp crates/verus-memory/src/weak_steps.rs "$tmp/src/"
sed -i 's/^    if previous > 2/    if previous > 1/' "$tmp/src/anchor_steps.rs"
if "$verus" "$tmp/proofs/weak.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures out.is_some() == (previous > 2)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the last owner must close the anchor.'

# A middle steal must keep all pinned tickets below the selected lane.
sed -i 's/(word \& lower)/(word \& 0)/' "$tmp/src/splice_steps.rs"
if "$verus" "$tmp/proofs/packed.rs" --verify-root --verify-function steal_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'spliced($w,i)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a steal preserves lower pinned tickets.'

# A successful claim must install the verified packed replacement.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i '0,/cell.compare_exchange(permission,current,next)/s//cell.compare_exchange(permission,current,current)/' "$tmp/proofs/index_atomic.rs"
if "$verus" "$tmp/proofs/index_atomic.rs" --verify-root --verify-function claim_attempt >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'encoded(after)==perm.value()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a successful CAS must consume the claimed ticket.'

# A losing attempt must retry with the winner's word.
cp crates/verus-memory/proofs/index_atomic.rs "$tmp/proofs/"
"$verus" crates/verus-memory/proofs/index_retry.rs
sed -i 's/\$current = winner;/\$current = 0;/' "$tmp/src/commit.rs"
if "$verus" "$tmp/proofs/index_retry.rs" --verify-root --verify-function claim_until_quiet >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'current==encoded(now)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: every stale claim must refresh its word.'

if "$verus" "$tmp/proofs/transport_close.rs" --verify-root --verify-function sealed_retry >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'seen==bits.value()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: sealed retry must observe the actual winning mask.'

if "$verus" "$tmp/proofs/index_retry.rs" --verify-root --verify-function reserve_until_quiet >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'current==now' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a losing reservation retries with the latest free mask.'

# A different unused lane cannot count as progress by another worker.
cp crates/verus-memory/src/commit.rs "$tmp/src/"
sed -i 's/len(b)<=k<7/len(b)<k<7/' "$tmp/proofs/word_cas.rs"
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
    slab=crates/verus-memory/irc11/slab.rs
    "$IRC11_VERUS" "$slab"
    if "$IRC11_VERUS" --cfg slab_relaxed_control "$slab" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'nodes[destroy].end.contains(observed)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: group retirement transfers the claim view.'
fi

# Consuming a handle must also debit its associated physical allocation.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/let previous=cell.0.fetch_sub(Tracked(\&mut s.count),1);/let previous=cell.0.load(Tracked(\&s.count));/' "$tmp/proofs/strong_linear.rs"
if "$verus" "$tmp/proofs/strong_linear.rs" --verify-root --verify-function release >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'rest@.count.value()+1==s.count.value()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a released handle must debit the physical count.'

# A stale fast CAS must return the original right for slow-path release.
cp crates/verus-memory/proofs/strong_linear.rs "$tmp/proofs/"
sed -i 's/^    Some(h)$/    None/' "$tmp/proofs/weak.rs"
if "$verus" "$tmp/proofs/weak.rs" --verify-root --verify-function fast_linear >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.is_none()==(seen==old(s).count.value()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a stale release must retain its handle.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    "$IRC11_VERUS" crates/verus-memory/irc11/transport.rs
    cp -r crates/verus-memory/{src,irc11} "$tmp/"
    sed -i 's/Acquire, AcqRel, Acquire/Acquire, AcqRel, Relaxed/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/transport.rs" --verify-root --verify-function retry_sees_publish >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'snapshot_sees_publish(q,first,last' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: weakening the production CAS failure order breaks observation.'
fi

# A priority thief must not pick the newest eligible ticket.
sed -i 's/if oldest { oldest_movable(b) }/if oldest { victim(b) }/' "$tmp/src/splice_steps.rs"
if "$verus" "$tmp/proofs/packed.rs" --verify-root --verify-function steal_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'selected($b,i,$o)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a priority probe must choose the oldest movable ticket.'

# Rollback must return both the inline payload and the mask credit.
"$verus" crates/verus-memory/proofs/inline_progress.rs
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i '/release_slot(.*Ghost(b),Ghost(returned));/d' "$tmp/proofs/inline_queue.rs"
if "$verus" "$tmp/proofs/inline_queue.rs" --verify-root --verify-function insert >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ready(final(q))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: inline rollback must restore its mask credit.'

# The public local push must actually request a pinned byte.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/self.0.push(value, true)/self.0.push(value, false)/' "$tmp/src/transport_api.rs"
if "$verus" "$tmp/proofs/inline_progress.rs" --verify-root --verify-function public_offer >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(private==local)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: public local placement must preserve affinity.'

# The checked placement adapter must demand an empty prior slot.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/matches!(\$exchange, Ok(None))/matches!($exchange, Ok(Some(_)))/' "$tmp/src/transport_api.rs"
if "$verus" "$tmp/proofs/inline_queue.rs" --verify-root --verify-function place_held >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(vacant)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: private placement must accept a vacant slot.'

# Once placed, the original value has moved. A failed publication
# cannot return the caller's variable again instead of recovering it.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/Err(\$recover)/Err($value)/' "$tmp/src/transport_close.rs"
if "$verus" "$tmp/proofs/inline_queue.rs" --verify-root --verify-function insert >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 'value' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a private reservation must recover its moved payload.'

# An admission error is a return of ownership, even if the owner
# immediately closes and drains all previously accepted work.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i '/^fn last_offer</,$ s/^            Some(v)$/            None/' "$tmp/proofs/inline_progress.rs"
if "$verus" "$tmp/proofs/inline_progress.rs" --verify-root --verify-function last_offer >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(rejected==Some(value))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: draining the backlog cannot discard a rejected payload.'

# Refreshing the loser before the competing CAS may select another
# ticket. The proof of a failed CAS requires the original snapshot.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i '/^    let other=claim_step/i\    let (seen,_)=observe(q,Tracked(&*r),Tracked(&*l));' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function competing_thieves >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(other.is_err())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the competing CAS is stale only for the original word.'

# Returning a slot consumes its linear lease. The pointer exchange
# must borrow that same lease before the release.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i '/let value = \$take;/ {h;d;}; /let _ = \$release;/ G' "$tmp/src/transport_close.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function competing_thieves >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 'lease' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a boxed slot cannot be returned before extracting its pointer.'

# Losing the original pointer must fail before any borrow or drop.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/^        \$ptr.as_ptr()$/        core::ptr::null_mut()/' "$tmp/src/strong_layout.rs"
if "$verus" "$tmp/proofs/strong_raw.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out==self.ptr.as_ptr()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a projected owner pointer must match its wrapped allocation.'

# A finalizer cannot borrow storage after the deallocation token moved.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/strong_raw.rs
sed -i '/let result=invoke(p,allocation.value,finish/ {h;d;}; /deallocate(p as \*mut u8/ G' "$tmp/proofs/strong_raw.rs"
if "$verus" "$tmp/proofs/strong_raw.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 's.free' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: finalization must precede deallocation.'

# Ticket closure alone permits endless new reservations and rollbacks.
"$verus" crates/verus-memory/proofs/transport_close.rs
sed -i 's/128u8/0u8/' "$tmp/src/transport_close.rs"
if "$verus" "$tmp/proofs/transport_close.rs" --verify-root --verify-function close_both >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'final(bits).value()>=128' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: close must stop new reservations.'

# A key can originate in a pool with more shards.
"$verus" crates/verus-memory/proofs/shard.rs
sed -i 's/^    if index < count/    if index <= count/' "$tmp/src/shard_steps.rs"
if "$verus" "$tmp/proofs/shard.rs" --verify-root --verify-function route >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == if index < count' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: shard lookup rejects the one-past-end index.'

# Full-turn deadlines must use the last available slot.
"$verus" crates/verus-memory/proofs/wheel.rs
sed -i 's/deadline - now > width/deadline - now >= width/' "$tmp/src/wheel_steps.rs"
if "$verus" "$tmp/proofs/wheel.rs" --verify-root --verify-function schedule >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'r.is_some() == admitted(now, deadline, width)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: wheel admits the last tick in the window.'

# A middle cancellation must point its predecessor at the successor.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/wheel_links.rs
sed -i 's/Some((k, next))/Some((k, prev))/' "$tmp/src/wheel_links.rs"
if "$verus" "$tmp/proofs/wheel_links.rs" --verify-root --verify-function detach >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out == (write(prev, next), write(next, prev))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: cancellation preserves the successor.'

# Draining an occupied word must consume one selected bucket per iteration.
"$verus" crates/verus-memory/proofs/wheel_bits.rs
sed -i 's/bits \& (bits - 1)/bits/' "$tmp/src/wheel_bits.rs"
if "$verus" "$tmp/proofs/wheel_bits.rs" --verify-root --verify-function take_low >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'r.1 == (bits & sub(bits, 1u64))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: draining a word decreases the occupancy mask.'

# The same handle cannot authorize two physical decrements.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/strong_bound.rs
sed -i '/auth.delete_points_to(h);/a\        auth.delete_points_to(h);' "$tmp/proofs/strong_bound.rs"
if "$verus" "$tmp/proofs/strong_bound.rs" --verify-root --verify-function consume >"$tmp/log" 2>&1 ||
   ! grep -Fq 'use of moved value: `h`' "$tmp/log" ||
   ! grep -Fq 'auth.delete_points_to(h)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a consumed strong handle cannot authorize another release.'

# A reference borrowed through one handle keeps its fraction until last use.
"$verus" crates/verus-memory/proofs/strong_borrow.rs
sed -i '/let still_live=use_ref(borrowed);/i\    let early=release_share(p,Tracked(last),Tracked(a),finish).unwrap();
s/^    release_share(p,Tracked(last),Tracked(a),finish).unwrap()/    early/' "$tmp/proofs/strong_borrow.rs"
if "$verus" "$tmp/proofs/strong_borrow.rs" --verify-root --verify-function overlap >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0505]' "$tmp/log" ||
   ! grep -Fq 'borrow later used here' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: outstanding borrows prevent final release.'

# Using the pre-decrement count would leave the last anchor still open.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/weak_raw.rs
sed -i 's/let count=saved_count(stored,Tracked(\&owners));/let count=2usize;/' "$tmp/proofs/weak_raw.rs"
if "$verus" "$tmp/proofs/weak_raw.rs" --verify-root --verify-function anchor_lifetime >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(closed.is_none());' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: stale count prevents final detachment.'

# A later successful upgrade makes the pending release nonfinal.
cp -r crates/verus-memory/{src,proofs} "$tmp"
sed -i 's/let observed=saved_count(stored,Tracked(\&owners));/let observed=1usize;/' "$tmp/proofs/index_progress.rs"
if "$verus" "$tmp/proofs/index_progress.rs" --verify-only-module cancelled_weak --verify-function rollback_owner >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(observed==2);' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: an intervening upgrade prevents premature detachment.'

# The raw group finalizer must present the exact generation to removal.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/slab_raw.rs
sed -i 's/\&mut free,token.0,right.unwrap()/\&mut free,token.0,(token.0,token.1,0u64)/' "$tmp/proofs/slab_raw.rs"
if "$verus" "$tmp/proofs/slab_raw.rs" --verify-root --verify-function finalize >"$tmp/log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'let result=reclaim' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: final group release cannot discard the generation.'

# The claim cannot use the arena's already consumed physical node credit.
cp -r crates/verus-memory/{src,proofs} "$tmp"
"$verus" crates/verus-memory/proofs/slab_node.rs
sed -i 's/release_share(p,Tracked(rest),share,/release_share(p,Tracked(rest),slot,/' "$tmp/proofs/slab_node.rs"
if "$verus" "$tmp/proofs/slab_node.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'use of moved value: `slot`' "$tmp/log" ||
   ! grep -Fq 'release_share(p,Tracked(rest),slot,' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: node release requires a separate physical credit.'

# A winning claim needs acquire and both EMPTY and FULL need release.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/atomic_slot.rs
    for order in Acquire Release; do
        sed "s/Ordering::$order/Ordering::Relaxed/" crates/verus-memory/src/atomic_slot_steps.rs >"$tmp/src/atomic_slot_steps.rs"
        if "$IRC11_VERUS" "$tmp/irc11/atomic_slot.rs" --verify-root --verify-function acquire >"$tmp/log" 2>&1 ||
           ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
           ! grep -Fq 'ThreadView::contains_trans(c.end,' "$tmp/log"; then
            cat "$tmp/log" >&2
            exit 1
        fi
        echo "Negative control passed: a slot transfer needs $order."
    done
fi

# Without exclusive ownership a later publication could hide this tag.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/inline.rs
    sed -i 's/ \&\& tag.after.hist().is_max_timestamp(tag.time)//' "$tmp/irc11/inline.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline.rs" --verify-root --verify-function must_win >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(c.op.load_timestamp==tag.time)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: slot observation needs the latest published tag.'
fi

# The publication must follow its own BUSY claim in the thread view.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/inline_history.rs
    sed -i 's/\&\&\& e.to.start.contains(c.end)/\&\&\& true/' "$tmp/irc11/inline_history.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_history.rs" --verify-root --verify-function transition >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'get_timestamp_monotonic(e.to.start,c.end)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: publication follows the claim.'
fi

# A successful producer must move the slot from Reserved to Initialized.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,irc11,proofs} "$tmp/"
    client=mask_end
    for child in mask_bound retry_end ceiling budget repair reclaim single recover roundtrip cycle echo retire progress refuse terminal destroy offer stage dispatch close observe consume release claim publish payload reserve words transfer lease board finish api exec phase history; do
        if ! grep -Fxq "include!(\"inline_${child}.rs\");" "crates/verus-memory/irc11/inline_${client}.rs"; then
            echo "Missing inline proof include from $client to $child" >&2
            exit 1
        fi
        client=$child
    done
    "$IRC11_VERUS" crates/verus-memory/irc11/inline_mask_end.rs
    sed -i '/now.mask.p.get_timestamp(old(vs)@).unwrap()>=s(0).mask.last,/d' "$tmp/irc11/inline_mask_end.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_mask_end.rs" --verify-root --verify-function after_mask_seal >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s(0).mask.last<=ld.timestamp<=now.mask.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/inline_mask_end.rs "$tmp/irc11/"
    echo 'Negative control passed: an open stale read requires an observer behind the seal.'
    sed -i 's/Phase::Reserved=>b==Phase::Initialized,/Phase::Reserved=>b==Phase::Initialized || b==Phase::Free,/' "$tmp/proofs/support/slot_phase.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_phase.rs" --verify-root --verify-function refine >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(resident(b.phase)==e.push)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: claim phases determine the slot tag.'
fi

# Pinned affinity is not a separate slot number.
cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
"$verus" crates/verus-memory/proofs/slot_route.rs
sed -i 's/127u64/255u64/' "$tmp/proofs/support/slot_route.rs"
if "$verus" "$tmp/proofs/slot_route.rs" --verify-root --verify-function route >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(lane_matches(word,k,id))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: pinned tickets retain their slot identity.'
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp crates/verus-memory/proofs/support/slot_route.rs "$tmp/proofs/support/"
    "$IRC11_VERUS" crates/verus-memory/irc11/inline_route.rs
    sed -i 's/i<k<j/i+1<k<j/' "$tmp/proofs/support/history_origin.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_route.rs" --verify-root --verify-function unique >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(present(q[h].previous))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: skipping an intervening cut breaks unique origin.'
fi

# Equality of phase names alone cannot protect the published payload.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/inline_grant.rs
    sed -i 's/p.before\[k+1\]==p.after\[k\]/p.before[k+1].phase==p.after[k].phase/' "$tmp/irc11/inline_grant.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_grant.rs" --verify-root --verify-function same_tag >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'p.q[i].start.contains(p.before[j].tag.end)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a pooled slot retains its publication.'
fi

# Releasing an owner with a live loan would orphan that loan.
cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
"$verus" crates/verus-memory/proofs/strong_progress.rs
sed -i 's/ \&\& clean(x,h) \&\&$/ \&\&/' "$tmp/proofs/support/retirement.rs"
if "$verus" "$tmp/proofs/strong_progress.rs" --verify-root --verify-function account >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(!x.loans.contains((h,pair.1)))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: outstanding loans require a live owner.'
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp crates/verus-memory/proofs/support/retirement.rs "$tmp/proofs/support/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_progress.rs
    sed -i 's/c\[index(c,r,i)\].start.contains(read)/true/' "$tmp/irc11/strong_progress.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_progress.rs" --verify-root --verify-function loan >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(c.last().end,c[a].start,read)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a loan must precede its owner release.'
fi

# The executable weak-atomic drop requires both visibility and storage.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_drop.rs
    sed -i 's/^    {self.ptr}$/    {core::ptr::null_mut()}/' "$tmp/irc11/strong_drop.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_drop.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out==self.ptr,' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_drop.rs "$tmp/irc11/"
    echo 'Negative control passed: a weak release cannot replace the owner pointer.'
    sed -i 's/AcqRel/Release/' "$tmp/src/strong_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_drop.rs" --verify-root --verify-function imported >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(c.end,c.op.store_message_view,c.op.load_message_view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: physical release needs the acquire edge.'
    cp crates/verus-memory/src/strong_orders.rs "$tmp/src/"
    sed -i '/let result=invoke(p,allocation.value,finish/ {h;d;}; /deallocate(p as \*mut u8/ G' "$tmp/irc11/strong_drop.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_drop.rs" --verify-root --verify-function release >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0382]' "$tmp/log" ||
       ! grep -Fq 's.free' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: weak-atomic release keeps storage through finalization.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_create.rs
    sed -i '/let current=use_ref(loan);/ {h;d;}; /assert(\*current==v);/ {H;d;}; /let result=release(p,Tracked(s),Tracked(owner)/ G' "$tmp/irc11/strong_create.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_create.rs" --verify-root --verify-function borrowed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0505]' "$tmp/log" ||
       ! grep -Fq 'let current=use_ref(loan)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: weak-atomic destruction cannot precede a live borrow.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_retry.rs
    sed -i 's/read_cut(\*p,expected,actual,/read_cut(*p,expected,expected,/' "$tmp/irc11/strong_retry.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_retry.rs" --verify-root --verify-function retry_from_load >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(retry::missed(a));' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_retry.rs "$tmp/irc11/"
    echo 'Negative control passed: a failed read must carry the returned value.'
    sed -i 's/misses=misses+1;/misses=misses+2;/' "$tmp/irc11/strong_retry.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_retry.rs" --verify-root --verify-function read_until_match >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
       ! grep -Fq 'first+misses<=at<=last' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_retry.rs "$tmp/irc11/"
    echo 'Negative control passed: each mismatch consumes at least one timestamp.'
    sed -i 's/\$current = winner;/\$current = 0;/' "$tmp/src/commit.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_retry.rs" --verify-root --verify-function miss >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out==a.actual' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: strong retry uses the observed winner.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_lifetime.rs
    sed -i 's/let tracked mut vs=\*remote.tracked_borrow(label);/let tracked mut vs=ViewSeen::new();/' "$tmp/irc11/strong_lifetime.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_lifetime.rs" --verify-root --verify-function lifecycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
       ! grep -Fq 's.seen.contains(remote[j]@)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every issued peer contributes its release view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/forall|i:nat| base<=i<last ==>.*p.hist().get(i)/d' "$tmp/irc11/strong_drop.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_create.rs" --verify-root --verify-function snapshot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(seen>0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: live Relaxed observations need positive historical counts.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_anchor.rs
    sed -i 's/None => false/None => true/' "$tmp/src/anchor_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_anchor.rs" --verify-root --verify-function try_shared_release >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.n+1==old(s).n)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a strong credit cannot be consumed without the anchor CAS.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_detach.rs
    sed -i 's/s.last<=s.count.get_timestamp(old(vs)@).unwrap(),/true,/' "$tmp/irc11/strong_detach.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_detach.rs" --verify-root --verify-function locked_count >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(ld.timestamp==s.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: detachment must follow the local release observation.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_window.rs
    sed -i 's/detach_last(slot,remaining)/detach_last(slot,2)/' "$tmp/irc11/strong_window.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_window.rs" --verify-root --verify-function interleaved >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 's.n>=2' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: retaining a detached payload would leak the last share.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    client=cycle
    for child in takeover concurrent pulse fork fanout observers churn excursion peer owner initialize retire denials reenter clear locked busy guard upgrade collect; do
        if ! grep -Fxq "include!(\"strong_${child}.rs\");" "crates/verus-memory/irc11/strong_${client}.rs"; then
            echo "Missing strong proof include from $client to $child" >&2
            exit 1
        fi
        client=$child
    done
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_cycle.rs
    sed -i '/let ghost detached=view@;/a\    proof {view=ViewSeen::new();}' "$tmp/irc11/strong_collect.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_collect.rs" --verify-root --verify-function collect >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(roots.seen.contains(detached))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: physical anchor retirement must carry payload destruction.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab.rs
    sed -i 's/\$current = winner;/\$current = 0;/' "$tmp/src/commit.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab.rs" --verify-module production >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out==a.actual' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: group release retry takes the actual winner.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab_node.rs
    sed -i 's/DEBIT: Ordering = Ordering::AcqRel/DEBIT: Ordering = Ordering::Release/' "$tmp/src/slab_header.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_node.rs" --verify-root --verify-function debit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'contiguous(c,g.base,g.last,g.n,release_order())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: logical node release must acquire prior views.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab_retire.rs
    sed -i '/let Tracked(rest)=release(raw/i\    proof {view=ViewSeen::new();}' "$tmp/irc11/slab_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_retire.rs" --verify-only-module arena --verify-function remove_and_drain >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest.seen.contains(remover@))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: node removal publishes logical retirement to physical releases.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i -e '/let tracked mut view=\*views.tracked_borrow(me);/a\    let tracked original=view;' -e '/Tracked(updated)/s/Tracked(groups),Tracked(view),Tracked(rights)/Tracked(groups),Tracked(original),Tracked(rights)/' "$tmp/irc11/slab_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_retire.rs" --verify-only-module arena --verify-function final_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'remover@.contains(v)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: slab removal must use the post-CAS view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab_claim.rs
    sed -i '/^            attempt$/i\            if attempt.is_none() {return None;}' "$tmp/irc11/slab_claim.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_claim.rs" --verify-root --verify-function acquire >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'final(s).n==old(s).n' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: group retry keeps its already reserved physical credit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let changed=retire_once(retired);/let changed=true;/' "$tmp/irc11/slab_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_retire.rs" --verify-only-module arena --verify-function unclaimed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ensures *final(retired)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: admission must close before the retirement CAS.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab_progress.rs
    sed -i '/\&\&\& forall|i:nat| #\[trigger\] recorded(c,r,i)/d' "$tmp/irc11/slab_progress.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_progress.rs" --verify-root --verify-function final_group >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(recorded(c,r,k))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every scheduled release needs a logical CAS.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    # All positive clients on this include chain are checked by its root.
    # Fail closed if refactoring ever disconnects a previously covered file.
    client=retry_end
    for child in retry_bound late_push drain_return release_progress drain_claim survivors preserve settle balance bijection final join owned drain retire build destroy deliver rollback push reclaim physical retry vacant poll admit shutdown observe progress reject close cycle dispatch machine take fifo issue \
        reserve word hold split packed board initial ledger route raw; do
        if ! grep -Fxq "include!(\"box_${child}.rs\");" "crates/verus-memory/irc11/box_${client}.rs"; then
            echo "Missing BoxQueue proof include from $client to $child" >&2
            exit 1
        fi
        client=$child
    done
    "$IRC11_VERUS" crates/verus-memory/irc11/box_retry_end.rs
    sed -i '/^    claim(p,Tracked(stored),Ghost(take))/i\    let _duplicate=claim(p,Tracked(stored),Ghost(take));' "$tmp/irc11/box_raw.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_raw.rs" --verify-root --verify-function transfer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0382]' "$tmp/log" ||
       ! grep -Fq 'Tracked(stored)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: iRC11 exchange hands off the raw payload only once.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/box_reuse.rs
    sed -i 's/requires a<b,x==a+1/requires a<=b,x==a+1/' "$tmp/irc11/box_reuse.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_reuse.rs" --verify-root --verify-function distinct >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'x!=b+1' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: box receipts cannot use an exchange from another generation.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/a.after.hist().is_max_timestamp(a.op.load_timestamp+1)/true/' "$tmp/irc11/box_route.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_route.rs" --verify-root --verify-function next_pointer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(b.op.load_timestamp==a.op.load_timestamp+1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: exchange adjacency needs the latest pointer history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/advance(l,\&mut lease,Phase::Claimed,Phase::Returned);/d' "$tmp/irc11/box_ledger.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_ledger.rs" --verify-root --verify-function return_cell >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'checkin(l,lease,Phase::Free)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: returning a cell requires the destructive exchange phase.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if p.addr()==0/if p.addr()!=0/' "$tmp/irc11/box_initial.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_initial.rs" --verify-root --verify-function dispose >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(c.value.is_none())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: teardown must distinguish a live box from null.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/box_mask.rs
    sed -i 's/reserve_mask(fresh)/reserve_mask(bits)/' "$tmp/irc11/box_mask.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_mask.rs" --verify-root --verify-function stop >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out.is_none()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reservation stops after a post-seal observation.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/mask_progress.rs
    sed -i 's/seal.op.load_timestamp+1-a.op.load_timestamp/seal.op.load_timestamp-a.op.load_timestamp/' "$tmp/irc11/mask_progress.rs"
    if "$IRC11_VERUS" "$tmp/irc11/mask_progress.rs" --verify-root --verify-function progress >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'budget(b,seal)<budget(a,seal)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the last open timestamp still allows one retry.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
"$verus" crates/verus-memory/proofs/steal.rs
sed -i 's/if eligible(slots/if !eligible(slots/' "$tmp/src/steal_steps.rs"
if "$verus" "$tmp/proofs/steal.rs" --verify-root --verify-function newest_slot >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'ensures chooses(q,accept,out)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the thief must choose an eligible job.'

cp crates/verus-memory/src/steal_steps.rs "$tmp/src/"
sed -i 's/return Some(i);/return Some(0usize);/' "$tmp/src/steal_steps.rs"
if "$verus" "$tmp/proofs/steal_progress.rs" --verify-root --verify-function ordered_scan >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'observed_scan(replies,out)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: probe history selects the accepted index.'

cp crates/verus-memory/src/steal_steps.rs "$tmp/src/"
sed -i 's|\$index < \$len / 2|$index < $len|' "$tmp/src/steal_steps.rs"
if "$verus" "$tmp/proofs/steal.rs" --verify-root --verify-function remove_choice >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(selected<=*len-1-selected)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: erase cannot select a longer shift.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
"$verus" crates/verus-memory/proofs/steal_progress.rs
sed -i 's/{p-1} else {p}/{p} else {p}/' "$tmp/proofs/support/queue_service.rs"
if "$verus" "$tmp/proofs/steal_progress.rs" --verify-root --verify-function follow >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(0<=n<next.len()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: earlier removals must advance a pending occurrence.'

dispatch=crates/ritsu/proofs/steal_dispatch.rs
"$verus" "$dispatch"
if "$verus" "$dispatch" --cfg skip_steal_retag --verify-root --verify-function steal_ready >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.owner==thief' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the stolen reservation belongs to the destination.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
"$verus" crates/verus-memory/proofs/steal_progress.rs
sed -i 's/physical(\*head, 1, slots.len())/physical(*head, 0, slots.len())/' "$tmp/src/prefix_steps.rs"
if "$verus" "$tmp/proofs/steal.rs" --verify-root --verify-function erase_prefix >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'pos(*$head as int,j,cap)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: prefix removal must advance the head.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let tracked c=b.cells.tracked_remove(id);/a\    let tracked other=b.cells.tracked_remove(id);' "$tmp/irc11/box_board.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_board.rs" --verify-root --verify-function receive >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'let tracked other=b.cells.tracked_remove(id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a physical cell cannot be removed twice.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/b.edges=b.edges.insert(id,Edge::Recycled(r));/b.edges=b.edges.insert(id,Edge::Private);/' "$tmp/irc11/box_board.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_board.rs" --verify-root --verify-function return_private >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'frame(old(b),b,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: private rollback must retain its exact recycle event.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/while i<7/while i<6/' "$tmp/irc11/box_drain.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_drain.rs" --verify-root --verify-function teardown >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(i==7)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: queue destruction must reach the last physical cell.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/if attempt.is_err()/d' "$tmp/irc11/box_packed.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_packed.rs" --verify-root --verify-function advertise >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'announce(b,lease,id,grant)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed ticket CAS cannot publish the raw receipt.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/^    return_cut(bits,id,Ghost(plain(b)),Ghost(phases(s).insert(id,Phase::Returned)))$/    bits/' "$tmp/proofs/support/packed_transport.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_packed.rs" --verify-only-module packed --verify-function return_bit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out==bits | (1u8<<id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the claimed payload must return its mask bit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/checkout(l,id,Phase::Claimed)/checkout(l,id,Phase::Reserved)/' "$tmp/irc11/box_split.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_split.rs" --verify-root --verify-function claim_published >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'checkout(l,id,Phase::Reserved)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a FIFO claim cannot take a free reservation lease.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/raw.body.is_disjoint/d' "$tmp/irc11/box_hold.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_hold.rs" --verify-root --verify-function consume_after_reuse >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'p.addr()!=b.cells[id].last.next.addr()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: live allocations across reuse require disjointness.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/next_pointer(prior.last,put);/d' "$tmp/irc11/box_reserve.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_reserve.rs" --verify-root --verify-function initialize_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'latest(prior.last,put)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: delayed reuse requires the preceding pointer exchange.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/b.edges=b.edges.insert(id,Edge::Aborting);/b.edges=b.edges.insert(id,Edge::Private);/' "$tmp/irc11/box_reject.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_reject.rs" --verify-root --verify-function abort_lease >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'frame(old(b),b,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: rejection must move the private cell into rollback.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/if \$ptr.addr() == 0/if $ptr.addr() != 0/' "$tmp/src/box_extract.rs"
if "$verus" "$tmp/proofs/cell.rs" --verify-root --verify-function retrieve >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(next.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a duplicate exchange cannot reconstruct the box.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/box_peer.rs
    sed -i 's/let reply=index_attempt!(current,next,r,cas);/let reply=Ok(r);/' "$tmp/irc11/box_peer.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_peer.rs" --verify-root --verify-function steal >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Ok(Some(id))=>wins(' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a lost steal cannot authorize detachment.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/a\[k\]!=Phase::Free \&\& b\[k\]!=Phase::Published/b[k]!=Phase::Published/' "$tmp/irc11/box_board.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_progress.rs" --verify-root --verify-function completed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(units(a[k])==units(b[k])+1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: drain progress excludes fresh reservations after sealing.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\$bits, RECLAIM/$bits, MASK_READ/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_word.rs" --verify-root --verify-function set_bits >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend(r,base,last,current)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the executed mask OR requires release ordering.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\$new, RESERVE, MASK_READ/$new, MASK_READ, MASK_READ/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_issue.rs" --verify-root --verify-function issue >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend(c,base,last,current)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reservation cannot weaken its acquire CAS.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\$new, COMMIT, REFRESH/$new, REFRESH, REFRESH/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_fifo.rs" --verify-root --verify-function attempt >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend(c,base,last,actual)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: publication CAS must carry the placement view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/checkout(\&mut b.ledger,id,Phase::Claimed)/checkout(\&mut b.ledger,id,Phase::Reserved)/' "$tmp/irc11/box_take.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_take.rs" --verify-root --verify-function take >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'checkout(&mut b.ledger,id,Phase::Reserved)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a winning pop CAS must receive a published lease.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/s.mask.last=s.mask.last+1;/d' "$tmp/irc11/box_machine.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_machine.rs" --verify-root --verify-function reserve_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend_open(&old(s).mask,&s.mask,s.bits)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reservation advances the machine mask history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/s.fifo.last=s.fifo.last+1;/d' "$tmp/irc11/box_dispatch.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_dispatch.rs" --verify-root --verify-function receive_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'remember(&old(s).fifo,&s.fifo,old(s).word,s.word)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: successful claims advance the FIFO history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/s.bits=s.bits|(1u8<<id);/d' "$tmp/irc11/box_cycle.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_cycle.rs" --verify-root --verify-function release_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend_open(&old(s).mask,&s.mask,s.bits)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: recycle advances the authoritative free mask.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/set_bits(a,seal,/set_bits(a,0,/' "$tmp/irc11/box_close.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_close.rs" --verify-root --verify-function seal_mask >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Eq 'live\(final\(s\)\)|follows\(\*old\(s\),\*final\(s\)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the physical mask must receive the seal bit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/s.bits>=128 ==> t.bits>=128/d' "$tmp/irc11/box_machine.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_progress.rs" --verify-root --verify-function persistent >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'closing(s(i))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: each machine cut must preserve the mask seal.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ready(\&m.b) \&\& archive(\&m.fifo,m.word\[7\]>=8)/ready(\&m.b)/' "$tmp/irc11/box_machine.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_observe.rs" --verify-root --verify-function observe >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(image(s.fifo.p.hist().get(t)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a stale FIFO observation requires a valid history image.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let _ = \$seal;/if first { let _ = $seal; }/' "$tmp/src/transport_close.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_shutdown.rs" --verify-root --verify-function close_once >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Ok(first)=>closing' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a second closer must also complete the mask seal.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/^fn after_loss/,$ s/reserve_slot::<T>(a,bits,/reserve_slot::<T>(a,expected,/' "$tmp/irc11/box_admit.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_admit.rs" --verify-root --verify-function after_loss >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'box_admit.rs' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/box_admit.rs "$tmp/irc11/"
    echo 'Negative control passed: a reservation must retry with the observed mask.'
    sed -i '/m.bits<128 ==> open_mask/d' "$tmp/irc11/box_machine.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_admit.rs" --verify-root --verify-function admit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.mask.p.hist().get(ld.timestamp)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a sealed mask observation needs a persistent history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/assert(packed::idle(before,peer))/assert(packed::idle(old(s).word,peer))/' "$tmp/irc11/box_poll.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_poll.rs" --verify-root --verify-function poll_once >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(packed::idle(old(s).word' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: empty is justified at the observed word only.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,room(\&s.fifo,Some(old(vs)@)),/,/' "$tmp/irc11/box_vacant.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_vacant.rs" --verify-root --verify-function submit_snapshot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.fifo.p.hist().get(t).unwrap().0>>56!=7)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: rejecting stale full images requires the reservation view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if before\[7\]>=8 {return Err/if before[7]>=6 {return Err/' "$tmp/irc11/box_vacant.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_vacant.rs" --verify-root --verify-function submit_once >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'if before[7]>=6' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: six tickets cannot cause private rejection.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/refresh_submit::<T>(expected,actual,/refresh_submit::<T>(expected,expected,/' "$tmp/irc11/box_retry.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_retry.rs" --verify-root --verify-function publication_loss >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'refresh_submit::<T>(expected,expected,' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/box_retry.rs "$tmp/irc11/"
    echo 'Negative control passed: ownership refresh needs the observed FIFO word.'
    sed -i 's/let miss:Result<(),u64>=Err(actual);/let miss:Result<(),u64>=Err(current);/' "$tmp/irc11/box_retry.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_retry.rs" --verify-root --verify-function refreshed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(reply.is_none() && current!=a.expected)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the failed CAS must refresh from the actual reply.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/null_mut::<\$t>()/null_mut::<$t>().with_addr(1)/' "$tmp/src/box_extract.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_physical.rs" --verify-root --verify-function remove_ptr >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'mirror_step(q,&old(s).b,&s.b' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a destructive replacement must leave a null cell.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/previous.addr() == 0/previous.addr() != 0/' "$tmp/src/box_extract.rs"
if "$verus" "$tmp/proofs/cell.rs" --verify-root --verify-function retrieve >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(vacant)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: installation requires an empty predecessor.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/^    consume(ptr,permission)$/i\    let _second=consume(ptr,permission);' "$tmp/irc11/box_reclaim.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_reclaim.rs" --verify-root --verify-function reclaim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0382]' "$tmp/log" ||
       ! grep -Fq 'consume(ptr,permission)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reclamation consumes the returned allocation once.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/AfterRefresh::Contended(winner,lease)/AfterRefresh::Unchanged(lease)/' "$tmp/irc11/box_push.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_push.rs" --verify-root --verify-function retry_push >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'box_push.rs' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/box_push.rs "$tmp/irc11/"
    echo 'Negative control passed: a second contention cannot erase the first mismatch.'
    sed -i '/let ghost placed=\*s;/i\    let _duplicate=consume(b.ptr,b.perm);' "$tmp/irc11/box_push.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_push.rs" --verify-root --verify-function enqueue >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0382]' "$tmp/log" ||
       ! grep -Fq 'consume(b.ptr,b.perm)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a placed box no longer belongs to the producer.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/take.start.contains(old(s).b.cells\[id\].last.end),/d' "$tmp/irc11/box_rollback.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_rollback.rs" --verify-root --verify-function rollback_owned >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'reclaim(q,mask,id,Tracked(p)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: rollback reads the private placement before recycling.'
    cp crates/verus-memory/irc11/box_rollback.rs "$tmp/irc11/"
    sed -i 's/actions\[k\]!=id/actions[k]!=255/' "$tmp/irc11/box_rollback.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_rollback.rs" --verify-root --verify-function delayed_reclaim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'delay(boards,actions,id,token' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: delayed rollback excludes changes to its own slot.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,take.start.contains(d.winner.end),/,/' "$tmp/irc11/box_deliver.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_deliver.rs" --verify-root --verify-function deliver >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'reclaim(q,mask,id,Tracked(p)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: delivery acquires the exact claim before taking the box.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/while cells.len()>0/while cells.len()>1/' "$tmp/irc11/box_destroy.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_destroy.rs" --verify-root --verify-function dispose_empty >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out.2==7' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: teardown consumes all seven cell permissions.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/PAtomicWeakU8::new(127)/PAtomicWeakU8::new(126)/' "$tmp/irc11/box_build.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_build.rs" --verify-root --verify-function create >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'made(&out.0,&out.1@)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: creation starts with all seven credits.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/&&& forall.*fair(r,i)/d' "$tmp/irc11/box_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_retire.rs" --verify-root --verify-function quiescence >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'eventually_empty(r,s)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: retirement depends on service of all outstanding rights.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/raw\[id as usize\]=ptr;/raw[id as usize]=core::ptr::null_mut::<T>();/' "$tmp/irc11/box_owned.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_owned.rs" --verify-root --verify-function extract_all >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
       ! grep -Fq 'raw@[i as int]==current' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: destruction uses the pointer from the matching physical slot.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ \&\& v.contains(msg(\&s.fifo))//' "$tmp/irc11/box_join.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_join.rs" --verify-root --verify-function joined_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(v,msg(&s.fifo),end)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: retirement of published payloads needs visibility of the FIFO frontier.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/seen=mv.join(fv)/seen=mv/' "$tmp/irc11/box_final.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_final.rs" --verify-root --verify-function finish_owned >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(joined(&s,seen@))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the owner must retain both into_inner views.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/^[ ]*balanced(s.bits,/d' "$tmp/irc11/box_balance.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_balance.rs" --verify-root --verify-function dispose_balanced >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(bit(i)(s.bits) || ticket(i)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an outstanding lease prevents disposal from the paired words.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\.is_some()==ticket(i)(w)/.is_some()==>ticket(i)(w)/' "$tmp/proofs/support/terminal_slots.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_bijection.rs" --verify-root --verify-function bijection >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(values[id as int].is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every live lane must have a destructor input.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/forall|i:nat| .*returned_eventually(r,i),/d' "$tmp/irc11/box_settle.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_settle.rs" --verify-root --verify-function settle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(returned_eventually(r,i))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: slot retirement requires progress by checked-out operations.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/s.b.cells==t.b.cells || match k/d' "$tmp/irc11/box_machine.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_preserve.rs" --verify-root --verify-function keep_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(stays(&a.b,&b.b,id))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a shutdown cut cannot replace an unrelated cell.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/^        && forall|j:nat|j<i .*/        \&\& true/' "$tmp/irc11/box_survivors.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_survivors.rs" --verify-root --verify-function outstanding >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert((r.dispatch)(h)!=Some(id))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a claimed publication cannot be counted again at disposal.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\*old(m)==s(i),/closing(*old(m)),/' "$tmp/irc11/box_drain_claim.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_drain_claim.rs" --verify-root --verify-function drain_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'original(r,s,i,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the owner claim must be tied to the actual sealed history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ && follows(mid,b,Some(id))//' "$tmp/irc11/box_reclaim.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_release_progress.rs" --verify-root --verify-function returned_progress >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'one_unit(mid,b,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: return progress requires the free-mask release after detachment.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,d.cell==s(0).b.cells\[id\],/,/' "$tmp/irc11/box_drain_return.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_drain_return.rs" --verify-root --verify-function drain_return >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Some(out)==expected(&s(0).b,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a delivery needs the original allocation receipt.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/closing(\*old(s)),capacity/live(old(s)),capacity/' "$tmp/irc11/box_late_push.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_late_push.rs" --verify-root --verify-function late_placement >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'one_unit(*old(s),*s,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a pending placement decreases shutdown debt only after closure.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/timestamp+j+8/timestamp+j+9/' "$tmp/irc11/box_retry_bound.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_retry_bound.rs" --verify-root --verify-function sealed_losses >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'xs[0].op.load_timestamp+j+9' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the last failure can observe the terminal closed word.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if eligible(i+1) && retry::refresh(xs(i),xs(i+1)) {/if eligible(i+1) {/' "$tmp/proofs/support/retry_suffix.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_retry_end.rs" --verify-root --verify-function last_failure >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'retry::fresh(xs(i),xs(i+1))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed comparison must be refreshed with the actual reply.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,a.start.contains(r.view),/,/' "$tmp/irc11/inline_exec.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_exec.rs" --verify-root --verify-function no_actual_miss >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'r.state.get_timestamp_monotonic(a.start,r.view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: excluding a failed CAS requires the most recent handoff view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Ok(\$taken)=>\$out/Ok($taken)=>None/' "$tmp/irc11/inline_api.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_api.rs" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Ok($taken)=>None' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a successful inline pop cannot report an empty result.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/(state,value,Tracked(v))/(state,None,Tracked(v))/' "$tmp/irc11/inline_finish.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_finish.rs" --verify-root --verify-function finish >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out.1==*r.data.value()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: exclusive finish cannot discard a stored inline value.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/while q.len()<7/while q.len()<6/' "$tmp/irc11/inline_board.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_board.rs" --verify-root --verify-function new_board >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'complete(out.0@,&out.1@)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: all seven inline cells need typed permissions.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/advance(\&mut t.ledger,token,source_phase(push),target_phase(push));/d' "$tmp/irc11/inline_transfer.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_transfer.rs" --verify-root --verify-function transfer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(matches(q@,t,id))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a successful slot exchange must advance its lease.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/127,Tracked(seen)/127,Tracked(ViewSeen::new())/' "$tmp/irc11/inline_words.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_words.rs" --verify-root --verify-function create >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(mv@,seen@,table.seats[i].view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the mask must publish all initial slot views.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\$new, RESERVE, MASK_READ/$new, MASK_READ, MASK_READ/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_reserve.rs" --verify-root --verify-function reserve >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'extend(c,s.mask.base,s.mask.last,s.bits)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an inline reservation must acquire its free-mask publication.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/old(vs)@.contains(old(s).table.seats\[id\].view),/true,/' "$tmp/irc11/inline_payload.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_payload.rs" --verify-root --verify-function payload >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'let result=transfer(&q.slots,id,next' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: inline exchange requires the acquired reservation or claim view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/old(vs)@.contains(old(s).table.seats\[id\].view),/true,/' "$tmp/irc11/inline_publish.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_publish.rs" --verify-root --verify-function publish_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ticket_views(old(s),s,id,c)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the FIFO CAS must publish the initialized inline slot.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/checkout(\&mut s.table.ledger,id,Phase::Claimed)/checkout(\&mut s.table.ledger,id,Phase::Reserved)/' "$tmp/irc11/inline_claim.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_claim.rs" --verify-root --verify-function claim_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'checkout(&mut s.table.ledger,id,Phase::Reserved)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an inline ticket claim cannot mint a new producer reservation.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/old(vs)@.contains(old(s).table.seats\[id\].view),/true,/' "$tmp/irc11/inline_release.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_release.rs" --verify-root --verify-function free_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(w,c.start,s.table.seats[id].view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: recycling must publish the empty inline slot view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/free_slot(q,id,/d' "$tmp/irc11/inline_consume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_consume.rs" --verify-root --verify-function consume_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.table.ledger.auth@[id]==Phase::Free)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: consumption must return the detached slot to the mask.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if t==s.fifo.last {same_fifo(bytes,s.bytes);}/assert(t==s.fifo.last);same_fifo(bytes,s.bytes);/' "$tmp/irc11/inline_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_observe.rs" --verify-root --verify-function observe >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(t==s.fifo.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an inline snapshot can precede the FIFO frontier.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if b\[7\]>=8 {false}/if b[7]>=8 {return Ok(false);}/' "$tmp/irc11/inline_close.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_close.rs" --verify-root --verify-function close_once >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Ok(first)=>first==(old(s).bytes[7]<8)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a second closer cannot leave the inline free mask open.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Err(actual)=>Dispatch::Lost(actual)/Err(_)=>Dispatch::Idle/' "$tmp/irc11/inline_dispatch.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_dispatch.rs" --verify-root --verify-function dispatch >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Dispatch::Idle=>packed::idle' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a lost FIFO comparison is not proof of idle.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Err(actual)=>return (bits,time,Admission::Lost(value,actual))/Err(_)=>return (bits,time,Admission::Unavailable(value))/' "$tmp/irc11/inline_stage.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_stage.rs" --verify-root --verify-function stage >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Admission::Unavailable(x)=>x==value' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: losing reservation CAS cannot report observed exhaustion.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/proof {abort_private(q,id,s,\&mut token);}/d' "$tmp/irc11/inline_offer.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_offer.rs" --verify-root --verify-function offer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'match consume_slot(q,id,Tracked(&mut *s),Tracked(token)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: rollback needs a private claim before extracting the payload.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/values\[id as usize\]=value;/values[id as usize]=None;/' "$tmp/irc11/inline_destroy.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_destroy.rs" --verify-root --verify-function into_values >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied at end of loop body' "$tmp/log" ||
       ! grep -Fq 'values@[i as int]==*seats[i].data.value()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: inline disposal must retain each occupied physical seat.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,forall|i:u8|i<7 ==> #\[trigger\] s.table.ledger.central@.dom().contains(i),/,/' "$tmp/irc11/inline_terminal.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_terminal.rs" --verify-root --verify-function dispose >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.table.ledger.central@.dom().contains(i))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: inline teardown requires return of all outstanding leases.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/next.is_none() ==> old(vs)@.contains(floor(old(s),id)),/d' "$tmp/irc11/inline_payload.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_payload.rs" --verify-root --verify-function payload >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(old(vs)@.contains(floor(old(s),id)))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a reused slot needs its actual removal view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let ghost closed=\*s;/a\    proof {*vs=ViewSeen::new();}' "$tmp/irc11/inline_refuse.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_refuse.rs" --verify-root --verify-function refuse >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(t==closed.mask.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the closer must retain the seal view across a new admission.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,forall|i:nat| #\[trigger\] serves_private(s,i),/,/' "$tmp/irc11/inline_progress.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_progress.rs" --verify-root --verify-function recover >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(serves_private(s,end))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an outstanding private slot requires service before disposal.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/fixed(s,i),last==s(i),/fixed(s,i),/' "$tmp/irc11/inline_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_retire.rs" --verify-root --verify-function retire >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(owned(&last))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: teardown must consume the actual rights of the stabilized state.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/final(s).fifo.p.get_timestamp(final(vs)@)/d' "$tmp/irc11/inline_offer.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_echo.rs" --verify-root --verify-function echo >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(time==posted.fifo.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: publication must carry its FIFO frontier into the next owner observation.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/x==value && cost(final(s))==0/x==value/' "$tmp/irc11/inline_cycle.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_roundtrip.rs" --verify-root --verify-function queue_roundtrip >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'cleared(&q,&s)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: extracting the value is insufficient without proof of slot recycling.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/&& v.contains(floor(s,k)) //' "$tmp/irc11/inline_cycle.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_recover.rs" --verify-root --verify-function recover_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'consume_slot(q,id' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a retained consumer needs the removal frontier before retrying.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/cost(s)==3 && exists/exists/' "$tmp/irc11/inline_single.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_single.rs" --verify-root --verify-function pooled_ticket >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'single(s.table.ledger.auth@,id)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a published ticket alone cannot rule out simultaneous private owners.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/proof {unstage/d' "$tmp/irc11/inline_repair.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_repair.rs" --verify-root --verify-function repair >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'finish_lease(q,k,Tracked(s),Tracked(t)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed offer must transfer the initialized lease before recovery.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ensures out.is_ok(),match out/ensures match out/' "$tmp/irc11/inline_repair.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_budget.rs" --verify-root --verify-function bounded >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(repaired.is_ok())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a single repair requires final extraction success.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/c.start.contains(r.view),valid(c),/valid(c),/' "$tmp/irc11/inline_lease.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_lease.rs" --verify-root --verify-function held_tag >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'c.before.get_timestamp_monotonic(c.start,r.view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a leased swap requires the previous tag view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/),retry::losses(xs,0,j),/),/' "$tmp/irc11/inline_ceiling.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_ceiling.rs" --verify-root --verify-function finite_losses >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'retry::bounded(xs,0,j)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a finite FIFO retry bound requires consecutive refreshed losses.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ && xs(k).points==s(index(k)).fifo.p//' "$tmp/irc11/inline_retry_end.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_retry_end.rs" --verify-root --verify-function end_of_losses >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s(j).fifo.p.hist().contains_timestamp(xs(k).op.load_timestamp))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed CAS must belong to the actual inline FIFO history.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,xs(k).actual<128,/,/' "$tmp/irc11/inline_mask_bound.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_mask_bound.rs" --verify-root --verify-function mask_limit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'xs(k).op.load_timestamp<s(0).mask.last' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: only unsealed observations must precede the closed mask cutoff.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if mask_reply(s,index,xs,last+1) && retry::refresh(xs(last),xs(last+1)) {/if mask_reply(s,index,xs,last+1) {/' "$tmp/irc11/inline_mask_end.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_mask_end.rs" --verify-root --verify-function mask_end >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'retry::fresh(xs(last),xs(last+1))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the final failed mask comparison must use the preceding observed byte.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let rest=release(a,Tracked(current).*/let rest=Tracked(current);/' "$tmp/irc11/strong_upgrade.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_upgrade.rs" --verify-root --verify-function upgrade >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.n==roots.n)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed payload retain must release its provisional anchor.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Ordering::Acquire/Ordering::Relaxed/g' "$tmp/irc11/strong_guard.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_guard.rs" --verify-root --verify-function acquire >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ThreadView::contains_trans(c.end,op.store_message_view,op.load_message_view)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: mutex acquisition must import the protected anchor state.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/unlock::<T>(lock,/d' "$tmp/irc11/strong_locked.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_locked.rs" --verify-root --verify-function locked_upgrade >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(g.stored.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an upgrade must release its anchor guard before returning.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/unlock::<T>(lock,/d' "$tmp/irc11/strong_clear.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_clear.rs" --verify-root --verify-function clear >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(g.stored.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: payload destruction requires the detached gate to be unlocked.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let ghost detached=view@;/a\    proof {view=ViewSeen::new();}' "$tmp/irc11/strong_retire.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_retire.rs" --verify-root --verify-function retire >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest.seen.contains(detached))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: weak observer retirement must inherit the payload release view.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/view=view.join(callback);/d' "$tmp/irc11/strong_reenter.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_reenter.rs" --verify-root --verify-function join_callback >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(view@.contains(observed))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: anchor teardown must carry the nested callback publication.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/PCell::new(entry)/PCell::<Option<(*mut Allocation<T>,Tracked<Share<T>>)>>::new(None)/' "$tmp/irc11/strong_initialize.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_initialize.rs" --verify-root --verify-function initialize >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(permit@.value().is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a fresh anchor must retain its physical payload credit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Ghost(0nat)/Ghost(1nat)/' "$tmp/irc11/strong_cycle.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_cycle.rs" --verify-root --verify-function cycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'retire(owner,anchor,lock,Tracked(gate),Tracked(current)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the reentrant callback must use a surviving physical weak share.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/slot, remaining);/slot, 1);/' "$tmp/src/upgrade_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_peer.rs" --verify-root --verify-function settle_peer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(removed.is_none())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: dropping an upgraded peer cannot detach a still-shared payload.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let final_roots=release(a,.*/let final_roots=Tracked(current);/' "$tmp/irc11/strong_excursion.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_excursion.rs" --verify-root --verify-function excursion >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'restored(&roots,&out.0@)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the peer must return its anchor share after releasing the payload.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/attempts-=1;/attempts-=0;/' "$tmp/irc11/strong_churn.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_churn.rs" --verify-root --verify-function churn >"$tmp/log" 2>&1 ||
       ! grep -Fq 'decreases not satisfied' "$tmp/log" ||
       ! grep -Fq 'while attempts>0' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every guarded upgrade attempt must advance the finite service loop.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let root = .*/let owner = $retain;/;t;s/let owner = .*/let root = $anchor;/' "$tmp/src/upgrade_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_upgrade.rs" --verify-root --verify-function upgrade >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'clone_saved(stored,Tracked(&current)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: upgrading a weak handle reserves the anchor before the payload.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/slot, remaining);/slot, 2);/' "$tmp/src/upgrade_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_clear.rs" --verify-root --verify-function clear >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(result.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a final debit must detach before releasing the mutex.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/busy::<T>(lock,/d' "$tmp/irc11/strong_locked.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_locked.rs" --verify-root --verify-function locked_upgrade >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(g.last==old(g).last+1+contenders)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: finite acquisition losses are counted before the unlock.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/old(payload).n==2,/old(payload).n>=2,/' "$tmp/irc11/strong_clear.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_clear.rs" --verify-root --verify-function last_probe >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(candidate.is_err())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: only a final owner may rely on losing the unlocked release.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/rights.tracked_insert(i,h);/d' "$tmp/irc11/strong_fanout.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_fanout.rs" --verify-root --verify-function fanout >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rights.dom() =~= observers(i+1))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every successful downgrade must supply its own retirement share.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let rest=release(a,.*/let rest=Tracked(current);/' "$tmp/irc11/strong_fork.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_fork.rs" --verify-root --verify-function fork >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.n==roots.n)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a direct clone cannot strand its provisional anchor.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let closed=locked_denied(.*/let closed=true;/' "$tmp/irc11/strong_denials.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_denials.rs" --verify-root --verify-function denials >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(g.last==before+2)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a late denial must acquire and return the observer gate.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let rest=release(a,Tracked(current)/i\    proof {*vs=ViewSeen::new();}' "$tmp/irc11/strong_upgrade.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_upgrade.rs" --verify-root --verify-function upgrade >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.seen.contains(before))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the provisional release must carry the view from the failed payload retain.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let ghost settled=original@;/a\    proof {original=ViewSeen::new();}' "$tmp/irc11/strong_takeover.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_takeover.rs" --verify-root --verify-function takeover >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.seen.contains(settled))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the replaced owner must publish its release view before retiring.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/prior<=old_count.get_timestamp(old(vs)@).unwrap()/true/' "$tmp/irc11/strong_concurrent.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_concurrent.rs" --verify-root --verify-function concurrent_count >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(prior<=ld.timestamp<=pool.last)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the count load must not predate the locked debit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let rest=release(a,.*/let rest=Tracked(current);/' "$tmp/irc11/strong_pulse.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_pulse.rs" --verify-root --verify-function pulse >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.n==roots.n)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a fast release inside the locked interval must retire its anchor.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/strong_resume.rs
    sed -i 's/if let Some(peer)=trial {/if let Some(peer)=trial { if false {/;s/^    assert(active.n==1);/    } assert(active.n==1);/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function retire_measured >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(active.n==1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_resume.rs "$tmp/irc11/"
    echo 'Negative control passed: an acquired measured-retain peer cannot be skipped.'
    sed -i 's/copy,Tracked(\&mut worker)/copy,Tracked(\&mut creator)/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function measured_cycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(granted ==> pool.seen.contains(handoff))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_resume.rs "$tmp/irc11/"
    echo 'Negative control passed: peer retirement must contribute its own view.'
    sed -i 's/let ghost leaving=creator@;/let ghost leaving=worker@;/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function measured_cycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(only.seen.contains(leaving))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_resume.rs "$tmp/irc11/"
    echo 'Negative control passed: the worker must record the actual creator debit.'
    sed -i 's/departed.push(debit)/departed.push(caller@)/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function rotate_many >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(departed[j]==debit)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_resume.rs "$tmp/irc11/"
    echo 'Negative control passed: a receiver cannot impersonate the leaving credit owner.'
    sed -i 's/refreshes=refreshes+misses;/refreshes=refreshes+misses+1;/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function rotate_many >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
       ! grep -Fq 'refreshes+outstanding_refresh(pool.count,pool.last,active@)<=departed.len()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp crates/verus-memory/irc11/strong_resume.rs "$tmp/irc11/"
    echo 'Negative control passed: an offer cannot consume a nonexistent refresh allowance.'
    sed -i 's/if let Some(extra)=fresh {/if let Some(extra)=fresh { if false {/;s/^    assert(live.n==1);/    } assert(live.n==1);/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function finish_retry >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(live.n==1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the credit obtained after a lost retain must retire.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    "$IRC11_VERUS" crates/verus-memory/irc11/worker_rescan.rs
    mkdir -p "$tmp/worker/crates"/{verus-memory,ritsu/src/runtime}
    cp -r crates/verus-memory/{irc11,proofs} "$tmp/worker/crates/verus-memory"
    cp crates/ritsu/src/runtime/rescan_steps.rs "$tmp/worker/crates/ritsu/src/runtime"
    sed -i 's/let result = /let early = $notify; let result = /;s/(result, $notify)/(result, early)/' "$tmp/worker/crates/ritsu/src/runtime/rescan_steps.rs"
    if "$IRC11_VERUS" "$tmp/worker/crates/verus-memory/irc11/worker_rescan.rs" --verify-root --verify-function exchange >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'out.2@==if publish' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a rescan notification must follow the latch swap.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    "$IRC11_VERUS" crates/verus-memory/irc11/worker_credits.rs
    dir="$tmp/credits/crates"
    mkdir -p "$dir"/{verus-memory,ritsu/src/runtime,ritsu/proofs,verus-async}
    cp -r crates/verus-memory/{irc11,proofs} "$dir/verus-memory"
    cp -r crates/verus-async/{proofs,src} "$dir/verus-async"
    cp crates/ritsu/proofs/returns.rs "$dir/ritsu/proofs"
    cp crates/ritsu/src/runtime/return_{steps,handshake}.rs "$dir/ritsu/src/runtime"
    sed -i 's/parked_full.swap(true/parked_full.swap(false/' "$dir/ritsu/src/runtime/return_handshake.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_returns.rs" --verify-root --verify-function scan >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq '!ok ==> final(s).action.is_some()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a saturated scanner must leave the return gate armed.'
    cp crates/ritsu/src/runtime/return_handshake.rs "$dir/ritsu/src/runtime"
    sed -i '/service(\&cell,\&mut live/d' "$dir/verus-memory/irc11/worker_returns.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_returns.rs" --verify-root --verify-function repeat >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(live==0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: delayed publication requires another scanner turn.'
    cp crates/verus-memory/irc11/worker_returns.rs "$dir/verus-memory/irc11"
    sed -i '/proof {consume(c,h);}/d' "$dir/verus-memory/irc11/worker_credits.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-root --verify-function return_credit >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'balance(final(c),final(s),live)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: publication must consume the unique return right.'
    sed -i 's/\*live += 1;/\*live += 0;/' "$dir/ritsu/src/runtime/return_steps.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-only-module math --verify-function admit_live >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq '*final($x)==*old($x)+1' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a newly accepted job increments the live count.'
    cp crates/ritsu/src/runtime/return_steps.rs "$dir/ritsu/src/runtime"
    cp crates/verus-memory/irc11/worker_credits.rs "$dir/verus-memory/irc11"
    sed -i '/drain(\&cell,\&mut live,Tracked(\&mut s),Tracked(\&mut joined));/d' "$dir/verus-memory/irc11/worker_credits.rs"
    if "$IRC11_VERUS" "$dir/verus-memory/irc11/worker_credits.rs" --verify-root --verify-function lifecycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.n==0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: terminal credit reconciliation requires a drain.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\.owners, 1, RELEASE,/.owners, 2, RELEASE,/' "$tmp/src/strong_layout.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_drop.rs" --verify-root --verify-function release >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'contiguous(c,s.base,s.last,s.n,release_order())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: each finalizer attempt debits exactly one owner.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/\$previous, next, RETAIN/\$previous, \$previous, RETAIN/' "$tmp/src/strong_layout.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_create.rs" --verify-root --verify-function retain_observed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'contiguous(c,s.base,s.last,s.n,retain_order())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a successful retain CAS must install the increment.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
"$verus" crates/verus-memory/proofs/strong_interference.rs
sed -i 's/\$current = winner;/\$current = 0;/' "$tmp/src/commit.rs"
if "$verus" "$tmp/proofs/strong_interference.rs" --verify-root --verify-function contended >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(previous==count)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a losing clone must retry with the physical winner.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/,guarded(c.before,t),c.previous<2,/,c.previous<2,/' "$tmp/irc11/inline_exec.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_exec.rs" --verify-root --verify-function latest_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(i==t)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: every earlier claimable tag needs a successor.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/valid(c),c.op.load_timestamp==t,c.next==2,/valid(c),c.op.load_timestamp==t,/' "$tmp/irc11/inline_exec.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_exec.rs" --verify-root --verify-function exclusive >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(other.previous==2)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a held slot must exclude another claim during replacement.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/done.push(rest);/done.push(None);/' "$tmp/irc11/inline_finish.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_finish.rs" --verify-root --verify-function run_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'responses@.to_multiset()' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: destruction must account for every residual payload.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/store(prior_state,Ordering::Release)/store(expected,Ordering::Release)/' "$tmp/src/atomic_slot_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_lease.rs" --verify-root --verify-function execute_held >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'owns($this,final(r))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: mismatched leases restore the observed tag.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/c.order==orders::win(),c.next==2,/c.order==orders::win(),/' "$tmp/irc11/inline_lease.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_lease.rs" --verify-root --verify-function stale_swap >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(i!=t+1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a stale swap can only fill a history gap with BUSY.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/assert(resumed.is_ok());/assert(!resumed.is_ok());/' "$tmp/proofs/strong_interference.rs"
if "$verus" "$tmp/proofs/strong_interference.rs" --verify-root --verify-function count_aba >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(!resumed.is_ok())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a count ABA permits a successful retain.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/&&& forall|i:nat| start<=i<=tip/d' "$tmp/proofs/support/busy_swap.rs"
    if "$IRC11_VERUS" "$tmp/irc11/inline_lease.rs" --verify-root --verify-function block_end >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(tip<tag.time)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: overlapping BUSY swaps cannot leave timestamp holes.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/if let Ok(Some(extra))=trial {/if let Ok(Some(extra))=trial { if false {/;s/^    assert(s.n==1);/    } assert(s.n==1);/' "$tmp/irc11/strong_resume.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_resume.rs" --verify-only-module physical --verify-function close_prefix >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.n==1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: closing a clone prefix retires its minted credit.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/^                    \$retry$/                    $mint/' "$tmp/src/strong_layout.rs"
if "$verus" "$tmp/proofs/strong_borrow.rs" --verify-root --verify-function clone_share >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(previous==seen)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a failed retain cannot enter the mint branch.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/^            Ok(())$/            Err($owner)/' "$tmp/src/anchor_steps.rs"
if "$verus" "$tmp/proofs/weak_raw.rs" --verify-root --verify-function fast >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 'release_handle!' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a spent credit cannot return to the caller.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/AtomicUsize::new(1)/AtomicUsize::new(2)/' "$tmp/src/strong_layout.rs"
if "$verus" "$tmp/proofs/strong_raw.rs" --verify-root --verify-function new_raw >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'out.1@.count.value()==1' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: one new handle supplies only one initial credit.'

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/ptr: \$source.ptr,/ptr: core::ptr::null_mut(),/' "$tmp/src/strong_layout.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_lifetime.rs" --verify-root --verify-function lifecycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(peer.ptr==p)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a fresh share must follow the borrowed pointer.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i '/let Tracked(owner)=root.ownership;/d; /let current=use_ref(loan);/i\    let Tracked(owner)=root.ownership;' "$tmp/irc11/strong_lifetime.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_lifetime.rs" --verify-root --verify-function lifecycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0505]' "$tmp/log" ||
       ! grep -Fq 'root.ownership' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a borrowed handle cannot surrender its own credit.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/let tracked mut prior=\*remote.tracked_borrow(i);/let tracked mut prior=ViewSeen::new();/' "$tmp/irc11/strong_lifetime.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_lifetime.rs" --verify-root --verify-function successor >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest.seen.contains(remote[i]@))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a successor must preserve each predecessor release.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/Err($active) => $locked,/Err($active) => $done,/' "$tmp/src/upgrade_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_peer.rs" --verify-root --verify-function drop_peer >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(live.n==2)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a lost fast release must settle the returned handle.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    sed -i 's/^        \$unlock;$/        let early = $finish; $unlock;/; s/^        \$finish$/        early/' "$tmp/src/upgrade_steps.rs"
    if "$IRC11_VERUS" "$tmp/irc11/strong_clear.rs" --verify-root --verify-function clear >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(g.stored.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the detached destructor must not run before unlock.'
fi

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/consume(p,right)/consume(core::ptr::null_mut(),right)/' "$tmp/proofs/index_history.rs"
if "$verus" "$tmp/proofs/index_history.rs" --verify-root --verify-function reclaim >"$tmp/log" 2>&1 ||
   ! grep -Fq 'precondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'consume(core::ptr::null_mut(),right)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: each drained receipt requires its own pointer.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/consume(old_ptr,prior)/consume(old_ptr,token)/' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function recycle_cell >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 'consume(old_ptr,token)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: recycling does not duplicate the new allocation receipt.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/let claimed=box_swap!(take q.cells.*;/let claimed=q.cells[id as usize].load(Tracked(\&perm));/' "$tmp/proofs/index_history.rs"
if "$verus" "$tmp/proofs/index_history.rs" --verify-root --verify-function dispose_pool >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(perm.value()==core::ptr::null_mut::<T>())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: destruction must remove the pointer before reclaiming it.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/,second,pinned) else/,second,true) else/' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function same_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(encoded(seen)==r.word.value())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: changing affinity prevents equality of recycled words.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/latest,true).unwrap()/latest,false).unwrap()/' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function same_word >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(rejected.is_none())' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a stale thief must respect pinned replacement affinity.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i '/^fn stale_publish</,/^}/ { /release_step(q,/d; }' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function stale_publish >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(r.slots =~= old(r).slots)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: close rollback must return its reservation.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i '/^    return_after_close(\&q.mask/d' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function seal_and_return >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'sealed_pool(q,final(r),final(l))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: sealed rollback must perform the low-bit atomic return.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/r.bits.value()>=128 \&\& closed(r.bytes)/closed(r.bytes)/' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_progress.rs" --verify-root --verify-function eventually_sealed_empty >"$tmp/log" 2>&1 ||
   ! grep -Fq 'requires not satisfied' "$tmp/log" ||
   ! grep -Fq 'm>=128u8' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a closed FIFO alone cannot prove a sealed final mask.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i '/^    sealed_release(q,/d' "$tmp/proofs/index_overlap.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function sealed_pop >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(r.slots =~= old(r).slots.insert(id,Phase::Free))' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: a sealed owner claim also needs credit return.'

cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/previous.addr() == 0/previous.addr() != 0/' "$tmp/src/box_extract.rs"
if "$verus" "$tmp/proofs/index_overlap.rs" --verify-root --verify-function store_step >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(vacant)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the reserved cell itself satisfies the vacancy check.'

# Equal payload addresses do not permit transferring the same right twice.
cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/(ptr,Tracked(second)),thief,pinned/(ptr,Tracked(first)),thief,pinned/' "$tmp/proofs/index_progress.rs"
if "$verus" "$tmp/proofs/index_progress.rs" --verify-module queued_strong >"$tmp/log" 2>&1 ||
   ! grep -Fq 'error[E0382]' "$tmp/log" ||
   ! grep -Fq 'Tracked(first)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: sibling publications must transfer distinct strong rights.'

# The exact exclusive value projection used by both inline queue clients
# must also restore the observed occupancy when the request is wrong.
cp -r crates/verus-memory/{src,proofs} "$tmp/"
sed -i 's/store(prior_state,Ordering::Release)/store(expected,Ordering::Release)/' "$tmp/src/atomic_slot_steps.rs"
if "$verus" "$tmp/proofs/exclusive_slot.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'atomic_slot_steps!(exclusive_lease,leased);' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: the leased swap restores the exact exclusive occupancy.'

# Execute weak address swaps alongside the exclusive pointer cell.
if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/box_address.rs
    sed -i 's/exchange_address(\&address,raw.addr(),/exchange_address(\&address,0,/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function transfer_address >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(put.next==raw.addr())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: address publication must match the initialized pointer.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i '/let (again,Ghost(duplicate))/s/\&address,0,/\&address,raw.addr(),/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function transfer_address >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(duplicate.next==(*permission.value()).addr())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a duplicate take cannot republish the address.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i '/tracked_swap(\&mut returned,\&mut s.receipt);/d' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function move_address >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(s.receipt==incoming)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the typed receipt moves with the pointer exchange.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/consume(new_ptr,current)/consume(new_ptr,previous)/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function recycle_address >"$tmp/log" 2>&1 ||
       ! grep -Fq 'error[E0382]' "$tmp/log" ||
       ! grep -Fq 'consume(new_ptr,previous)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: address reuse does not duplicate a typed receipt.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/move_at(\&cells,j,empty/move_at(\&cells,i,empty/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function reverse_claims >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(states[i].receipt.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the first withdrawal must leave the neighboring receipt untouched.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i '/let value = \$take;/{N;s/let value = \$take;\n        let _ = \$release;/let _ = $release;\n        let value = $take;/;}' "$tmp/src/transport_close.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function retire_at >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(states[id].receipt.is_none())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: release cannot publish the slot bit before the address exchange.'
    cp crates/verus-memory/src/transport_close.rs "$tmp/src/"
    sed -i 's/^        verus_exec_expr!(sealed_decision(.*,(),$/        true,(),/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function rejected_publish >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(answer==Err(value))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a rejected publication cannot consume the private value.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/AcqRel, Relaxed, Acquire, Release/AcqRel, Relaxed, Acquire, Relaxed/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function retire_at >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(give.op.store_message_view.contains(give.end))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the returned bit must carry the removal view.'
    cp crates/verus-memory/src/queue_orders.rs "$tmp/src/"
    sed -i 's/AcqRel, Relaxed, Acquire, Release/AcqRel, Relaxed, Relaxed, Release/' "$tmp/src/queue_orders.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function reserve_address >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(view@.contains(op.store_message_view))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reservation must acquire the mask message.'
    cp crates/verus-memory/src/queue_orders.rs "$tmp/src/"
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/(old_value,newer)/(newer,old_value)/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function closing_reuse >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ensures out==(first,second)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: reusing the same cell cannot exchange the two receipts.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/set_bits(mask,flag,Tracked/set_bits(mask,0u8,Tracked/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function seal_returned >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(observed==(before|128u8))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a returned free mask must retain the closing bit.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/^        Err(_)=>false,$/        Err(_)=>true,/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function blocked_probe >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'ensures !granted,*final(bits)==*old(bits)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a stale failed reservation cannot grant a slot.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/index_attempt!(word,next,word>>56<8,/index_attempt!(word,next,true,/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function close_word >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'box_address.rs' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a close cannot win again on an unchanged word.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/Some(index)=>Ok(index)/Some(_)=>Ok(7u8)/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function route_ticket >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'function box_address::route_ticket (selected functions)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: closing and draining cannot redirect a ticket.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/base:Ghost(base),id,local,stage/base:Ghost(base),id:7u8,local,stage/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function deliver_first >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'function box_address::deliver_first (selected functions)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a suspended delivery must retain its physical slot.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/Ok(delivered)=>delivered,/Ok(_)=>None,/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function withdraw_closed >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'function box_address::withdraw_closed (selected functions)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a winning withdrawal cannot report contention.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/if steps_left(pending.stage)<before/if steps_left(pending.stage)<=before/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function retry_budget >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
       ! grep -Fq 'steps_left(pending.stage)+advances<=steps_left(state.stage)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: unchanged retries cannot be counted as stage advances.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/let next=true;/let next=false;/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function cancel_step >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(private_phase(&closed,value,state.local,next))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a close must preserve the private rollback phase.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/sealed=phase;/sealed=false;/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function cancel_budget >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(already ==> sealed)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: retry cannot reopen a suspended publisher.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/let delivered=true;/let delivered=false;/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function close_pending >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(delivered==(state.stage!=RetryPoint::Publish))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: published tickets must go to the owner.'
    cp crates/verus-memory/irc11/box_address.rs "$tmp/irc11/"
    sed -i 's/close_pending(held,sealed,limit,/close_pending(held,sealed,0,/' "$tmp/irc11/box_address.rs"
    if "$IRC11_VERUS" "$tmp/irc11/box_address.rs" --verify-root --verify-function close_schedule >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(ready ==> limit==0)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an observed close cannot ignore positive service.'
fi

if [[ -n "${IRC11_VERUS:-}" ]]; then
    cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"
    "$IRC11_VERUS" crates/verus-memory/irc11/slab_observe.rs
    sed -i 's/let rejected:Result<usize,usize>=Err(actual)/let rejected:Result<usize,usize>=Err(expected)/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module observation >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(result.is_none() && expected==actual)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the logical retry must refresh the node count.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i '/^    Some((survivor,grant))$/i\    if grant.is_none() {return None;}' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function acquire_and_refresh >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'None=>*final(g)==*old(g) && final(s).n==old(s).n' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a retry cannot discard its unmatched physical node credit.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/let ghost mut misses=0nat;/let ghost mut misses=1nat;/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function stable_read >"$tmp/log" 2>&1 ||
       ! grep -Fq 'invariant not satisfied' "$tmp/log" ||
       ! grep -Fq 'first+misses<=at<=last' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the first node read cannot count as a mismatch.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i '/let Tracked(rest)=release(p,Tracked(current),fresh,/c\    let tracked rest=current;' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function unwind_pending >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest.n==s.n)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: interruption must return the provisional node credit.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/Err(right)=>return (Tracked(current),Some((fresh,right)))/Err(_)=>return (Tracked(current),None)/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function cancel_group >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'None=>final(g).auth@==old(g).auth@' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a failed logical cancellation keeps both rights.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/return Err((p,rights,Some(pair)))/return Err((p,rights,None))/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function cycle >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'Err(r)=>suspended(&r,value,key)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the node cycle cannot hide a live lease.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/group_remove!(@steps removed,winner/group_remove!(@steps None::<Key>,winner/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function release_admission >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(detached.is_some())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a winning admission must detach the entry.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/if progress {wins=wins+1;}/if progress {failures=failures+1;}/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function service_node >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(debt(&next)+wins==debt(&state))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: successful cancellation spends one unit of debt.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i '/let rest=release(p,pool,slot,Tracked(&mut view)/c\    let rest=pool;' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function finish_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rest@.n==1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: retirement spends the slot before the lease node.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/if progress {completed=completed+1;}/if progress {losses=losses+1;}/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function service_retirement >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(remaining_debits(&next)+completed==remaining_debits(&r))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: successful retirement shortens the pending debit chain.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/resident_slot::detach(slot,selected.1,selected.2,\&mut free,Ghost(expected))/resident_slot::retain(slot,Ghost(selected.2),Ghost(expected))/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-root --verify-function finish_claim >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(free==if key.2==u64::MAX' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: only successful election recycles the nonexhausted slot.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i '/let rem=release(p,pool,entry,Tracked(&mut view)/c\    let rem=pool;' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module resident_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(rem@.n==1)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: removing the cell still requires its physical debit.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/if owed(\&next)==owed(\&previous) {retries=retries+1;}/if false {retries=retries+1;}/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module resident_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(owed(&next)+used==owed(&start)+retries)' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: failed table service consumes budget without spending ownership.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/group_claim!(@steps target.retired,/group_claim!(@steps false,/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module resident_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(denied.is_none())' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: an in-place retired entry cannot issue another claim.'
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/source != arena || index >= slots.len()/index >= slots.len()/' "$tmp/src/arena_lookup.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module resident_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
       ! grep -Fq 'arena_lookup.rs' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: a foreign key cannot select an otherwise matching slot.'
    cp crates/verus-memory/src/arena_lookup.rs "$tmp/src/"
    cp crates/verus-memory/irc11/slab_observe.rs "$tmp/irc11/"
    sed -i 's/assert(done.1@@.contains(release_view));/assert(receiver@.contains(release_view));/' "$tmp/irc11/slab_observe.rs"
    if "$IRC11_VERUS" "$tmp/irc11/slab_observe.rs" --verify-module resident_slot >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log" ||
       ! grep -Fq 'assert(receiver@.contains(release_view))' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo 'Negative control passed: the receiver need not see publication before acquiring.'
fi
