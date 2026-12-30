// Account for retries using physical queue membership. A live key absent
// from the waiting map owns exactly one selected retry.
include!("composed.rs");
include!("../src/channel/drop_retry.rs");
include!("../src/close_channel.rs");
#[path = "../src/writer_steps.rs"]
mod writer_steps;
use writer_steps::{pass_writer, start_writer};
use vstd::simple_pptr::PPtr;


verus! {
spec fn outstanding<W>(q:Map<u128,W>,live:Set<u128>)->nat {
    live.difference(q.dom()).len()
}

spec fn covers<W>(q:Map<u128,W>,live:Set<u128>,next:u128,used:int,limit:usize,closed:bool,sending:bool)->bool {
    &&& 0<=used<=limit
    &&& live_ok(q,live,next)
    &&& closed ==> q.is_empty()
    &&& !q.is_empty() ==> if sending {
        used<limit ==> outstanding(q,live)>0
    } else {outstanding(q,live)>=used}
}

proof fn initial<W>(limit:usize)
    ensures covers(Map::<u128,W>::empty(),Set::empty(),0,0,limit,false,true),
        covers(Map::<u128,W>::empty(),Set::empty(),0,0,limit,false,false),
{
    assert(Map::<u128,W>::empty().dom() =~= Set::<u128>::empty());
}

// Maps are only mutated under the shared queue mutex. The detached
// observer belongs to the caller, which invokes it outside that mutex.
fn pick<W>(q:&mut BTreeMap<u128,W>,next:u128,enabled:bool,Ghost(live):Ghost<Set<u128>>)
    ->(out:Option<(u128,W)>)
    requires btree_map_wf(old(q)),live_ok(old(q)@,live,next),
    ensures removal(old(q)@,final(q)@,out),
        btree_map_wf(final(q)),live_ok(final(q)@,live,next),
        out.is_some()==(enabled && !old(q)@.is_empty()),
        outstanding(final(q)@,live)==outstanding(old(q)@,live)+if out.is_some(){1int}else{0int},
        if let Some((key,w))=out {
            old(q)@.contains_key(key) && old(q)@[key]==w && final(q)@==old(q)@.remove(key)
            && forall|j:u128| #[trigger] old(q)@.contains_key(j) ==> key<=j
        } else {final(q)@==old(q)@},
{
    let out=if enabled {extract(q)} else {None};
    if let Some((key,_))=out {
        assert(!old(q)@.is_empty());
        assert(live.difference(q@.dom()) =~= live.difference(old(q)@.dom()).insert(key));
    }
    out
}

fn cancel<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,next:u128,
    used:usize,limit:usize,closed:bool,sending:bool,Ghost(live):Ghost<Set<u128>>)
    -> (out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),covers(old(q)@,live,next,used as int,limit,closed,sending),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),
    ensures watch_change(old(q)@,final(q)@,*old(ticket),None,out.0,out.1),
        btree_map_wf(final(q)),final(ticket).is_none(),
        covers(final(q)@,live.remove(old(ticket).unwrap()),next,used as int,limit,closed,sending),
        out.0.is_some()==old(q)@.contains_key(old(ticket).unwrap()),
        out.0.is_some() ==> out.1.is_none(),
        out.1.is_some() ==> !closed && !old(q)@.contains_key(old(ticket).unwrap()),
        !old(q)@.is_empty() && out.0.is_none() && (if sending {used<limit} else {used>0}) ==> out.1.is_some(),
        if let Some((id,w))=out.1 {
            old(q)@.contains_key(id) && old(q)@[id]==w && final(q)@==old(q)@.remove(id)
            && forall|j:u128| #[trigger] old(q)@.contains_key(j) ==> id<=j
        } else { final(q)@==old(q)@.remove(old(ticket).unwrap()) },
{
    let id=ticket.unwrap();
    proof { if !q@.contains_key(id) { assert(q@.remove(id) =~= q@); } }
    let (old_waker,wake)=cancel_retry!(
        abandon(q,ticket),
        retry_ready(sending,closed,used,limit),
        extract(q)
    );
    let ghost now=live.remove(id);
    let ghost before=live.difference(old(q)@.dom());
    assert(live_ok(q@,now,next));
    if let Some((key,_))=wake {
        assert(before.contains(id));
        assert(!before.contains(key));
        assert(now.difference(q@.dom()) =~= before.remove(id).insert(key));
    } else {
        assert(now.difference(q@.dom()) =~= before.remove(id));
    }
    (old_waker,wake)
}

