// Connect the final observation to the actual packed offer, CAS choice,
// retry and response decisions. The owner wakes only after a commit.
include!("worker_retry.rs");
verus! {
spec fn settled(w:u64,id:u8,terminal:Option<Rmw<u64>>,signal:ThreadView)->bool {
    match terminal {
        Some(c)=>valid(c) && c.order==commit() && c.start.contains(signal)
            && c.previous==w && c.next==bytes::planned(w,id) && c.previous!=c.next,
        None=>bytes::planned(w,id)==w,
    }
}

spec fn response(out:Result<(),SendError>,id:u8,terminal:Option<Rmw<u64>>,
        signal:ThreadView)->bool {
    match terminal {
        Some(c)=>out.is_ok() && rows(c.next)==rows(c.previous).push(id)
            && c.end.contains(signal),
        None=>out==Err::<(),SendError>(SendError::Closed(id)),
    }
}

spec fn receipt(cas:Option<Result<u64,u64>>,terminal:Option<Rmw<u64>>)->bool {
    match terminal {
        Some(c)=>cas==Some(Ok(c.previous)),
        None=>cas.is_none(),
    }
}

fn commit_send(mut current:u64,id:u8,cas:Option<Result<u64,u64>>,Ghost(terminal):Ghost<Option<Rmw<u64>>>,
        Ghost(signal):Ghost<ThreadView>)->(out:Result<(),SendError>)
    requires receipt(cas,terminal),spec_u64_to_le_bytes(current)[7]!=7,settled(current,id,terminal,signal),
    ensures response(out,id,terminal,signal),
{
    let offered=if cfg!(misroute_control) {id^1u8} else {id};
    let next=bytes::candidate(current,offered);
    // A final changed word must have compared equal. A rejected offer
    // takes the unchanged branch and consumes no RMW in the trace.
    let attempt=index_attempt!(current,next,current,cas.unwrap());
    let before=refresh_word!(current,attempt).unwrap();
    proof {
        if let Some(c)=terminal {
            ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
            ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
            ThreadView::contains_trans(c.end,c.start,signal);
        }
    }
    reply_from_observation(before,id)
}

// The successful terminal RMW is on this very FIFO after the last
// interfering update. Earlier failed attempts can observe older words.
spec fn same_fifo(f:Flow,p:Flight,j:int,terminal:Option<Rmw<u64>>)->bool {
    &&& outstanding(f,p,j)
    &&& p.seat.publisher.is_some()
    &&& match terminal {Some(c)=>c.before==f.q[j].after,None=>true}
}

fn initial_send(current:u64,id:u8,cas:Option<Result<u64,u64>>,
        Ghost(f):Ghost<Flow>,Ghost(p):Ghost<Flight>,Ghost(j):Ghost<int>,
        Ghost(start):Ghost<ThreadView>,Ghost(end):Ghost<ThreadView>,
        Ghost(ts):Ghost<nat>,Ghost(msg):Ghost<ThreadView>,
        Ghost(terminal):Ghost<Option<Rmw<u64>>>)->(out:Result<(),SendError>)
    requires id==p.id,receipt(cas,terminal),same_fifo(f,p,j,terminal),
        settled(current,id,terminal,p.seat.publisher.unwrap().end),
        owner_seen(f,id,p.origin,start),
        load_acquire(f.q[p.origin].after,start,end,current,ts,msg),
    ensures response(out,id,terminal,p.seat.publisher.unwrap().end),
{
    proof {
        reveal(linked);
        first_or_reused(f,p.origin,id,p.initial,p.seat,p.before,start,end,current,ts,msg);
    }
    commit_send(current,id,cas,Ghost(terminal),Ghost(p.seat.publisher.unwrap().end))
}

fn after_losses(current:u64,id:u8,actual:&Vec<u64>,cas:Option<Result<u64,u64>>,
        Ghost(f):Ghost<Flow>,Ghost(p):Ghost<Flight>,Ghost(m):Ghost<Misses>,
        Ghost(terminal):Ghost<Option<Rmw<u64>>>,Ghost(j):Ghost<int>)->(out:Result<(),SendError>)
    requires id==p.id,actual.len()>0,losing(f,p,m,actual.len()-1),
        current==m.attempts[0].expected,
        forall|k:int|0<=k<actual.len() ==> #[trigger] actual@[k]==m.attempts[k].actual,
        receipt(cas,terminal),same_fifo(f,p,j,terminal),m.index[actual.len()-1]<=j,
        settled(m.attempts[actual.len()-1].actual,id,terminal,p.seat.publisher.unwrap().end),
    ensures response(out,id,terminal,p.seat.publisher.unwrap().end),
        actual.len()-1+m.attempts[0].op.load_timestamp
            <=f.q[m.index[actual.len()-1]].op.load_timestamp+1,
{
    let latest=replay(current,actual,Ghost(f),Ghost(p),Ghost(m));
    commit_send(latest,id,cas,Ghost(terminal),Ghost(p.seat.publisher.unwrap().end))
}
}
