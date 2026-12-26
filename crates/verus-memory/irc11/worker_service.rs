// The temporal task and physical cursor definitions are shared.
// Use the word-local trace with distance zero at the commit cuts.
// Separate cursor and contention steps refine the same Work relation.
include!("worker_tour.rs");
mod combined {
    use vstd::prelude::*;
    use super::phase::{Abort,legal};
    use super::service::{Task,task_rank,step_task};
    use super::tour::{Tour,visit,routed,turns,route_bound,advance_tour};
    include!("../../verus-async/proofs/shared/worker_service.rs");
}
use combined::{Work,aligned,execute,serves as serves_job,work_rank,work_descent};
verus! {
spec fn trace_work(r:Resume,k:int,words:nat)->Work {
    let search=if r.put<=k<r.take {searching(r.f.q[k].next,r.id)}
        else {Search{selected:true,depth:0,ahead:0}};
    Work{task:point(r,k),tour:Tour{search,distance:0,words}}
}

#[verifier::spinoff_prover]
proof fn work_at(r:Resume,k:int,words:nat)
    requires resuming(r),r.put-3<=k<=r.take+3,words>0,
    ensures aligned(trace_work(r,k,words)),
{
    if r.put<=k<r.take {
        // Limit the physical trace quantifiers to the resident branch.
        let f=r.f;
        assert(probe::valid(searching(f.q[k].next,r.id))
            && phase::legal(projected(f.q[k].next,r.id))) by {
            reveal(linked);
            assert(physical(f,k));
            assert(pending_byte(f,r.id,r.put,k));
            probe_ready(f,r.id,r.put,k);
            pending_rank(f,r.id,r.put,k);
        }
    }
}

#[verifier::spinoff_prover]
proof fn packed_probe(r:Resume,k:int)
    requires resuming(r),r.put<k<=r.take,
    ensures ({
        let a=searching(r.f.q[k-1].next,r.id);
        let b=selected_or_waiting(r.f,r.id,k);
        &&& (r.f.ops[k]==Change::Pop(r.id))==(k==r.take)
        &&& if r.f.ops[k]==Change::Close {a==b} else {probe::attempt()(a,b)}
    }),
{
    reveal(linked);
    let f=r.f;
    let a=searching(f.q[k-1].next,r.id);
    let b=selected_or_waiting(f,r.id,k);
    assert(physical(f,k));
    assert(pending_byte(f,r.id,r.put,k-1));
    if k<r.take {
        assert(pending_byte(f,r.id,r.put,k));
        assert(f.ops[k]!=Change::Pop(r.id));
    }
    link(f.q[k-1],f.q[k]);
    match f.ops[k] {
        Change::Pop(_)=>{hit_step(f,r.id,r.put,k);}
        Change::Push(_)=>{
            assert forall|x:int|k-1<x<=k implies #[trigger] f.ops[x] is Push by {assert(x==k);}
            depth_growth(f,r.id,r.put,k-1,k);
            probe_ready(f,r.id,r.put,k-1);
            probe_ready(f,r.id,r.put,k);
            assert(probe::miss(a,b));
        },
        Change::Close=>{
            derive(f,k);
            assert(transition(f.q[k],f.ops[k],f.wakes[k]));
            assert(a==b);
        },
    }
}

proof fn packed_service(r:Resume,k:int,words:nat)
    requires resuming(r),r.put<k<=r.take,words>0,
    ensures execute()(trace_work(r,k-1,words),trace_work(r,k,words)),
{
    let f=r.f;
    let a=trace_work(r,k-1,words);
    let b=trace_work(r,k,words);
    work_at(r,k-1,words);
    work_at(r,k,words);
    shifted_receipt(r,k);
    packed_probe(r,k);
    assert(selected_or_waiting(f,r.id,k)==b.tour.search);
    if f.ops[k]==Change::Close {assert(a==b);}
    else {assert(tour::visit()(a.tour,b.tour));}
}

spec fn refined_step(r:Resume,k:int,words:nat)->bool {
    let a=trace_work(r,k-1,words);
    let b=trace_work(r,k,words);
    &&& aligned(a) && aligned(b)
    &&& execute()(a,b) && work_rank(b)<=work_rank(a)
    &&& a!=b ==> work_rank(b)<work_rank(a)
}

proof fn work_trace(r:Resume,words:nat)
    requires resuming(r),words>0,
    ensures work_rank(trace_work(r,r.put-3,words))==15*(13*words+1),
        work_rank(trace_work(r,r.take+3,words))==0,
        forall|k:int|r.put-3<k<=r.take+3 ==> #[trigger] refined_step(r,k,words),
{
    cancellation_trace(r);
    work_at(r,r.take+3,words);
    assert(point(r,r.take+3).phase==Turn::Taken);
    combined::observed(trace_work(r,r.take+3,words));
    assert(tour::turns(trace_work(r,r.put-3,words).tour)==0);
    assert forall|k:int|r.put-3<k<=r.take+3 implies #[trigger] refined_step(r,k,words) by {
        let a=trace_work(r,k-1,words);
        let b=trace_work(r,k,words);
        work_at(r,k-1,words);
        work_at(r,k,words);
        assert(service_step(r,k));
        if r.put<k<=r.take {packed_service(r,k,words);}
        else {assert(serves_job()(a,b));}
        if a!=b {work_descent(a,b);}
    }
}
}

