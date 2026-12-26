// Keep one successful gate claimant outstanding across arbitrary FIFO
// interference. Every failed CAS and reload must retain space for its byte.
include!("worker_admit.rs");
verus! {
struct Flight {
    id:u8,
    origin:int,
    initial:ThreadView,
    seat:Seat,
    before:Gap,
    tail:Gap,
}
spec fn outstanding(f:Flow,p:Flight,j:int)->bool {
    &&& p.id<7 && 0<=p.origin<=j && started(f,j,p.initial)
    &&& connects(p.before,f.frames[p.origin].post[p.id as int],p.seat)
    &&& p.seat.owed
    &&& p.origin<j ==> connects(p.tail,p.seat,f.frames[p.origin+1].pre[p.id as int])
    // This claimant has not yet succeeded. Do not assume other senders
    // cannot publish the same numeric byte.
    &&& forall|k:int|p.origin<k<=j && #[trigger] f.ops[k]==Change::Push(p.id)
        ==> Some(f.wakes[k].gate[f.wakes[k].claim])!=p.seat.publisher
}

proof fn retains(g:Gap,s:Seat,t:Seat,n:int)
    requires safe(s,false),s.owed,connects(g,s,t),0<=n<=g.events.len(),
    ensures g.states[n].owed,g.states[n].publisher==s.publisher,
        g.states[n].generation==s.generation,
    decreases n,
{
    if n>0 {
        retains(g,s,t,n-1);
        bridge(g,s,t,n-1,false);
        let a=g.states[n-1];
        let b=g.states[n];
        let e=g.events[n-1];
        assert(between(a,b,e));
        match e {
            Event::Reuse=>{assert(false);}
            Event::Notify(c)=>{assert(!publishes(c.previous));}
            _=>{},
        }
    }
}

proof fn next_pre(f:Flow,p:Flight,j:int)
    requires outstanding(f,p,j),j>p.origin,
        j==p.origin+1 || (f.frames[j-1].post[p.id as int].owed &&
            f.frames[j-1].post[p.id as int].publisher==p.seat.publisher),
    ensures f.frames[j].pre[p.id as int].owed,
        f.frames[j].pre[p.id as int].publisher==p.seat.publisher,
{
    reveal(linked);
    let i=p.id as int;
    derive(f,j-1);
    let s=f.frames[j-1].post[i];
    let t=f.frames[j].pre[i];
    assert(frame(f,j));
    if j==p.origin+1 {
        pending_seat(f,p.origin,p.id,p.seat,p.before);
        bridge(p.before,s,p.seat,p.before.events.len() as int,false);
        retains(p.tail,p.seat,t,p.tail.events.len() as int);
    } else {
        let g=f.frames[j].gaps[i];
        retains(g,s,t,g.events.len() as int);
    }
}

proof fn persists(f:Flow,p:Flight,j:int)
    requires outstanding(f,p,j),j>p.origin,
    ensures f.frames[j].post[p.id as int].owed,
        f.frames[j].post[p.id as int].publisher==p.seat.publisher,
        forall|k:int|p.origin<k<=j ==> #[trigger] f.ops[k]!=Change::Pop(p.id)
            && f.ops[k]!=Change::Push(p.id),
    decreases j-p.origin,
{
    reveal(linked);
    if j>p.origin+1 {persists(f,p,j-1);}
    next_pre(f,p,j);
    let id=p.id;
    let i=id as int;
    let x=f.frames[j];
    assert(frame(f,j));
    let g=x.gaps[i];
    assert(cut(x.pre[i],x.post[i],id,f.ops[j]));
    if f.ops[j]==Change::Pop(id) {
        derive(f,j-1);
        link(f.q[j-1],f.q[j]);
        pre_cut(f,j,id);
        assert(rows(f.q[j].previous)[0]==id);
        assert(rows(f.q[j].previous).contains(id));
    }
    assert(f.ops[j]!=Change::Push(id));
}

proof fn still_clear(f:Flow,p:Flight,j:int)
    requires outstanding(f,p,j),
    ensures !rows(f.q[j].next).contains(p.id),
        forall|k:int|p.origin<k<=j ==> #[trigger] f.ops[k]!=Change::Pop(p.id),
{
    if j==p.origin {pending_seat(f,j,p.id,p.seat,p.before);}
    else {
        persists(f,p,j);
        derive(f,j);
    }
}
}

