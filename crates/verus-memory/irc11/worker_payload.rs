// Transfer an address-bearing job, not a precomputed result. The
// worker owns the only mutable permission to its initialized payload.
// This projection models a successful in-place clear. The std::pin
// adapter, destructive unwind, and user polling remain trusted.
include!("worker_reopen.rs");
use vstd::simple_pptr::PointsTo as PayloadPerm;
verus! {
struct Payload<F> {
    body:PPtr<Option<F>>,
    perm:Tracked<PayloadPerm<Option<F>>>,
}
impl<F> Payload<F> {
    spec fn owns(&self)->bool {
        self.perm@.pptr()==self.body && self.perm@.is_init()
    }
    spec fn live(&self)->bool {
        self.owns() && self.perm@.value().is_some()
    }
    fn new(value:F)->(p:Self)
        ensures p.live(),p.perm@.value()==Some(value),
    {
        let (body,perm)=PPtr::new(Some(value));
        Payload{body,perm}
    }
    fn reclaim(self)
        requires self.owns(),self.perm@.value().is_none(),
    {
        let absent=self.body.into_inner(self.perm);
        assert(absent.is_none());
    }
}
}

verus! {
// For this instantiation Cargo transports the initialized handle. The
// user outcome enters independently only when the owner polls. Return
// the empty payload right for later last-reference reclamation.
fn payload_round<F,H,T>(cell:&PCell<Option<Cargo<Payload<F>>>>,
        Tracked(token):Tracked<&mut PointsTo<Option<Cargo<Payload<F>>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,lease:Payload<F>,handle:H,value:Option<T>,
        parent:Option<usize>,early:bool,abandoned:bool,before:bool,clean:bool,
        free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>)
        ->(out:(Payload<F>,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>,u8,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),lease.live(),
        crossing(x,a,r),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,a.trace),
        admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        early ==> value.is_none(),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        out.0.owns(),out.0.body==lease.body,out.0.perm@.value().is_none(),
        out.1==handle,out.2==!early,
        out.3==if abandoned || !clean {None} else {value},
        out.4==if abandoned || !clean {value} else {None},
        out.5==if abandoned && before {None} else {parent},
        out.6==if abandoned && before {parent} else {None},
        out.7==if abandoned && before && !early {Some(r.byte)} else {None},
        src.previous|out.8==x.origin.mask[x.origin.release].next,
        dst.previous|out.9==a.trace.mask[a.trace.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        r.initial.gate.start.contains(x.initialized),a.trace.mask[a.next].end.contains(a.cleaned),
{
    let ghost pointer=lease.body;
    let (task,source,returned)=take_stolen(cell,Tracked(&mut *token),Some(lease),src,dst,
        Ghost(stage),Ghost(x),Ghost(a.trace));
    let task=accept_claim(Some(task),false).ok().unwrap().unwrap();
    proof {start_stolen(x,a,r);}
    assert(source==src.lane && task.credit.worker==dst.worker);
    let job=task.outcome;
    let mut credit=Some(task.credit.position);
    let mut receipt=Some(handle);
    let slot=receive_first(free,live,count,capacity,current,put,head,take,Ghost(set),Ghost(r));
    let (shard,byte)=routes::locate(slot);
    let enter=observed_poll(false);
    assert(enter);
    let Payload{body,perm}=job.unwrap();
    assert(body==pointer);
    let (perm,owner,run,seen,rejected,wake,removed,due,bit)=reply::finish_body(
        body,perm,&mut credit,&mut receipt,byte,value,Some(None),early,abandoned,before,clean,
        parent,dst.previous,Ghost(a.trace),Ghost(dst.lane));
    proof {carry_worker(a,r,current);}
    assert(credit.is_none() && receipt.is_none());
    let mut job=Some(Payload{body,perm});
    let retired=take_job(&mut job,false).unwrap();
    assert(job.is_none() && retired.body==pointer);
    let ghost id=old(free)@.last();
    let debt=guard_finish(previous,slot,capacity,shard,live,free,count,Ghost(set.insert(id)),
        Ghost(r.after_begin),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    proof {
        assert(!debt);
        assert(free@ =~= old(free)@);
        assert(set.insert(id).remove(id) =~= set);
    }
    (retired,owner,run,seen,rejected,wake,removed,due,returned,bit)
}
}
