// Couple the retry rank to a future handle and the payload permissions.
// A selected operation that loses its race must spend one unit of its
// interference allowance before it can rejoin the physical queue.
verus! {
fn selected_offer<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,wake:W,Ghost(left):Ghost<nat>)
    ->(out:(Option<Result<(),T>>,Tracked<Option<Token<PPtr<T>>>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).writes,&h,old(state)),
        may_poll(old(q).writers@,old(state).role.ticket,old(q).wn,old(q).closed,old(q).fifo@.len(),old(q).limit,true),
        old(state).role.ticket.is_some(),!queued(old(q).writers@,old(state).role.ticket),
        !old(q).closed && old(q).fifo@.len()==old(q).limit ==> left>0,
    ensures coupled(final(q),final(s)),
        retry_step()(Retry::Selected(left),outcome(final(q).writers@,final(state).role.ticket,left)),
        out.0.is_some()==out.1@.is_none(),
        out.1@.is_some() ==> bound_token(&final(s).writes,&out.1@.unwrap(),final(state)) &&
            out.1@.unwrap().key()==h.key(),
        match out.0 {
            None=>final(s).rights==old(s).rights && queued(final(q).writers@,final(state).role.ticket),
            Some(Ok(()))=>final(s).rights.fifo==old(s).rights.fifo.push(old(s).rights.private[h.key()]) &&
                !final(s).rights.private.contains_key(h.key()),
            Some(Err(v))=>old(s).rights.private[h.key()].value()==v && final(s).rights.fifo==old(s).rights.fifo &&
                !final(s).rights.private.contains_key(h.key()),
        },
{
    let result=write_poll(q,Tracked(&mut *s),state,Tracked(h),wake,true);
    if result.0.is_none() {
        proof {physical_rank(&q.writers,state.role.ticket.unwrap());}
    }
    result
}

fn selected_receive<T,W>(q:&mut Channel<PPtr<T>,W>,Tracked(s):Tracked<&mut Session<T>>,
    state:&mut Suspended<(),false>,Tracked(h):Tracked<Token<()>>,wake:W,Ghost(left):Ghost<nat>)
    ->(out:(Option<Option<T>>,Tracked<Option<Token<()>>>,Option<W>,Option<(u128,W)>))
    requires coupled(old(q),old(s)),bound_token(&old(s).reads,&h,old(state)),
        may_poll(old(q).readers@,old(state).role.ticket,old(q).rn,old(q).closed,old(q).fifo@.len(),old(q).limit,false),
        old(state).role.ticket.is_some(),!queued(old(q).readers@,old(state).role.ticket),
        !old(q).closed && old(q).fifo@.len()==0 ==> left>0,
    ensures coupled(final(q),final(s)),
        retry_step()(Retry::Selected(left),outcome(final(q).readers@,final(state).role.ticket,left)),
        out.0.is_some()==out.1@.is_none(),
        out.1@.is_some() ==> bound_token(&final(s).reads,&out.1@.unwrap(),final(state)) &&
            out.1@.unwrap().key()==h.key(),
        match out.0 {
            None=>final(s).rights.fifo==old(s).rights.fifo && queued(final(q).readers@,final(state).role.ticket),
            Some(None)=>old(s).rights.fifo.len()==0,
            Some(Some(v))=>old(s).rights.fifo.len()>0 && old(s).rights.fifo[0].value()==v &&
                final(s).rights.fifo==old(s).rights.fifo.drop_first(),
        },
{
    let result=read_poll(q,Tracked(&mut *s),state,Tracked(h),wake);
    if result.0.is_none() {
        proof {physical_rank(&q.readers,state.role.ticket.unwrap());}
    }
    result
}
}
