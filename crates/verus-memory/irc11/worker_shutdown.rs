// On a parked seat the owner closes the FIFO and retires the gate
// before invoking the job destructor. No reuse or later wake is needed.
include!("worker_demand.rs");

verus! {
fn shutdown_parked<F,H>(job:&mut Option<Payload<F>>,registry:counter::Registry<F>,
        credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,handle:H,parent:Option<usize>,
        prior:u8,mask:u8,clean:bool,upgrade:bool,worker_first:bool,copies:usize,
        Ghost(f):Ghost<Flow>,Ghost(j):Ghost<int>,Ghost(init):Ghost<ThreadView>,Ghost(id):Ghost<u8>,
        Ghost(end):Ghost<Rmw<u8>>,Ghost(retired):Ghost<Seat>,Ghost(a):Ghost<LeaseTrace>,
        Ghost(lane):Ghost<usize>,Ghost(epoch):Ghost<nat>,Ghost(words):Ghost<nat>)
        ->(out:(H,Option<usize>,u8,bool,Ghost<counter::Disposal<F>>))
    requires words>0,copies<usize::MAX,old(job).is_some(),old(job).unwrap().live(),
        registry.valid(old(job).unwrap()),*old(worker)==Some(Some(id)),old(credit).is_some(),
        old(credit).unwrap()==lane as int*7+a.index,holds(a),mask==a.mask[a.release].previous,
        physical(f,j),first_close(f.q,j,init),f.ops[j]==Change::Close,id<7,
        f.frames[j].post[id as int]==initial(retired.generation),
        between(f.frames[j].post[id as int],retired,Event::Retire(end)),prior==end.previous,
        end.start.contains(f.q[j].end),a.mask[a.release].start.contains(end.end),
    ensures final(job).is_none(),final(credit).is_none(),final(worker).is_none(),
        out.0==handle,out.1==parent,mask|out.2==a.mask[a.release].next,out.3 ==> upgrade,
        out.4@.closed(),out.4@.address==old(job).unwrap().body,
        !retired.draining && retired.gate==RETIRED,
        a.mask[a.release].start.contains(f.q[j].end),
        demand_step()(dormant(epoch,words),request(epoch,words,Turn::Cleaning,false)),
        demand_step()(request(epoch,words,Turn::Cleaning,false),request(epoch,words,Turn::Resolved,false)),
        demand_step()(request(epoch,words,Turn::Resolved,false),request(epoch,words,Turn::Taken,false)),
{
    let debt=retirement(prior,Ghost(f.frames[j].post[id as int]),Ghost(retired),Ghost(end),Ghost(false));
    assert(!debt);
    proof {
        retained(end);
        ThreadView::contains_trans(end.end,end.start,f.q[j].end);
        ThreadView::contains_trans(a.mask[a.release].start,end.end,f.q[j].end);
    }
    let Payload{body,perm}=job.take().unwrap();
    let mut receipt=Some(handle);
    let (right,owner,old_waker,wake,bit)=reply::drop_body(body,perm,credit,&mut receipt,worker,clean,
        parent,mask,Ghost(a),Ghost(lane));
    assert(old_waker==Some(id));
    let empty=Payload{body,perm:right};
    proof {counter::same_storage(registry,old(job).unwrap(),empty);}
    let (won,disposed)=counter::observer_lifetime(registry,empty,upgrade,worker_first,copies);
    (owner,wake,bit,won,disposed)
}
}