fn seal_and_detach<T,W>(fifo:&mut VecDeque<T>,closed:&mut bool,discard:bool,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:u128,wn:u128,limit:usize,
    Ghost(rl):Ghost<Set<u128>>,Ghost(wl):Ghost<Set<u128>>)
    -> (out:(Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>,Option<VecDeque<T>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        covers(old(readers)@,rl,rn,old(fifo)@.len() as int,limit,*old(closed),false),
        covers(old(writers)@,wl,wn,old(fifo)@.len() as int,limit,*old(closed),true),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        covers(final(readers)@,rl,rn,final(fifo)@.len() as int,limit,*final(closed),false),
        covers(final(writers)@,wl,wn,final(fifo)@.len() as int,limit,*final(closed),true),
        *final(closed),out.0.is_some()==!*old(closed),
        if let Some((r,w))=out.0 {
            btree_map_wf(&r) && btree_map_wf(&w) && r@==old(readers)@ && w@==old(writers)@
        } else {old(readers)@.is_empty() && old(writers)@.is_empty()},
        if discard {out.1.is_some() && out.1.unwrap()@==old(fifo)@ && final(fifo)@.len()==0}
            else {out.1.is_none() && final(fifo)@==old(fifo)@},
{
    close_channel!(payload_transfer::close_fifo(fifo,closed,discard),detach(readers),detach(writers))
}

// Graceful close followed by final receiver destruction can interleave
// with draining. Both branches recover one linear payload exactly once.
fn reclaim<T>(value:T,drain:bool)->(out:T)
    ensures out==value,
{
    let (p,Tracked(owner))=PPtr::new(value);
    let mut fifo=VecDeque::new();
    let mut closed=false;
    let sent=payload_transfer::send(&mut fifo,closed,1,p);
    assert(sent.is_ok());
    let (first,retired)=payload_transfer::close_fifo(&mut fifo,&mut closed,false);
    assert(first && retired.is_none());
    let taken=if drain {payload_transfer::receive(&mut fifo,closed)} else {None};
    let (changed,remaining)=payload_transfer::close_fifo(&mut fifo,&mut closed,true);
    assert(!changed);
    let mut discarded=remaining.unwrap();
    let last=payload_transfer::receive(&mut discarded,true);
    let item=if drain {
        assert(last.is_none());
        taken.unwrap()
    } else {
        last.unwrap()
    };
    assert(discarded@.len()==0);
    item.into_inner(Tracked(owner))
}
}

verus! {
spec fn revised(live:Set<u128>,prior:Option<u128>,after:Option<u128>)->Set<u128> {
    add_ticket(remove_ticket(live,prior),after)
}

proof fn pending_again<W>(q:Map<u128,W>,after:Map<u128,W>,prior:Option<u128>,ticket:Option<u128>,
    next:u128,new:u128,live:Set<u128>,used:int,limit:usize,closed:bool,sending:bool)
    requires covers(q,live,next,used,limit,closed,sending),
        prior.is_some() ==> live.contains(prior.unwrap()),
        if queued(q,prior) {ticket==prior && after.dom()==q.dom() && new==next}
        else {
            !closed && ticket==Some(next) && after.dom()==q.dom().insert(next) && new==next+1
            && if sending {used==limit} else {used==0}
        },
    ensures covers(after,revised(live,prior,ticket),new,used,limit,closed,sending),
{
    if queued(q,prior) {
        assert(revised(live,prior,ticket) =~= live);
        assert(!q.is_empty());
    } else {
        if let Some(id)=prior {assert(!q.contains_key(id));}
        assert(after.dom().subset_of(revised(live,prior,ticket)));
    }
}

proof fn spent<W>(q:Map<u128,W>,live:Set<u128>,ticket:Option<u128>,next:u128)
    requires live_ok(q,live,next),!queued(q,ticket),
        ticket.is_some() ==> live.contains(ticket.unwrap()),
    ensures live_ok(q,remove_ticket(live,ticket),next),
        outstanding(q,remove_ticket(live,ticket))+(if ticket.is_some(){1int}else{0int})==outstanding(q,live),
{
    if let Some(id)=ticket {
        assert(live.difference(q.dom()).contains(id));
        assert(live.remove(id).difference(q.dom()) =~= live.difference(q.dom()).remove(id));
    }
}

fn send<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,value:&mut Option<T>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:u128,wn:&mut u128,
    ticket:&mut Option<u128>,observer:W,waited:bool,Ghost(rl):Ghost<Set<u128>>,Ghost(wl):Ghost<Set<u128>>)
    ->(out:(Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),old(value).is_some(),
        covers(old(readers)@,rl,rn,old(fifo)@.len() as int,limit,closed,false),
        covers(old(writers)@,wl,*old(wn),old(fifo)@.len() as int,limit,closed,true),
        may_poll(old(writers)@,*old(ticket),*old(wn),closed,old(fifo)@.len(),limit,true),old(ticket).is_some() ==> waited && wl.contains(old(ticket).unwrap()),
        !waited ==> closed || old(fifo)@.len()<limit,
    ensures !waited ==> out.3.is_none(),
        out.0.is_some() ==> *final(wn)==*old(wn),
        out.0.is_some() && !closed && !old(readers)@.is_empty() ==> out.2.is_some(),
        out.0.is_some() && waited && !closed && final(fifo)@.len()<limit && !old(writers)@.is_empty() ==> out.3.is_some(),
        watch_change(old(writers)@,final(writers)@,*final(ticket),Some(observer),out.1,out.3),
        removal(old(readers)@,final(readers)@,out.2),out.0.is_none() ==> out.2.is_none(),
        btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        covers(final(readers)@,rl,rn,final(fifo)@.len() as int,limit,closed,false),
        covers(final(writers)@,revised(wl,*old(ticket),*final(ticket)),*final(wn),
            final(fifo)@.len() as int,limit,closed,true),
        out.0.is_some()==final(value).is_none(),out.0.is_some()==final(ticket).is_none(),
        out.0.is_some()==(!queued(old(writers)@,*old(ticket)) && (closed || old(fifo)@.len()<limit)),
        out.0.is_none() ==> queued(final(writers)@,*final(ticket)),
        final(ticket).is_some() ==> *final(ticket)==*old(ticket) || *final(ticket)==Some(*old(wn)),
        match out.0 {
            None=>*final(value)==*old(value) && final(fifo)@==old(fifo)@,
            Some(Ok(()))=>!closed && final(fifo)@==old(fifo)@.push(old(value).unwrap()),
            Some(Err(v))=>closed && Some(v)==*old(value) && final(fifo)@==old(fifo)@,
        },
{
    let prior=*ticket;
    assert(fresh(writers@,*wn));
    let (result,old_wake)=send_cut(fifo,closed,limit,writers,wn,ticket,observer,value);
    if result.is_none() {
        proof {
            if !queued(old(writers)@,prior) {
                assert(writers@.dom() =~= old(writers)@.dom().insert(*old(wn)));
            }
            pending_again(old(writers)@,writers@,prior,*ticket,*old(wn),*wn,wl,
                fifo@.len() as int,limit,closed,true);
        }
        return (result,old_wake,None,None);
    }
    let ghost active=remove_ticket(wl,prior);
    proof {spent(writers@,wl,prior,*wn);}
    if closed {return (result,old_wake,None,None);}
    let read=pick(readers,rn,true,Ghost(rl));
    let pass=pass_writer(waited,fifo.len(),limit);
    let write=pick(writers,*wn,pass,Ghost(active));
    (result,old_wake,read,write)
}

fn receive<T,W>(fifo:&mut VecDeque<T>,closed:bool,limit:usize,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,rn:&mut u128,wn:u128,
    ticket:&mut Option<u128>,observer:W,Ghost(rl):Ghost<Set<u128>>,Ghost(wl):Ghost<Set<u128>>)
    ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        covers(old(readers)@,rl,*old(rn),old(fifo)@.len() as int,limit,closed,false),
        covers(old(writers)@,wl,wn,old(fifo)@.len() as int,limit,closed,true),
        may_poll(old(readers)@,*old(ticket),*old(rn),closed,old(fifo)@.len(),limit,false),old(ticket).is_some() ==> rl.contains(old(ticket).unwrap()),
    ensures out.0.is_some() ==> *final(rn)==*old(rn),
        out.0.is_some() && old(fifo)@.len()==limit && limit>0 && !old(writers)@.is_empty() ==> out.2.is_some(),
        watch_change(old(readers)@,final(readers)@,*final(ticket),Some(observer),out.1,None),
        removal(old(writers)@,final(writers)@,out.2),out.0.is_none() ==> out.2.is_none(),
        btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        covers(final(readers)@,revised(rl,*old(ticket),*final(ticket)),*final(rn),
            final(fifo)@.len() as int,limit,closed,false),
        covers(final(writers)@,wl,wn,final(fifo)@.len() as int,limit,closed,true),
        out.0.is_some()==final(ticket).is_none(),
        out.0.is_some()==(!queued(old(readers)@,*old(ticket)) && (closed || old(fifo)@.len()>0)),
        out.0.is_none() ==> queued(final(readers)@,*final(ticket)),
        final(ticket).is_some() ==> *final(ticket)==*old(ticket) || *final(ticket)==Some(*old(rn)),
        match out.0 {
            None=>final(fifo)@==old(fifo)@,
            Some(None)=>closed && old(fifo)@.len()==0 && final(fifo)@==old(fifo)@,
            Some(Some(v))=>old(fifo)@.len()>0 && v==old(fifo)@[0]
                && final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int),
        },
{
    let prior=*ticket;
    let before=fifo.len();
    assert(fresh(readers@,*rn));
    let (result,old_wake)=receive_cut(fifo,closed,limit,readers,rn,ticket,observer);
    if result.is_none() {
        proof {
            if !queued(old(readers)@,prior) {
                assert(readers@.dom() =~= old(readers)@.dom().insert(*old(rn)));
            }
            pending_again(old(readers)@,readers@,prior,*ticket,*old(rn),*rn,rl,
                fifo@.len() as int,limit,closed,false);
        }
        return (result,old_wake,None);
    }
    proof {spent(readers@,rl,prior,*rn);}
    let write=if before>0 {pick(writers,wn,start_writer(before,limit),Ghost(wl))} else {None};
    (result,old_wake,write)
}
}

