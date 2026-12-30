#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/history.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/ritsu"
cp -R crates/ritsu/{proofs,src} "$tmp/ritsu/"
for dep in verus-async verus-memory ritsu-core-proto; do
    ln -s "$PWD/crates/$dep" "$tmp/$dep"
done
reject() {
    local root=$1 file=$2 module=$3 routine=$4 old=$5 new=$6 clause=$7
    local source=crates/ritsu/$file.rs copy=$tmp/ritsu/$file.rs
    python3 scripts/mutate.py "$source" "$copy" "$old" "$new"
    local scope=(--verify-root)
    if [[ $module != root ]]; then scope=(--verify-only-module "$module"); fi
    if "$verus" "$tmp/ritsu/proofs/$root.rs" "${scope[@]}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'error: ((postcondition|invariant) not satisfied|assertion failed)' "$tmp/log" || ! grep -Fq "$clause" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$copy"
    echo "Rejected $root::$routine: $new ($clause)"
}
# A second terminal cut would need the same tracked permission twice.
loan=proofs/shared/share_loans.rs
python3 scripts/mutate.py "crates/ritsu/$loan" "$tmp/ritsu/$loan" 'a.delete_points_to(r);' 'a.delete_points_to(r); a.delete_points_to(r);'
if "$verus" "$tmp/ritsu/proofs/rwlock.rs" --verify-root --verify-function drop_share >"$tmp/log" 2>&1 ||
    ! grep -Fq 'use of moved value: `r`' "$tmp/log" || ! grep -Fq 'a.delete_points_to(r);' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
