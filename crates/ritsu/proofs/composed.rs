// A single channel lock covers occupancy, retry selection and mutation.
// The retained operation owns its payload until this transaction succeeds.
include!("subscription.rs");
include!("../src/retry_cut.rs");
include!("../src/retry_steps.rs");
use std::collections::VecDeque;

mod payload_transfer {
include!("channel.rs");
include!("../src/retire_fifo.rs");
macro_rules! checked_close {
    (fn close_fifo<T>($q:ident:&mut VecDeque<T>,$c:ident:&mut bool,$d:ident:bool)->(bool,Option<VecDeque<T>>) $body:block) => {
        verus! {
            pub fn close_fifo<T>($q:&mut VecDeque<T>,$c:&mut bool,$d:bool)->(out:(bool,Option<VecDeque<T>>))
                ensures *final($c),out.0==!*old($c),
                    if $d {out.1.is_some() && out.1.unwrap()@==old($q)@ && final($q)@.len()==0}
                    else {out.1.is_none() && final($q)@==old($q)@},
            $body
        }
    }
}
retire_fifo!(checked_close);
verus! {
    pub fn batch<T>(fifo:&mut VecDeque<T>,out:&mut VecDeque<T>)->(ok:bool)
        requires old(out)@.len()==0,
        ensures ok==(old(fifo)@.len()>0),final(out)@==old(fifo)@,final(fifo)@.len()==0,
    {
        let ok=detach_batch(fifo,out);
        if !ok {assert(out@ =~= old(fifo)@);}
        ok
    }

    pub fn send<T>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,value:T)->(out:Result<(),T>)
        requires old(fifo)@.len()<=limit, closed || old(fifo)@.len()<limit,
        ensures if closed {
            out==Err::<(),T>(value) && final(fifo)@==old(fifo)@
        } else {
            out.is_ok() && final(fifo)@==old(fifo)@.push(value)
        },
    {
        match commit(fifo,closed,limit,value) {
            Ok(())=>Ok(()),
            Err(TrySendError::Closed(v))=>Err(v),
            Err(TrySendError::Full(v))=>{assert(false);Err(v)}
        }
    }
    pub fn receive<T>(fifo:&mut VecDeque<T>,closed:bool)->(out:Option<T>)
        requires closed || old(fifo)@.len()>0,
        ensures if old(fifo)@.len()>0 {
            out==Some(old(fifo)@[0])
            && final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int)
        } else {
            closed && out.is_none() && final(fifo)@==old(fifo)@
        },
    {
        match consume(fifo,closed) {
            Ok(v)=>Some(v),
            Err(TryRecvError::Closed)=>None,
            Err(TryRecvError::Empty)=>{assert(false);None}
        }
    }
}
}

macro_rules! shared_retry {
    (fn retry_ready($s:ident:bool, $c:ident:bool, $n:ident:usize, $l:ident:usize)->bool $body:block
     fn transfer_retry($r:ident:bool,$a:ident:bool)->bool $transfer:block) => {
        verus! {
            fn transfer_retry($r:bool,$a:bool)->(out:bool)
                ensures out==(!$r && $a),
            $transfer
            fn retry_ready($s:bool,$c:bool,$n:usize,$l:usize)->(out:bool)
                ensures out==($c || if $s {$n<$l} else {$n>0}),
            $body
        }
    }
}
retry_steps!(shared_retry);