verus! {
proof fn retained_timestamp(f:Flow,i:int,j:int,t:nat,w:u64,msg:ThreadView)
    requires flow(f,j),0<=i<=j,f.q[i].after.hist().get(t)==Some((w,msg)),
    ensures f.q[j].after.hist().get(t)==Some((w,msg)),
    decreases j-i,
{
    reveal(linked);
    if i<j {
        retained_timestamp(f,i,j-1,t,w,msg);
        let c=f.q[j];
        assert(frame(f,j));
        assert(c.before.hist().contains_timestamp(t));
        assert(t!=c.op.load_timestamp+1);
    }
}

struct Misses {
    attempts:Seq<retry::Attempt<u64>>,
    index:Seq<int>,
}
#[verifier::opaque]
spec fn sample(f:Flow,p:Flight,m:Misses,i:int)->bool {
    let a=m.attempts[i];
    &&& retry::missed(a)
    &&& a.order==refresh_order()
    &&& p.origin<=m.index[i]
    &&& a.points==f.q[m.index[i]].after
    &&& i>0 ==> {
        &&& m.index[i-1]<=m.index[i]
        &&& a.start.contains(m.attempts[i-1].end)
        &&& a.expected==m.attempts[i-1].actual
    }
}
spec fn losing(f:Flow,p:Flight,m:Misses,n:int)->bool {
    &&& 0<=n<m.attempts.len()==m.index.len()
    &&& outstanding(f,p,m.index[n])
    &&& owner_seen(f,p.id,p.origin,m.attempts[0].start)
    &&& forall|i:int|0<=i<=n ==> #[trigger] sample(f,p,m,i)
}

proof fn carries_retry(f:Flow,p:Flight,m:Misses,n:int)
    requires losing(f,p,m,n),n>0,
    ensures retry::refresh(m.attempts[n-1],m.attempts[n]),
{
    reveal(sample);
    assert(sample(f,p,m,n));
    if n>0 {assert(sample(f,p,m,n-1));}
    reveal(linked);
    let i=m.index[n-1];
    let j=m.index[n];
    let a=m.attempts[n-1];
    let b=m.attempts[n];
    tip(f,i);
    tip(f,j);
    retained_timestamp(f,i,j,a.op.load_timestamp,a.actual,a.op.load_message_view);
}

proof fn shorter(f:Flow,p:Flight,m:Misses,n:int)
    requires losing(f,p,m,n),n>0,
    ensures losing(f,p,m,n-1),
{
    reveal(sample);
    assert(sample(f,p,m,n));
    if n>0 {assert(sample(f,p,m,n-1));}
    reveal(linked);
    assert(m.index[n-1]<=m.index[n]);
    assert(outstanding(f,p,m.index[n-1]));
}

proof fn one_miss(f:Flow,p:Flight,m:Misses,n:int)
    requires losing(f,p,m,n),owner_seen(f,p.id,p.origin,m.attempts[n].start),
    ensures owner_seen(f,p.id,p.origin,m.attempts[n].end),
            spec_u64_to_le_bytes(m.attempts[n].actual)[7]!=7,
{
    reveal(sample);
    assert(sample(f,p,m,n));
    if n>0 {assert(sample(f,p,m,n-1));}
    let a=m.attempts[n];
    let j=m.index[n];
    still_clear(f,p,j);
    assert(owner_seen(f,p.id,j,a.start));
    observing(f,j,p.id,p.initial,a.start,a.end,a.actual,a.op.load_timestamp,a.op.load_message_view);
}

#[verifier::opaque]
spec fn linked_misses(xs:Seq<retry::Attempt<u64>>,n:int)->bool {
    retry::losses(xs,0,n)
}
proof fn append_miss(xs:Seq<retry::Attempt<u64>>,n:int)
    requires 0<=n<xs.len(),retry::missed(xs[n]),n>0 ==> linked_misses(xs,n-1),
        n>0 ==> retry::refresh(xs[n-1],xs[n]),
    ensures linked_misses(xs,n),
{
    reveal(linked_misses);
    assert forall|i:int|0<=i<n implies retry::refresh(#[trigger] xs[i],xs[i+1]) by {
        if i<n-1 {assert(retry::refresh(xs[i],xs[i+1]));}
    }
}

proof fn losses_fit(f:Flow,p:Flight,m:Misses,n:int)
    requires losing(f,p,m,n),
    ensures linked_misses(m.attempts,n),
        owner_seen(f,p.id,p.origin,m.attempts[n].end),
        forall|k:int|0<=k<=n ==> spec_u64_to_le_bytes(#[trigger] m.attempts[k].actual)[7]!=7,
    decreases n,
{
    reveal(sample);
    assert(sample(f,p,m,n));
    if n>0 {assert(sample(f,p,m,n-1));}
    let a=m.attempts[n];
    if n>0 {
        shorter(f,p,m,n);
        losses_fit(f,p,m,n-1);
        carries_retry(f,p,m,n);
        owner_to_notifier(f,p.origin,p.id,m.attempts[n-1].end,a.start);
    }
    one_miss(f,p,m,n);
    append_miss(m.attempts,n);
    assert forall|k:int|0<=k<=n implies spec_u64_to_le_bytes(#[trigger] m.attempts[k].actual)[7]!=7 by {
        if k<n {assert(spec_u64_to_le_bytes(m.attempts[k].actual)[7]!=7);}
    }
}

// Failed probes in a finite history cannot outnumber its distinct
// post-observation timestamps. A quiet suffix bounds retry work.
proof fn finite_retries(f:Flow,p:Flight,m:Misses,n:int)
    requires losing(f,p,m,n),
    ensures n+m.attempts[0].op.load_timestamp<=f.q[m.index[n]].op.load_timestamp+1,
        forall|k:int|0<=k<=n ==> spec_u64_to_le_bytes(#[trigger] m.attempts[k].actual)[7]!=7,
{
    reveal(sample);
    assert(sample(f,p,m,n));
    losses_fit(f,p,m,n);
    let j=m.index[n];
    tip(f,j);
    reveal(linked_misses);
    retry::finite(m.attempts,0,n,f.q[j].op.load_timestamp+1);
}
}

include!("../src/commit.rs");
verus! {
// Replay precisely the losing refresh branch used in Word::apply. Only
// the final observed word can be used by the next iteration.
fn refresh_candidate(mut current:u64,actual:u64)->(out:u64)
    requires actual!=current,
    ensures out==actual,
{
    let lost:Result<u64,u64>=Err(actual);
    if cfg!(ignore_refresh_control) {return current;}
    let answer=refresh_word!(current,lost);
    assert(answer.is_none());
    current
}

fn replay(mut current:u64,actual:&Vec<u64>,Ghost(f):Ghost<Flow>,Ghost(p):Ghost<Flight>,
        Ghost(m):Ghost<Misses>)->(out:u64)
    requires actual.len()>0,losing(f,p,m,actual.len()-1),
        current==m.attempts[0].expected,
        forall|k:int|0<=k<actual.len() ==> #[trigger] actual@[k]==m.attempts[k].actual,
    ensures out==m.attempts[actual.len()-1].actual,spec_u64_to_le_bytes(out)[7]!=7,
        actual.len()-1+m.attempts[0].op.load_timestamp
            <=f.q[m.index[actual.len()-1]].op.load_timestamp+1,
{
    proof {finite_retries(f,p,m,actual.len()-1);}
    let mut i=0usize;
    while i<actual.len()
        invariant
            0<=i<=actual.len(),actual.len()>0,losing(f,p,m,actual.len()-1),
            i==0 ==> current==m.attempts[0].expected,
            i>0 ==> current==m.attempts[i-1].actual,
            forall|k:int|0<=k<actual.len() ==> #[trigger] actual@[k]==m.attempts[k].actual,
        decreases actual.len()-i,
    {
        proof {
            reveal(sample);
            assert(sample(f,p,m,i as int));
            assert(m.attempts[i as int].expected==current);
        }
        current=refresh_candidate(current,actual[i]);
        i+=1;
    }
    current
}
}