verus! {
// Other jobs can run between these two matching receives. The roster
// arguments describe the final owner cut, not a frozen global pool.
fn abort_pending<F,H,T>(early_upgrade:bool,embedded:bool,worker_first:bool,copies:usize,
        job:&mut Option<Payload<F>>,credit:&mut Option<usize>,handle:H,
        mut worker:Option<Option<u8>>,parent:Option<usize>,id:usize,capacity:usize,
        lane:usize,old_mask:u8,old_head:u64,old_take:Result<u64,u64>,prior:u8,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Resume>,Ghost(a):Ghost<Admission>)
        ->(out:(bool,H,Option<T>,Option<usize>,u8,Ghost<counter::Disposal<F>>))
    requires copies<usize::MAX,old(job).is_some(),old(job).unwrap().live(),worker.is_some(),
        old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.trace.index,
        reuse_after(a.trace,a.next),old_mask==a.trace.mask[a.trace.release].previous,
        a.trace.mask[a.trace.release].start.contains(a.cleaned),
        a.cleaned.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].begin].end),
        r.finish.start.contains(a.trace.mask[a.trace.release].end),
        resuming(r),old_head==r.f.q[r.old].previous,old_take==Ok(old_head),
        current==r.f.q[r.put].previous,put==Ok(current),
        prior==r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].previous,
        head==r.f.q[r.take].previous,take==Ok(head),previous==r.finish.previous,
        id%7==r.id,*old(live)>0,old(free)@.no_duplicates(),
        roster(set,(id/7) as usize,capacity,old(free)@),set.contains(id),set.len()==*old(count),
    ensures final(job).is_none(),final(credit).is_none(),
        task_rank(point(r,r.put-3))==15,task_rank(point(r,r.take+3))==0,
        ({
            let words=(capacity as nat+6)/7;
            &&& work_rank(trace_work(r,r.put-3,words))==15*(13*words+1)
            &&& work_rank(trace_work(r,r.take+3,words))==0
            &&& forall|k:int|r.put-3<k<=r.take+3 ==> #[trigger] refined_step(r,k,words)
        }),
        forall|k:int|r.put-3<k<=r.take+3 ==> #[trigger] service_step(r,k),
        out.0 ==> early_upgrade,out.5@.closed(),out.5@.address==old(job).unwrap().body,
        out.1==handle,out.2.is_none(),out.3==parent,
        old_mask|out.4==a.trace.mask[a.trace.release].next,
        a.trace.mask[a.next].end.contains(a.cleaned),
        a.trace.mask[a.next].end.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
        final(free)@==old(free)@.push(id),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),*final(count)+1==*old(count),
        source(r.f.q,carries_byte(r.id),r.put,r.take),
        r.f.frames[r.old].post[r.id as int].generation==r.retired.generation,
        consumed(r.f,r.put,r.take)<=7,
        r.finish.start.contains(r.f.wakes[r.put].gate[r.f.wakes[r.put].claim].start),
{
    let registry=counter::bind(job.as_ref().unwrap(),embedded);
    let (shard,byte)=routes::locate(id);
    let selected=take_owner(old_head,old_take,Ghost(r.f),Ghost(r.old)).unwrap();
    assert(selected==byte);
    let Payload{body,perm}=job.take().unwrap();
    let (wake,perm)=reply::pending_abort(body,perm,credit,&mut worker,byte,parent);
    *job=Some(Payload{body,perm});
    let gone=take_job(job,true);
    assert(gone.is_none() && job.is_some() && credit.is_some());
    let next=repost_cancelled(wake,prior,current,put,head,take,Ghost(r));
    assert(next==byte);
    let mut receipt=Some(handle);
    let Payload{body,perm}=job.take().unwrap();
    let (perm,owner,run,seen,discard,waker,removed,due,bit)=reply::finish_body(
        body,perm,credit,&mut receipt,byte,None::<T>,worker,true,false,false,true,
        parent,old_mask,Ghost(a.trace),Ghost(lane));
    assert(!run && discard.is_none() && removed.is_none() && due.is_none() && receipt.is_none());
    *job=Some(Payload{body,perm});
    proof {
        sees_cleanup(a.trace,a.next,a.cleaned);
        repoll_visibility(r);
        let w=r.f.wakes[r.put];
        let issued=w.gate[w.claim].start;
        ThreadView::contains_trans(a.cleaned,w.gate[w.begin].end,issued);
        ThreadView::contains_trans(a.trace.mask[a.next].end,a.cleaned,issued);
    }
    let empty=take_job(job,false).unwrap();
    let debt=guard_finish(previous,id,capacity,shard,live,free,count,Ghost(set),
        Ghost(r.active),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    assert(!debt);
    proof {
        cancellation_trace(r);
        assert(id<capacity);
        let words=(capacity as nat+6)/7;
        assert(words>0);
        work_trace(r,words);
    }
    proof {counter::same_storage(registry,old(job).unwrap(),empty);}
    let (upgraded,disposed)=counter::observer_lifetime(registry,empty,early_upgrade,worker_first,copies);
    (upgraded,owner,seen,waker,bit,disposed)
}
}

verus! {
// Insert arbitrary physical visits between the commit cuts. A
// non-target advance or a failed CAS charges the tour component while
// the projected task remains in the same Published phase.
spec fn scheduled(t:Tour,left:nat)->Work {
    let phase=if t.search.selected {Turn::Claimed} else {Turn::Published(t.search.ahead)};
    Work{task:Task{phase,remaining:left},tour:t}
}

proof fn lift_visit(s:Tour,t:Tour,left:nat)
    requires tour::visit()(s,t),
    ensures serves_job()(scheduled(s,left),scheduled(t,left)),
        work_rank(scheduled(t,left))<work_rank(scheduled(s,left)),
        t.search.selected ==> scheduled(t,left).task.phase==Turn::Claimed,
        !t.search.selected && t.search.ahead==s.search.ahead ==>
            scheduled(t,left).task==scheduled(s,left).task,
{
    let a=scheduled(s,left);
    let b=scheduled(t,left);
    assert(aligned(a) && aligned(b));
    if a.task!=b.task {
        assert(probe::take(s.search,t.search));
        assert(phase::owner_service()(a.task.phase,b.task.phase));
    }
    work_descent(a,b);
}
}
