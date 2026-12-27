
verus! {
// Arbitrary history of normal CQEs, wrong tokens and failed markers.
// Kernel assumption: an acknowledged IO_DRAIN orders the consumed prefix.
spec fn matches_data_or_drain(e:(u64,i32), id:u64,pending:usize,submitted:bool)->bool {
    e.0 == id || (pending == 0 && submitted && e == (u64::MAX,0i32))
}
spec fn terminal(events:Seq<(u64,i32)>, id:u64,pending:usize,submitted:bool)->bool {
    exists|j:int| 0<=j<events.len() && matches_data_or_drain(#[trigger] events[j],id,pending,submitted)
}
// Err retains ownership with the reaper. Only Ok may be reclaimed.
fn drain_history<T>(v:T, n:usize, pending:usize, id:u64, submitted:bool,
                    events:Vec<(u64,i32)>) -> (out:Result<T,T>)
    requires id < u64::MAX, id % 256 < n <= 256,
    ensures
        out == Ok::<T,T>(v) || out == Err::<T,T>(v),
        out.is_ok() <==> terminal(events@,id,pending,submitted),
{
    let k = consumed_prefix(n,pending);
    let armed = can_fence(n,k,pending) && submitted;
    let mut slot = Some(v);
    let mut i = 0usize;
    while i < events.len()
        invariant
            slot == Some(v), i <= events@.len(), id < u64::MAX, id % 256 < n <= 256,
            armed == (pending == 0 && submitted),
            forall|j:int| 0 <= j < i ==> !matches_data_or_drain(#[trigger] events@[j],id,pending,submitted),
        decreases events.len() - i,
    {
        let (token,rc) = events[i];
        let ack = witnessed(armed,token,rc);
        let value = if ack {
            after_drain(&mut slot,ack)
        } else {
            claim_completion(&mut slot,id,token)
        };
        if value.is_some() {
            assert(events@[i as int].0 == id || events@[i as int] == (u64::MAX,0i32));
            assert(slot.is_none());
            let duplicate = after_drain(&mut slot,true);
            assert(duplicate.is_none());
            assert(terminal(events@,id,pending,submitted));
            return Ok(value.unwrap());
        }
        assert(!matches_data_or_drain(events@[i as int],id,pending,submitted));
        i += 1;
    }
    Err(slot.unwrap())
}
}
verus! {
spec fn consumed_prefix_spec(n:usize,pending:usize)->int {
    if pending>n {n as int} else {n-pending}
}
}