cp "crates/ritsu/$loan" "$tmp/ritsu/$loan"
echo 'Rejected a second return of the same share right.'
reject fifo_requests src/channel_steps payload_transfer::channel_steps commit 'queue.len() >= limit' 'queue.len() > limit' 'final(queue)@.len() <= limit'
reject fifo_requests src/channel_steps payload_transfer::channel_steps commit 'queue.push_back(value);' 'queue.push_front(value);' 'old(queue)@.push(value)'
reject fifo_requests src/channel/fair/reservation reservation unreserved 'available.saturating_sub(reserved)' 'available' 'available <= reserved ==> out == 0'
reject fifo_requests proofs/fifo_requests root try_offer 'c.limit-c.fifo.len(),c.wd.len()' 'c.limit-c.fifo.len(),0' 'assert(c.fifo@.len()+c.wd@.len()<c.limit)'
reject fifo_requests src/channel/fair/reservation reservation mark 'due.insert(id);' 'let _ = id;' 'old(due)@.insert(id)'
reject fifo_requests src/channel/fair/reservation reservation release 'due.remove(&id);' 'let _ = id;' 'old(due)@.remove(id)'
reject fifo_requests proofs/shared/fifo_due root prepare 'reservation::mark(due,id);' 'let _ = id;' 'final(due)@==due_after'
reject fifo_requests proofs/shared/fifo_due root prepare 'reservation::release(due,id);' 'let _ = id;' 'final(due)@==due_after'
reject fifo_requests proofs/shared/fifo_due root prepare 'older(due,id)' 'due.len()' 'out.0==(!queued'
reject fifo_requests proofs/shared/fifo_due root older 'Some(k) if *k<id' 'Some(k) if *k<=id' 'keys[i]<id'
reject fifo_requests proofs/fair_channel rank covered_retry 'rejoin(waiting,id,waker)' 'rejoin(waiting,0,waker)' 'assert(absent)'
reject fifo_requests src/primitives/wait_steps wait_steps recover 'if ticket.is_none()' 'if true' '*final(ticket) == *old(ticket)'
reject fifo_requests src/primitives/wait_steps wait_steps recover '*ticket = first(map);' '*ticket = None;' 'final(ticket).is_none() ==> map@ == Map'
reject fifo_requests proofs/fifo_history root recover_exclusive 'if SEND {&self.writers}else{&self.readers}' 'if SEND {&self.readers}else{&self.writers}' 'final(role).ticket.is_some()=='
reject fifo_requests proofs/fifo_history root cancel_offer 'reservation::release(&mut self.wd,id);' 'let _=id;' 'final(self).wd@==remove_ticket'
reject fifo_requests proofs/fifo_history root cancel_receive 'reservation::release(&mut self.rd,id);' 'let _=id;' 'final(self).rd@==remove_ticket'
reject fifo_requests proofs/fifo_requests root replace_writer 'reborrow(c,&mut s,Tracked(a));' 'let _ = ();' 'assert(result.is_none())'
reject fifo_requests proofs/shared/fifo_loans root lend 'a.insert(f,s.payload.unwrap())' 'a.insert(f+1,s.payload.unwrap())' 'h.loan@.key()==f'
reject fifo_requests proofs/shared/fifo_loans root writer_cut 'Err(c.cancel_offer(pending,Ghost(loan.key())).0)' 'Ok(())' 'final(a)@==final(c).log@.private'
reject fifo_requests proofs/shared/fifo_loans root reader_cut 'c.cancel_receive(pending,Ghost(loan.key()));' 'let _=pending;' 'assigned(final(c).log@.rl'
reject fifo_requests src/channel_steps payload_transfer::channel_steps commit 'Err(TrySendError::Closed(value))' 'Err(TrySendError::Closed(queue.pop_front().unwrap_or(value)))' 'TrySendError::Closed(value)'
reject fifo_requests src/channel/suspension suspension consume_pending 'pending.payload.take().unwrap()' 'pending.role.ticket=Some(0); pending.payload.take().unwrap()' 'final(pending).role == old(pending).role'
reject acquire_call proofs/acquire_call root acquire_cut 'm.withdraw_waiter(pool,k,Tracked(token));' 'let _=pool;' 'final(m).live@@.dom()==advance'
reject lock_handles proofs/lock_handles root lock_cut 'm.cancel(k,Tracked(token));' 'let _=k;' 'final(m).live@@.dom()==rights'
reject rwlock proofs/shared/share_loans root poll_access 'a.insert(name,write)' 'a.insert(name,!write)' 'r@.value()==h.write'
reject rwlock proofs/shared/share_loans root drop_access 'cancel(l,&mut ticket,write);' 'let _=ticket;' '!final(l).queue@.contains_key(k)'
reject rwlock proofs/shared/share_loans root drop_share 'a.delete_points_to(r);' 'let _=r;' 'final(a)@==old(a)@.remove(r.key())'
reject fifo_requests src/primitives/wait_steps wait_steps detach 'std::mem::swap(map, &mut batch);' 'let _ = map;' 'final(map)@ == Map'
reject fifo_requests proofs/fifo_requests root notify_map 'request_one(w,Tracked(log));' 'let _ = w;' 'requested(initial@,q@,keys,start,log.calls)'
reject reply_history src/channel/oneshot_steps steps complete 'let result = publish(slot, value);' 'let result = Err(value);' 'Slot::Empty => *final(slot)'
reject reply_history src/channel/oneshot_steps steps complete '(result, claim(waiting))' '(result, None)' 'out.1 == *old(waiting)'
reject reply_history src/channel/oneshot_steps steps retire '(old, claim(waiting))' '(Slot::Closed, claim(waiting))' 'out == (*old(slot), *old(waiting))'
reject reply_history src/channel/oneshot_steps steps poll_once 'let result = take(slot);' 'let result = Err(TryTakeError::Empty);' '*final(slot) == Slot::<T>::Closed'
reject handoff_history src/primitives/mutex_steps mutex_steps cancel_lock 'if transfer {' 'if false {' 'if old(ticket).is_none()'
reject handoff_history src/primitives/mutex_steps mutex_steps take_unreserved 'if reserved {' 'if false {' 'if reserved {out.is_none()'
reject handoff_history src/primitives/wait_steps wait_steps first 'iter.next().copied()' 'iter.next(); iter.next().copied()' 'match out'
reject rwlock src/sync/share_steps share_steps admit 'if fits(write, *readers, *writer) {' 'if false {' 'implies !room(old(queue)@[j].0'
reject rwlock src/sync/share_steps share_steps cancel_share 'return_share(write, readers, writer);' 'let _ = write;' 'cancelled(old(queue)@'
reject rwlock proofs/rwlock root settle 'woken.push(observer);' 'woken.insert(0,observer);' 'batch(start.queue@,l.queue@,keys,woken@)'
