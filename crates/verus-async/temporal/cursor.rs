#![feature(proc_macro_hygiene)]
// Rank zero is terminal disposition, including discard after cancellation.
// One is a dispatched syscall, ranks 2..capacity+1 are FIFO positions.
// Waiting for admission holds the serial lease and has rank capacity+2.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/support/owned_cursor.rs");
mod serial {include!("serial.rs");}

verus! {
spec fn cursor_step()->ActionPred<nat>{ |n:nat,m:nat|m<=n }
spec fn service()->ActionPred<nat>{ |n:nat,m:nat|m<n }
spec fn within(n:nat)->StatePred<nat>{ |s:nat|s<=n }

fn admit_cursor<T>(q:&mut VecDeque<T>,closed:bool,cap:usize,loan:T)->(ret:Option<T>)
    requires old(q)@.len()<=cap,
    ensures ret.is_some() ==> ret==Some(loan) && final(q)@==old(q)@,
        ret.is_none() ==> final(q)@==old(q)@.push(loan),
        cursor_step()(cap as nat+2,if closed {0nat} else if ret.is_some(){cap as nat+2} else {old(q)@.len()+2}),
        service()(cap as nat+2,if closed {0nat} else if ret.is_some(){cap as nat+2} else {old(q)@.len()+2})
            <==> closed || old(q)@.len()<cap,
{
    jobs::admit(q,closed,cap,loan)
}

fn later_job<T>(q:&mut VecDeque<T>,closed:bool,cap:usize,loan:T,Ghost(pos):Ghost<nat>)
    requires pos<old(q)@.len()<=cap,
    ensures final(q)@[pos as int]==old(q)@[pos as int],pos<final(q)@.len(),cursor_step()(pos+2,pos+2),
{
    let _=jobs::admit(q,closed,cap,loan);
}

fn advance_cursor<T>(q:&mut VecDeque<T>,closed:bool,Ghost(pos):Ghost<nat>)->(out:T)
    requires pos<old(q)@.len(),
    ensures old(q)@==seq![out]+final(q)@,service()(pos+2,pos+1),final(q)@.len()+1==old(q)@.len(),
        pos==0 ==> out==old(q)@[pos as int],
        pos>0 ==> pos-1<final(q)@.len() && final(q)@[pos-1]==old(q)@[pos as int],
{
    let out=jobs::dispatch(q,closed);
    assert(old(q)@ =~= seq![out]+q@);
    out
}

// The queued payload carries a descriptor reference, a permit and an
// initialized buffer. Other workers may already own the preceding jobs.
// The buffer image here is the one returned by the single syscall.
fn dispatch_loan<W,E>(q:&mut VecDeque<(PPtr<W>,PPtr<W>,PPtr<Vec<u8>>)>,
    peers:&mut VecDeque<(PPtr<W>,PPtr<W>,PPtr<Vec<u8>>)>,
    file:W,permit:W,bytes:Vec<u8>,reported:Result<usize,E>,abandoned:bool,cap:usize)
    ->(out:(W,W,Vec<u8>,Result<Option<usize>,E>,bool))
    requires old(q)@.len()<cap,old(peers)@.len()==0,
    ensures final(peers)@==old(q)@,final(q)@.len()==0,out.0==file,out.1==permit,out.2==bytes,out.4==abandoned,
        out.3==match reported {Ok(n)=>Ok(if n<=bytes.len(){Some(n)}else{None}),Err(e)=>Err(e)},
{
    let (f,Tracked(fr))=PPtr::new(file);
    let (p,Tracked(pr))=PPtr::new(permit);
    let (guard,p)=serial::selected(p);
    let size=bytes.len();
    let (b,Tracked(br))=PPtr::new(bytes);
    let job=(f,p,b);
    let retry=admit_cursor(q,false,cap,job);
    assert(retry.is_none());
    let ghost work=q@;
    assert(peers@+q@ =~= work);
    while q.len()>1
        invariant work==old(q)@.push(job),peers@+q@==work,q@.len()>0,q@[q@.len()-1]==job,
        decreases q.len(),
    {
        let ghost pos=(q@.len()-1) as nat;
        let item=advance_cursor(q,false,Ghost(pos));
        peers.push_back(item);
        assert(peers@+q@ =~= work);
    }
    assert(peers@.len()==old(q)@.len());
    assert forall|i:int|0<=i<peers@.len() implies #[trigger] peers@[i]==old(q)@[i] by {
        assert((peers@+q@)[i]==peers@[i]);
        assert(work[i]==old(q)@[i]);
    }
    assert(peers@ =~= old(q)@);
    let (fd,serial,loan)=advance_cursor(q,false,Ghost(0nat));
    let result=finish_cursor(loan,size,reported);
    let (released,returned,payload)=release_cursor(fd,serial,result,Tracked(fr),Tracked(pr));
    let returned=serial::finish(guard,returned);
    let sender=if abandoned {Slot::Closed} else {Slot::Empty};
    let (mut slot,discard,_)=settle(sender,Ok::<_,()>(payload));
    assert(service()(1,if slot is Empty {1nat} else {0nat}));
    let lost=discard.is_some();
    let (owner,status)=match discard {
        Some(v)=>v,
        None=>take(&mut slot).unwrap(),
    };
    (released,returned,owner.into_inner(Tracked(br)),status,lost)
}

// Requires eventual admission or closure, fair dispatch, terminating
// syscalls and reply disposition. A pending admission may be withdrawn.
proof fn cursor_progress(model:TempPred<nat>,capacity:nat)
    requires model.entails(always(lift_action(cursor_step()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(within(capacity+2)).leads_to(lift_state(within(0)))),
{
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=|s:nat|0<s<=n;
        let b=within((n-1) as nat);
        assert forall|s:nat| #[trigger] a(s) implies enabled(service())(s) by {assert(service()(s,0));}
        wf1(model,cursor_step(),service(),a,b);
        entails_implies_leads_to(model,lift_state(b),lift_state(b));
        or_leads_to(model,lift_state(a),lift_state(b),lift_state(b));
        entails_implies_leads_to(model,p(n),lift_state(a).or(lift_state(b)));
        leads_to_trans(model,p(n),lift_state(a).or(lift_state(b)),lift_state(b));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(capacity+2).leads_to(p(0))));
}
}

verus! {
proof fn serialized_progress(model:TempPred<nat>,keys:Set<u128>,id:u128,capacity:nat)
    requires model.entails(always(lift_action(cursor_step()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(within(serial::rank(keys,id,capacity))).leads_to(lift_state(within(0)))),
{
    cursor_progress(model,(serial::rank(keys,id,capacity)-2) as nat);
}
}