verus! {
spec fn queued<W>(q:Map<u128,W>,ticket:Option<u128>)->bool {
    ticket.is_some() && q.contains_key(ticket.unwrap())
}

// Ticket space is needed only when a new physical registration is
// unavoidable. Refresh, immediate commit and closure never allocate one.
spec fn may_poll<W>(q:Map<u128,W>,t:Option<u128>,next:u128,closed:bool,used:nat,limit:usize,send:bool)->bool {
    next<u128::MAX || queued(q,t) || closed || (if send {used<limit} else {used>0})
}

// An observer is either installed at a ticket or returned to the caller.
// Cancellation either retires a queued observer or forwards a selected
// retry. Both operations preserve every unrelated observer.
spec fn removal<W>(before:Map<u128,W>,after:Map<u128,W>,wake:Option<(u128,W)>)->bool {
    match wake {
        None=>after==before,
        Some((k,w))=>before.contains_key(k) && before[k]==w && after==before.remove(k)
            && forall|j:u128| #[trigger] before.contains_key(j) ==> k<=j,
    }
}

spec fn watch_change<W>(before:Map<u128,W>,after:Map<u128,W>,key:Option<u128>,
    incoming:Option<W>,retired:Option<W>,wake:Option<(u128,W)>)->bool {
    if let Some(k)=key {
        if before.contains_key(k) || incoming.is_some() {
            &&& wake.is_none()
            &&& retired==if before.contains_key(k) {Some(before[k])} else {None}
            &&& after==if let Some(w)=incoming {before.insert(k,w)} else {before.remove(k)}
        } else {retired.is_none() && removal(before,after,wake)}
    } else {retired==incoming && removal(before,after,wake)}
}

fn send_cut<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,value:&mut Option<T>)
    -> (out:(Option<Result<(),T>>,Option<W>))
    requires old(fifo)@.len()<=limit,old(value).is_some(),btree_map_wf(old(q)),
        fresh(old(q)@,*old(next)),may_poll(old(q)@,*old(ticket),*old(next),closed,old(fifo)@.len(),limit,true),closed ==> old(q)@.is_empty(),
    ensures watch_change(old(q)@,final(q)@,*final(ticket),Some(wake),out.1,None),
        btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        out.0.is_some()==final(ticket).is_none(),
        queued(old(q)@,*old(ticket)) ==> *final(ticket)==*old(ticket) && final(q)@.dom()==old(q)@.dom(),
        !queued(old(q)@,*old(ticket)) && out.0.is_none() ==> *final(ticket)==Some(*old(next)),
        out.0.is_some() ==> final(q)@==old(q)@,
        if !queued(old(q)@,*old(ticket)) && out.0.is_none() {
            final(q)@==old(q)@.insert(*old(next),wake) && *final(next)==*old(next)+1
        } else {
            final(q)@.dom()==old(q)@.dom() && *final(next)==*old(next)
        },
        out.0.is_some()==(!queued(old(q)@,*old(ticket)) && (closed || old(fifo)@.len()<limit)),
        out.0.is_some()==final(value).is_none(),
        match out.0 {
            None=> *final(value)==*old(value) && final(fifo)@==old(fifo)@
                && queued(final(q)@,*final(ticket)),
            Some(Ok(()))=> !closed && final(fifo)@==old(fifo)@.push(old(value).unwrap()),
            Some(Err(v))=> closed && Some(v)==*old(value) && final(fifo)@==old(fifo)@,
        },
{
    let ready=retry_ready(true,closed,fifo.len(),limit);
    retry_cut!(poll_retry(q,next,ticket,wake,ready),
        payload_transfer::send(fifo,closed,limit,value.take().unwrap()))
}

fn receive_cut<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W)
    -> (out:(Option<Option<T>>,Option<W>))
    requires old(fifo)@.len()<=limit,btree_map_wf(old(q)),fresh(old(q)@,*old(next)),
        may_poll(old(q)@,*old(ticket),*old(next),closed,old(fifo)@.len(),limit,false),closed ==> old(q)@.is_empty(),
    ensures watch_change(old(q)@,final(q)@,*final(ticket),Some(wake),out.1,None),
        btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        out.0.is_some()==final(ticket).is_none(),
        queued(old(q)@,*old(ticket)) ==> *final(ticket)==*old(ticket) && final(q)@.dom()==old(q)@.dom(),
        !queued(old(q)@,*old(ticket)) && out.0.is_none() ==> *final(ticket)==Some(*old(next)),
        out.0.is_some() ==> final(q)@==old(q)@,
        if !queued(old(q)@,*old(ticket)) && out.0.is_none() {
            final(q)@==old(q)@.insert(*old(next),wake) && *final(next)==*old(next)+1
        } else {
            final(q)@.dom()==old(q)@.dom() && *final(next)==*old(next)
        },
        out.0.is_some()==(!queued(old(q)@,*old(ticket)) && (closed || old(fifo)@.len()>0)),
        match out.0 {
            None=>final(fifo)@==old(fifo)@ && queued(final(q)@,*final(ticket)),
            Some(None)=>closed && old(fifo)@.len()==0 && final(fifo)@==old(fifo)@,
            Some(Some(v))=>old(fifo)@.len()>0 && v==old(fifo)@[0]
                && final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int),
        },
{
    let ready=retry_ready(false,closed,fifo.len(),limit);
    retry_cut!(poll_retry(q,next,ticket,wake,ready),
        payload_transfer::receive(fifo,closed))
}
}
