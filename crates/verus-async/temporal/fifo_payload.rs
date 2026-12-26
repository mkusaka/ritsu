// Couple the retry rank to the tracked permissions in both registries.
// The target is already selected, so a second failure must consume one
// unit of the interference allowance before enqueuing another observer.
verus! {
fn selected_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:&mut Suspended<PPtr<T>,true>,wake:W,Ghost(f):Ghost<nat>,Ghost(left):Ghost<nat>)
    ->(out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires safe(old(q),old(r)),old(q).owns(f,*old(state)),old(q).wn<u128::MAX,
        old(state).role.ticket.is_some(),!queued(old(q).writers@,old(state).role.ticket),
        !old(q).closed && old(q).fifo@.len()==old(q).limit ==> left>0,
    ensures safe(final(q),final(r)),
        retry_step()(Retry::Selected(left),outcome(final(q).writers@,final(state).role.ticket,left)),
        match out.0 {
            None=>final(q).owns(f,*final(state)) && *final(r)==*old(r) &&
                queued(final(q).writers@,final(state).role.ticket),
            Some(Ok(()))=>final(r).fifo==old(r).fifo.push(old(r).private[f]) &&
                final(r).private==old(r).private.remove(f),
            Some(Err(v))=>old(r).private[f].value()==v && final(r).fifo==old(r).fifo &&
                final(r).private==old(r).private.remove(f),
        },
{
    let result=poll_offer(q,Tracked(&mut *r),state,wake,true,Ghost(f));
    if result.0.is_none() {
        proof {physical_rank(&q.writers,state.role.ticket.unwrap());}
    }
    result
}

fn selected_receive<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(r):Tracked<&mut Rights<T>>,
    state:&mut Suspended<(),false>,wake:W,Ghost(f):Ghost<nat>,Ghost(left):Ghost<nat>)
    ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
    requires safe(old(q),old(r)),old(state).payload.is_some(),old(q).rn<u128::MAX,
        assigned(old(q).log@.rl,f,old(state).role.ticket),
        old(state).role.ticket.is_some(),!queued(old(q).readers@,old(state).role.ticket),
        !old(q).closed && old(q).fifo@.len()==0 ==> left>0,
    ensures safe(final(q),final(r)),final(r).private==old(r).private,
        retry_step()(Retry::Selected(left),outcome(final(q).readers@,final(state).role.ticket,left)),
        match out.0 {
            None=>final(r).fifo==old(r).fifo && queued(final(q).readers@,final(state).role.ticket),
            Some(None)=>final(r).fifo==old(r).fifo && old(r).fifo.len()==0,
            Some(Some(v))=>old(r).fifo.len()>0 && old(r).fifo[0].value()==v &&
                final(r).fifo==old(r).fifo.drop_first(),
        },
{
    let result=poll_receive(q,Tracked(&mut *r),state,wake,Ghost(f));
    if result.0.is_none() {
        proof {physical_rank(&q.readers,state.role.ticket.unwrap());}
    }
    result
}
}
