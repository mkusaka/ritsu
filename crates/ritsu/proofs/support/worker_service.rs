// Two projections of the same pool steps as Jobs. Parked excludes waiters
// selected but not yet scheduled. A notice belongs to the unlocking caller,
// not to a particular job or waiter. It can arrive arbitrarily late.
verus! {
struct Service {
    parked:nat,
    due:nat,
}
impl Service {
    spec fn covers(self,live:int,busy:int,queued:nat) -> bool {
        &&& 0 <= busy
        &&& self.parked + busy <= live
        &&& queued > 0 ==> live > 0 && (self.parked < live || self.due > 0)
    }
    spec fn notice(self,send:bool) -> Self {
        Service { due:if send {self.due+1} else {self.due}, ..self }
    }
    spec fn wait(self) -> Self { Service { parked:self.parked+1, ..self } }
    spec fn wake(self) -> Self { Service { parked:if self.parked==0 {0} else {(self.parked-1) as nat}, ..self } }
}

proof fn no_workers()
    ensures (Service{parked:0,due:0}).covers(0,0,0),
        forall|n:usize| (Service{parked:0,due:0}).covers(n as int,0,0),
{}

// notify_one selects a sleeper if any remain. Timeouts and spurious
// returns need no notice. A broadcast can select all remaining sleepers.
proof fn deliver_notice(a:Service,live:int,busy:int,q:nat)
    requires a.covers(live,busy,q),a.due>0,
    ensures (Service{due:(a.due-1) as nat,..a.wake()}).covers(live,busy,q),
        q>0 ==> a.wake().parked<live,
{}
proof fn other_wake(a:Service,live:int,busy:int,q:nat,n:nat)
    requires a.covers(live,busy,q),n<=a.parked,
    ensures (Service{parked:n,..a}).covers(live,busy,q),
{}

fn elastic_offer<J,E>(s:&mut PoolState<J>,j:J,spawn:impl Fn(usize)->Result<(),E>,
    Ghost(a):Ghost<Service>)->(r:Result<(),(E,J)>)
    requires old(s).valid(),a.covers(old(s).threads as int,old(s).busy(),old(s).queue@.len()),
        forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures a.notice(r.is_ok()).covers(final(s).threads as int,final(s).busy(),final(s).queue@.len()),
        r.is_err() ==> r.unwrap_err().1==j && final(s).queue@.len()==0 && old(s).threads==0,
        r.is_ok() ==> final(s).queue@==old(s).queue@.push(j) &&
            (final(s).threads==old(s).threads || final(s).threads<=old(s).limit) && final(s).threads>0,
{
    s.admit(j,spawn)
}

fn elastic_look<J>(s:&mut PoolState<J>,expired:bool,Ghost(a):Ghost<Service>)->(r:Next<J>)
    requires old(s).valid(),a.covers(old(s).threads as int,old(s).busy(),old(s).queue@.len()),
        a.parked<old(s).idle,
    ensures (if r is Wait {a.wait()} else {a}).covers(final(s).threads as int,final(s).busy(),final(s).queue@.len()),
        old(s).queue@.len()>0 ==> r is Run && final(s).queue@.len()+1==old(s).queue@.len(),
{ s.next(expired) }

fn elastic_resize<J,E>(s:&mut PoolState<J>,limit:usize,spawn:impl Fn(usize)->Result<(),E>+Copy,
    Ghost(a):Ghost<Service>)
    requires old(s).valid(),a.covers(old(s).threads as int,old(s).busy(),old(s).queue@.len()),
        limit>0,forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures a.covers(final(s).threads as int,final(s).busy(),final(s).queue@.len()),
{ s.resize(limit,spawn); }

fn elastic_return<J>(s:&mut PoolState<J>,Ghost(a):Ghost<Service>)
    requires old(s).valid(),a.covers(old(s).threads as int,old(s).busy(),old(s).queue@.len()),old(s).busy()>0,
    ensures a.covers(final(s).threads as int,final(s).busy(),final(s).queue@.len()),a.parked<final(s).idle,
{ s.returned(); }

// Fixed workers have no competing async readers. Registered includes
// selected sleepers until resume under the mutex, so signal can overcount.
fn fixed_push<J>(q:&mut VecDeque<J>,closed:bool,cap:usize,j:J,registered:usize,
    Ghost(a):Ghost<Service>,Ghost(live):Ghost<usize>,Ghost(busy):Ghost<nat>)
    ->(r:(Option<J>,bool))
    requires a.covers(live as int,busy as int,old(q)@.len()),a.parked<=registered,
        !closed ==> live>0,old(q)@.len()<=cap,
    ensures a.notice(r.1).covers(live as int,busy as int,final(q)@.len()),
        r.0.is_some() ==> r.0==Some(j) && !r.1 && final(q)@==old(q)@,
        r.0.is_none()==(!closed && old(q)@.len()<cap),
        r.0.is_none() ==> final(q)@==old(q)@.push(j),
{
    let refused=jobs::admit(q,closed,cap,j);
    let notify=refused.is_none() && sleeper_steps::signal(registered);
    (refused,notify)
}

fn fixed_look<J>(q:&mut VecDeque<J>,closed:bool,registered:&mut usize,
    Ghost(a):Ghost<Service>,Ghost(live):Ghost<usize>,Ghost(busy):Ghost<nat>)->(r:Next<J>)
    requires a.covers(live as int,busy as int,old(q)@.len()),a.parked<=*old(registered),
        *old(registered)+busy<live,
    ensures match r {
        Next::Run(_) => a.covers(live as int,busy as int+1,final(q)@.len()) && final(q)@.len()+1==old(q)@.len()
            && *final(registered)==*old(registered),
        Next::Wait => old(q)@.len()==0 && !closed && a.wait().covers(live as int,busy as int,final(q)@.len())
            && *final(registered)==*old(registered)+1,
        Next::Exit => old(q)@.len()==0 && closed && a.covers(live-1,busy as int,final(q)@.len())
            && *final(registered)==*old(registered),
    },
{
    if sleeper_steps::enroll(registered,q.len(),closed) { return Next::Wait; }
    match jobs::consume(q,closed) { Ok(j)=>Next::Run(j),Err(_)=>Next::Exit }
}

fn reacquire(registered:&mut usize,Ghost(a):Ghost<Service>,Ghost(live):Ghost<usize>,Ghost(busy):Ghost<nat>)
    requires a.parked<*old(registered),*old(registered)+busy<=live,
    ensures a.parked<=*final(registered),*final(registered)+busy<live,
{ sleeper_steps::resume(registered); }

proof fn fixed_return(a:Service,live:usize,busy:nat,q:nat,registered:usize)
    requires a.covers(live as int,busy as int,q),busy>0,registered+busy<=live,
    ensures a.covers(live as int,busy-1,q),registered+busy-1<live,
{}

// Closing changes neither the service debt nor the queue. The broadcast
// only helps; before it arrives the old enqueue obligations still suffice.
fn fixed_shutdown(closed:&mut bool,Ghost(a):Ghost<Service>,Ghost(live):Ghost<usize>,
    Ghost(busy):Ghost<nat>,Ghost(q):Ghost<nat>)
    requires a.covers(live as int,busy as int,q),
    ensures *final(closed),a.covers(live as int,busy as int,q),
{ let _=jobs::seal(closed); }

// Count replies at publication/closure, not at a subsequent worker return.
// Index by admission, so equal values and equal panic payloads are harmless.
impl<J> Jobs<J> {
    spec fn replies(self,done:Set<int>) -> bool {
        &&& forall|i:int| #[trigger] done.contains(i) ==> 0<=i<self.head
        &&& forall|i:int| 0<=i<self.head && !self.running.contains(i) ==> #[trigger] done.contains(i)
    }
}

proof fn empty_replies<J>()
    ensures (Jobs::<J>{accepted:Seq::empty(),head:0,running:Set::empty()}).replies(Set::empty()),
{}

proof fn queued_reply<J>(h:Jobs<J>,done:Set<int>,j:J)
    requires h.replies(done),h.head<=h.accepted.len(),
    ensures h.push(j).replies(done),!done.contains(h.accepted.len() as int),
{}

proof fn claimed_reply<J>(h:Jobs<J>,done:Set<int>,q:Seq<J>,busy:int,cap:usize)
    requires h.replies(done),h.fits(q,busy,cap),q.len()>0,
    ensures h.claim().replies(done),h.claim().running.contains(h.head as int),
        !done.contains(h.head as int),!h.running.contains(h.head as int),
        q[0]==h.accepted[h.head as int],
{ claim(h,q,busy,cap); }

// Either pool can have other admissions, claims, replies and exits between
// these two cuts. A worker cannot return with its own reply outstanding.
proof fn after_reply<J>(h:Jobs<J>,done:Set<int>,i:int,q:Seq<J>,busy:int,cap:usize)
    requires h.replies(done),h.fits(q,busy,cap),h.running.contains(i),done.contains(i),
    ensures h.finish(i).replies(done),h.finish(i).fits(q,busy-1,cap),
        !h.finish(i).running.contains(i),
        q.len()==0 && busy==1 ==> forall|k:int| 0<=k<h.accepted.len() ==> #[trigger] done.contains(k),
{
    finish(h,q,i,busy,cap);
    if q.len()==0 && busy==1 { assert(h.finish(i).running =~= Set::<int>::empty()); }
}

// A set alone would hide duplicate publications. Keep an append-only
// witness in settlement order, which need not agree with claim order.
proof fn record_reply(log:Seq<int>,i:int)
    requires log.no_duplicates(),!log.to_set().contains(i),
    ensures log.push(i).no_duplicates(),log.push(i).to_set()==log.to_set().insert(i),
{
    assert(!log.contains(i));
    assert(log.push(i).no_duplicates());
    log.lemma_push_to_set_commute(i);
}

fn shared_reply<J,T,E>(reply:&mut Slot<Result<T,E>>,result:Result<T,E>,
    Ghost(h):Ghost<Jobs<J>>,Ghost(log):Ghost<Seq<int>>,Ghost(i):Ghost<int>)
    ->(out:Result<(),Result<T,E>>)
    requires h.replies(log.to_set()),h.running.contains(i),0<=i<h.head,!(*old(reply) is Full),
        log.no_duplicates(),!log.to_set().contains(i),
    ensures h.replies(log.push(i).to_set()),log.push(i).no_duplicates(),log.push(i).to_set().contains(i),
        if *old(reply) is Empty { *final(reply)==Slot::Full(result) && out.is_ok() }
        else { *final(reply)==Slot::<Result<T,E>>::Closed && out==Err(result) },
{
    proof { record_reply(log,i); }
    publish(reply,result)
}

fn private_reply<J,T,E>(reply:Slot<T>,result:Result<T,E>,
    Ghost(h):Ghost<Jobs<J>>,Ghost(log):Ghost<Seq<int>>,Ghost(i):Ghost<int>)
    ->(out:(Slot<T>,Option<T>,Option<E>))
    requires h.replies(log.to_set()),h.running.contains(i),0<=i<h.head,!(reply is Full),
        log.no_duplicates(),!log.to_set().contains(i),
    ensures h.replies(log.push(i).to_set()),log.push(i).no_duplicates(),log.push(i).to_set().contains(i),
        match result {
            Ok(v)=>out.2.is_none() && if reply is Empty {out.0==Slot::Full(v) && out.1.is_none()}
                else {out.0==Slot::<T>::Closed && out.1==Some(v)},
            Err(e)=>out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(e),
        },
{
    proof { record_reply(log,i); }
    settle(reply,result)
}

// Rejection never issued a FIFO position. The unpublished sender is dropped
// instead. This is closure of the private slot, not delivery to the caller.
fn refused_reply<T>(slot:&mut Slot<T>)
    requires *old(slot) is Empty,
    ensures *final(slot) is Closed,
{ let _=close(slot); }

// Elastic pools start empty. Run one job first to obtain an idle worker.
fn elastic_gap(j:u8) {
    let mut s=PoolState::new(1);
    let spawn=|_id:usize| -> (r:Result<(),()>) ensures r.is_ok() { Ok(()) };
    let first=s.admit(j,spawn);
    assert(first.is_ok());
    let run=s.next(false);
    assert(run is Run);
    s.returned();
    let wait=s.next(false);
    assert(wait is Wait);
    let ghost a=Service{parked:1,due:0};
    let next=elastic_offer(&mut s,j,spawn,Ghost(a));
    assert(next.is_ok() && s.queue@.len()==1 && s.threads==1);
    assert(a.parked<s.threads || a.notice(next.is_ok()).due>0);
}

// Smallest unlock cut: one fixed worker asleep, one accepted job. There
// is no selected worker yet. The control asks for worker-only coverage.
fn unlock_gap(j:u8) {
    let mut q=VecDeque::new();
    let mut registered=0usize;
    let ghost a=Service{parked:0,due:0};
    let wait=fixed_look(&mut q,false,&mut registered,Ghost(a),Ghost(1usize),Ghost(0nat));
    assert(wait is Wait);
    let (refused,send)=fixed_push(&mut q,false,1,j,registered,Ghost(a.wait()),Ghost(1usize),Ghost(0nat));
    assert(refused.is_none() && q@.len()==1 && send);
    assert(a.wait().parked<1 || a.wait().notice(send).due>0);
}
}
