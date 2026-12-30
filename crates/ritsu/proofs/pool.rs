#![feature(proc_macro_hygiene)]
include!("blocking.rs");
#[path = "../src/sleeper_steps.rs"]
mod sleeper_steps;
include!("support/worker_service.rs");
#[path = "../src/blocking/elastic_steps.rs"]
mod steps;
#[path = "../src/blocking/locked.rs"]
mod locked;
use locked::{State as PoolState,Next};

verus! {
// Number admissions by position, not by equality of closures or results. Jobs
// below head and absent from running have settled. No completed position can
// be claimed again. Identification of the executing closure with its ticket
// relies on the move of the FnOnce and its unique reply sender.
struct Jobs<J> {
    accepted:Seq<J>,
    head:nat,
    running:Set<int>,
}
impl<J> Jobs<J> {
    spec fn fits(self,q:Seq<J>,busy:int,cap:usize) -> bool {
        &&& q.len() <= cap
        &&& self.head <= self.accepted.len()
        &&& q == self.accepted.skip(self.head as int)
        &&& self.running.len() == busy
        &&& forall|i:int| #[trigger] self.running.contains(i) ==> 0 <= i < self.head
    }
    spec fn push(self,j:J) -> Self { Jobs { accepted:self.accepted.push(j), ..self } }
    spec fn claim(self) -> Self {
        Jobs { running:self.running.insert(self.head as int), head:self.head + 1, ..self }
    }
    spec fn finish(self,i:int) -> Self { Jobs { running:self.running.remove(i), ..self } }
    spec fn rank(self,i:int) -> int { i - self.head }
    spec fn settled(self,i:int) -> bool { 0 <= i < self.head && !self.running.contains(i) }
    spec fn pool(self,s:PoolState<J>,cap:usize,high:usize) -> bool {
        &&& s.valid() && s.threads <= high && s.limit <= high
        &&& self.fits(s.queue@,s.busy(),cap)
    }
}

proof fn append<J>(h:Jobs<J>,q:Seq<J>,j:J,busy:int,cap:usize)
    requires h.fits(q,busy,cap), q.len()<cap,
    ensures h.push(j).fits(q.push(j),busy,cap),
        forall|i:int| 0<=i<h.accepted.len() ==> #[trigger] h.push(j).settled(i)==h.settled(i),
{
    assert(q.push(j) =~= h.accepted.push(j).skip(h.head as int));
}

proof fn claim<J>(h:Jobs<J>,q:Seq<J>,busy:int,cap:usize)
    requires h.fits(q,busy,cap), q.len()>0,
    ensures h.head<h.accepted.len(), q[0]==h.accepted[h.head as int],
        h.claim().fits(q.drop_first(),busy+1,cap), h.claim().running.contains(h.head as int),
        forall|i:int| #[trigger] h.claim().settled(i)==h.settled(i),
        forall|i:int| h.head<i<h.accepted.len() ==> 0<= #[trigger] h.claim().rank(i)<h.rank(i),
{
    assert(!h.running.contains(h.head as int));
    assert(q.drop_first() =~= h.accepted.skip(h.head as int + 1));
}

proof fn finish<J>(h:Jobs<J>,q:Seq<J>,i:int,busy:int,cap:usize)
    requires h.fits(q,busy,cap), h.running.contains(i),
    ensures busy>0, !h.settled(i), h.finish(i).settled(i),
        h.finish(i).fits(q,busy-1,cap),
        forall|k:int| #[trigger] h.finish(i).settled(k) == (k==i || h.settled(k)),
{
    assert(h.running.remove(i).len()+1==h.running.len());
}

fn initial_pool<J>(limit:usize,Ghost(cap):Ghost<usize>)->(out:PoolState<J>)
    requires limit>0,
    ensures (Jobs::<J>{accepted:Seq::empty(),head:0,running:Set::empty()}).pool(out,cap,limit),
{
    let s=PoolState::new(limit);
    assert(s.queue@ =~= Seq::<J>::empty().skip(0));
    s
}

// One acquired place is not in the queue. This premise is the semaphore
// boundary; no claim relies on an unsynchronized queue length check.
fn offer<J,E>(s:&mut PoolState<J>,j:J,spawn:impl Fn(usize)->Result<(),E>,
    Ghost(h):Ghost<Jobs<J>>,Ghost(cap):Ghost<usize>,Ghost(high):Ghost<usize>)->(out:Result<(),(E,J)>)
    requires h.pool(*old(s),cap,high),old(s).queue@.len()<cap,
        forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures if out.is_ok() { h.push(j).pool(*final(s),cap,high) && final(s).threads>0 }
        else { h.pool(*final(s),cap,high) && out.unwrap_err().1==j && old(s).threads==0 },
{
    let out=s.admit(j,spawn);
    proof { if out.is_ok() { append(h,old(s).queue@,j,old(s).busy(),cap); } }
    out
}

fn serve_one<J>(s:&mut PoolState<J>,expired:bool,Ghost(h):Ghost<Jobs<J>>,
    Ghost(cap):Ghost<usize>,Ghost(high):Ghost<usize>)->(out:Next<J>)
    requires h.pool(*old(s),cap,high),old(s).idle>0,
    ensures match out {
        Next::Run(j) => h.claim().pool(*final(s),cap,high) && j==h.accepted[h.head as int]
            && h.claim().running.contains(h.head as int),
        _ => h.pool(*final(s),cap,high) && h.head==h.accepted.len(),
    },
{
    let out=s.next(expired);
    proof { if out is Run { claim(h,old(s).queue@,old(s).busy(),cap); } }
    out
}

fn change_limit<J,E>(s:&mut PoolState<J>,limit:usize,spawn:impl Fn(usize)->Result<(),E>+Copy,
    Ghost(h):Ghost<Jobs<J>>,Ghost(cap):Ghost<usize>,Ghost(high):Ghost<usize>)
    requires h.pool(*old(s),cap,high),limit>0,forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures h.pool(*final(s),cap,if high<limit {limit} else {high}),
        final(s).threads>limit ==> final(s).threads==old(s).threads,
{ s.resize(limit,spawn); }

// The shared reply carries the entire caught result, including a panic.
// Publication precedes reacquisition. The ledger is for that later lock cut.
fn worker_return<J,T,E>(s:&mut PoolState<J>,reply:&mut Slot<Result<T,E>>,result:Result<T,E>,
    Ghost(i):Ghost<int>,Ghost(h):Ghost<Jobs<J>>,Ghost(cap):Ghost<usize>,Ghost(high):Ghost<usize>)
    ->(discard:Option<Result<T,E>>)
    requires h.pool(*old(s),cap,high),h.running.contains(i),!(*old(reply) is Full),
    ensures h.finish(i).pool(*final(s),cap,high),h.finish(i).settled(i),
        if *old(reply) is Empty { *final(reply)==Slot::Full(result) && discard.is_none() }
        else { *final(reply)==Slot::<Result<T,E>>::Closed && discard==Some(result) },
{
    let discarded=match publish(reply,result) { Ok(())=>None, Err(r)=>Some(r) };
    proof { finish(h,old(s).queue@,i,old(s).busy(),cap); }
    s.returned();
    discarded
}

// The fixed pool uses the bounded channel. A seal never discards the tail,
// and a worker cannot observe its exit condition before the last claim.
fn fixed_offer<J>(q:&mut VecDeque<J>,closed:bool,cap:usize,j:J,Ghost(h):Ghost<Jobs<J>>)
    ->(out:Option<J>)
    requires h.fits(old(q)@,h.running.len() as int,cap),
    ensures out.is_none()==(!closed && old(q)@.len()<cap),
        if out.is_none() { h.push(j).fits(final(q)@,h.running.len() as int,cap) }
        else { h.fits(final(q)@,h.running.len() as int,cap) && out==Some(j) },
{
    let out=jobs::admit(q,closed,cap,j);
    proof { if out.is_none() { append(h,old(q)@,j,h.running.len() as int,cap); } }
    out
}

fn fixed_pop<J>(q:&mut VecDeque<J>,closed:bool,Ghost(cap):Ghost<usize>,Ghost(h):Ghost<Jobs<J>>,
    Ghost(workers):Ghost<usize>)->(out:Result<J,jobs::TryRecvError>)
    requires h.fits(old(q)@,h.running.len() as int,cap),h.running.len()<workers,
    ensures match out {
        Ok(j) => h.claim().fits(final(q)@,h.running.len() as int+1,cap) && h.claim().running.len()<=workers
            && j==h.accepted[h.head as int] && h.claim().running.contains(h.head as int),
        Err(e) => h.head==h.accepted.len() && final(q)@==old(q)@ && (closed == (e is Closed)),
    },
{
    let out=jobs::consume(q,closed);
    proof { if out.is_ok() { claim(h,old(q)@,h.running.len() as int,cap); } }
    out
}

fn fixed_finish<J,T,E>(slot:Slot<T>,result:Result<T,E>,Ghost(q):Ghost<Seq<J>>,
    Ghost(cap):Ghost<usize>,Ghost(h):Ghost<Jobs<J>>,Ghost(i):Ghost<int>)
    ->(out:(Slot<T>,Option<T>,Option<E>))
    requires h.fits(q,h.running.len() as int,cap),h.running.contains(i),!(slot is Full),
    ensures h.finish(i).fits(q,h.running.len()-1,cap), h.finish(i).settled(i),
        match result {
            Ok(v) => out.2.is_none() && if slot is Empty { out.0==Slot::Full(v) && out.1.is_none() }
                else { out.0==Slot::<T>::Closed && out.1==Some(v) },
            Err(e) => out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(e),
        },
{
    proof { finish(h,q,i,h.running.len() as int,cap); }
    settle(slot,result)
}

// A seal is idempotent with any backlog. Every retiring worker was idle.
// At the last exit neither a running nor a queued job can remain.
fn draining<J>(q:&mut VecDeque<J>,closed:&mut bool,Ghost(cap):Ghost<usize>,
    Ghost(h):Ghost<Jobs<J>>,Ghost(alive):Ghost<usize>)->(next:Result<J,jobs::TryRecvError>)
    requires h.fits(old(q)@,h.running.len() as int,cap),h.running.len()<alive,
    ensures *final(closed), match next {
        Ok(j) => h.claim().fits(final(q)@,h.running.len() as int+1,cap)
            && h.claim().running.len()<=alive && j==h.accepted[h.head as int],
        Err(e) => e is Closed && final(q)@.len()==0 && h.running.len()<=alive-1
            && (alive==1 ==> forall|i:int| 0<=i<h.accepted.len() ==> h.settled(i)),
    },
{
    let _=jobs::seal(closed);
    let next=fixed_pop(q,*closed,Ghost(cap),Ghost(h),Ghost(alive));
    proof {
        if next.is_err() && alive==1 {
            assert(h.running =~= Set::<int>::empty());
        }
    }
    next
}
}