verus! {
// The io_uring inbox drains an entire bounded FIFO instead of a single
// element. The same full-to-writable decision starts a writer chain.
fn receive_batch<T,W>(fifo:&mut VecDeque<T>,out:&mut VecDeque<T>,closed:bool,limit:usize,
    writers:&mut BTreeMap<u128,W>,wn:u128,Ghost(wl):Ghost<Set<u128>>)
    ->(result:(bool,Option<(u128,W)>))
    requires btree_map_wf(old(writers)),old(out)@.len()==0,
        covers(old(writers)@,wl,wn,old(fifo)@.len() as int,limit,closed,true),
    ensures removal(old(writers)@,final(writers)@,result.1),
        btree_map_wf(final(writers)),covers(final(writers)@,wl,wn,0,limit,closed,true),
        final(fifo)@.len()==0,final(out)@==old(fifo)@,result.0==(old(fifo)@.len()>0),
        result.1.is_some() ==> old(fifo)@.len()==limit,
        old(fifo)@.len()==limit && limit>0 && !old(writers)@.is_empty() ==> result.1.is_some(),
{
    let before=fifo.len();
    if !payload_transfer::batch(fifo,out) {return (false,None);}
    (true,pick(writers,wn,start_writer(before,limit),Ghost(wl)))
}
}
