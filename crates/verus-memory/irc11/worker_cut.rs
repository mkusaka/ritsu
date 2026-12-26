// Project the worker onto one physical byte. A retired generation may
// still have an unpaid append or a byte resident in the shared FIFO.
include!("worker_route.rs");
verus! {
struct Seat {
    generation:nat,
    gate:u8,
    owed:bool,
    publisher:Option<Rmw<u8>>,
    selected:bool,
    draining:bool,
}
spec fn initial(n:nat)->Seat {
    Seat{generation:n,gate:IDLE,owed:false,publisher:None,selected:false,draining:false}
}
spec fn safe(s:Seat,resident:bool)->bool {
    &&& s.gate<=3
    &&& s.publisher.is_some()==(s.owed || resident || s.selected)
    &&& !(s.owed && resident)
    &&& !(s.selected && (s.owed || resident))
    &&& (s.gate==IDLE ==> !resident && !s.owed && !s.selected)
    &&& (s.gate==QUEUED ==> resident || s.owed || s.selected)
    &&& (s.gate>=RETIRED ==> !s.selected)
    &&& s.draining==(s.gate>=RETIRED && (resident || s.owed))
}

// While no FIFO CAS commits, gate claims and owner swaps can still
// occur. Reuse requires the owner to have released its quarantine.
enum Event { Notify(Rmw<u8>),Begin(Rmw<u8>),Retire(Rmw<u8>),Reuse }
spec fn between(s:Seat,t:Seat,e:Event)->bool {
    match e {
        Event::Notify(c)=>valid(c) && signal(c) && c.previous==s.gate &&
            t==Seat{gate:c.next,owed:s.owed || publishes(c.previous),
                publisher:if publishes(c.previous) {Some(c)} else {s.publisher},..s},
        Event::Begin(c)=>valid(c) && c.order==begin_order() && c.previous==s.gate &&
            c.next==IDLE && s.selected && t==Seat{gate:c.next,selected:false,publisher:None,..s},
        Event::Retire(c)=>valid(c) && c.order==retire_order() && c.previous==s.gate &&
            c.next==RETIRED && !s.selected && s.gate<RETIRED &&
            t==Seat{gate:c.next,draining:debt(c.previous),..s},
        Event::Reuse=>s.gate>=RETIRED && (cfg!(early_reuse_control) || !s.draining)
            && t==initial(s.generation+1),
    }
}
proof fn interleaved(s:Seat,t:Seat,e:Event,resident:bool)
    requires safe(s,resident),between(s,t,e),
    ensures safe(t,resident),resident ==> s.generation==t.generation && s.publisher==t.publisher,
{
    match e {
        Event::Notify(c)=>{
            let old=c.previous;
            assert((old|1u8)==(if old<2u8 {1u8} else {3u8})) by(bit_vector)
                requires old<=3u8;
        },
        Event::Reuse=>{assert(!resident && !s.owed);}
        _=>{},
    }
}

struct Gap {
    states:Seq<Seat>,
    events:Seq<Event>,
}
spec fn connects(g:Gap,s:Seat,t:Seat)->bool {
    &&& g.states.len()==g.events.len()+1
    &&& g.states[0]==s && g.states.last()==t
    &&& forall|i:int|0<=i<g.events.len() ==> between(g.states[i],g.states[i+1],#[trigger] g.events[i])
}
proof fn bridge(g:Gap,s:Seat,t:Seat,n:int,resident:bool)
    requires safe(s,resident),connects(g,s,t),0<=n<=g.events.len(),
    ensures safe(g.states[n],resident),resident ==> g.states[n].generation==s.generation && g.states[n].publisher==s.publisher,
    decreases n,
{
    if n>0 {
        bridge(g,s,t,n-1,resident);
        interleaved(g.states[n-1],g.states[n],g.events[n-1],resident);
    }
}

spec fn cut(s:Seat,t:Seat,id:u8,op:Change)->bool {
    match op {
        Change::Push(tag) if id==tag =>s.owed && t==Seat{owed:false,..s},
        Change::Pop(tag) if id==tag =>t==Seat{selected:!s.draining,draining:false,
            publisher:if s.draining {None} else {s.publisher},..s},
        _=>s==t,
    }
}

proof fn update(s:Seat,t:Seat,c:Rmw<u64>,op:Change,id:u8,w:Kick)
    requires safe(s,rows(c.previous).contains(id)),cut(s,t,id,op),
        transition(c,op,w),rows(c.previous).no_duplicates(),
    ensures safe(t,rows(c.next).contains(id)),s.generation==t.generation,
{
    let a=rows(c.previous);
    let b=rows(c.next);
    match op {
        Change::Push(tag)=>{
            if b.contains(id) && tag!=id {
                let i=b.index_of(id);
                assert(a[i]==id);
                assert(a.contains(id));
            }
            if a.contains(id) {
                let i=a.index_of(id);
                assert(b[i]==id);
                assert(b.contains(id));
            }
            if tag==id {assert(b[b.len()-1]==id);assert(b.contains(id));}
        },
        Change::Pop(tag)=>{
            destructive(c,tag);
            if b.contains(id) {
                let i=b.index_of(id);
                assert(a[i+1]==id);
                assert(a.contains(id));
            }
            if a.contains(id) && tag!=id {
                let i=a.index_of(id);
                assert(b[i-1]==id);
                assert(b.contains(id));
            }
        },
        Change::Close=>{},
    }
}
}

verus! {
struct Frame {
    pre:Seq<Seat>,
    post:Seq<Seat>,
    gaps:Seq<Gap>,
}
struct Flow {
    q:Seq<Rmw<u64>>,
    ops:Seq<Change>,
    wakes:Seq<Kick>,
    frames:Seq<Frame>,
}
spec fn prior(f:Flow,k:int,id:u8)->Seat {
    if k==0 {initial(0)} else {f.frames[k-1].post[id as int]}
}
spec fn frame(f:Flow,k:int)->bool {
    let x=f.frames[k];
    let c=f.q[k];
    &&& x.pre.len()==7 && x.post.len()==7 && x.gaps.len()==7
    &&& forall|id:u8|id<7 ==> {
        &&& connects(#[trigger] x.gaps[id as int],prior(f,k,id),x.pre[id as int])
        &&& cut(x.pre[id as int],x.post[id as int],id,f.ops[k])
    }
    &&& c.order==commit()
    &&& match f.ops[k] {
        Change::Push(tag)=>tag<7 && posted_byte(c,tag,f.wakes[k])
            && x.pre[tag as int].publisher==Some(f.wakes[k].gate[f.wakes[k].claim]),
        Change::Pop(tag)=>tag<7 && rows(c.previous)==seq![tag]+rows(c.next),
        Change::Close=>rows(c.previous)==rows(c.next),
    }
}
spec fn flow(f:Flow,end:int)->bool {
    &&& chain(f.q,0,end)
    &&& f.q.len()==f.ops.len()==f.wakes.len()==f.frames.len()
    &&& rows(f.q[0].previous).len()==0
    &&& forall|k:int|0<=k<=end ==> #[trigger] frame(f,k)
}

proof fn pre_cut(f:Flow,k:int,id:u8)
    requires frame(f,k),id<7,safe(prior(f,k,id),rows(f.q[k].previous).contains(id)),
    ensures safe(f.frames[k].pre[id as int],rows(f.q[k].previous).contains(id)),
        rows(f.q[k].previous).contains(id) ==>
            f.frames[k].pre[id as int].generation==prior(f,k,id).generation
            && f.frames[k].pre[id as int].publisher==prior(f,k,id).publisher,
{
    let x=f.frames[k];
    let g=x.gaps[id as int];
    bridge(g,prior(f,k,id),x.pre[id as int],g.events.len() as int,rows(f.q[k].previous).contains(id));
}

proof fn derive(f:Flow,k:int)
    requires flow(f,k),
    ensures rows(f.q[k].next).no_duplicates(),
        forall|id:u8|id<7 ==> safe(#[trigger] f.frames[k].post[id as int],rows(f.q[k].next).contains(id)),
        forall|i:int|0<=i<=k ==> transition(#[trigger] f.q[i],f.ops[i],f.wakes[i]),
    decreases k,
{
    reveal(linked);
    assert(frame(f,k));
    if k>0 {
        derive(f,k-1);
        link(f.q[k-1],f.q[k]);
    }
    let c=f.q[k];
    let op=f.ops[k];
    let w=f.wakes[k];
    let x=f.frames[k];
    assert forall|id:u8|id<7 implies safe(#[trigger] x.pre[id as int],rows(c.previous).contains(id)) by {
        pre_cut(f,k,id);
    }
    if let Change::Push(tag)=op {
        assert(connects(x.gaps[tag as int],prior(f,k,tag),x.pre[tag as int]));
        assert(x.pre[tag as int].owed);
        assert(!rows(c.previous).contains(tag));
    }
    assert(transition(c,op,w));
    preserve(c,op,w,0);
    assert forall|id:u8|id<7 implies safe(#[trigger] x.post[id as int],rows(c.next).contains(id)) by {
        let gap=x.gaps[id as int];
        update(x.pre[id as int],x.post[id as int],c,op,id,w);
    }
}
}

verus! {
// A matching byte survives all intermediate gate activity and unrelated
// queue changes. Even a retired signal cannot be reused in this interval.
proof fn same_generation(f:Flow,id:u8,i:int,j:int)
    requires flow(f,j),id<7,source(f.q,carries_byte(id),i,j),
    ensures f.frames[i].post[id as int].generation==f.frames[j].pre[id as int].generation,
        f.frames[i].post[id as int].publisher==f.frames[j].pre[id as int].publisher,
    decreases j-i,
{
    reveal(linked);
    let h=j-1;
    derive(f,h);
    link(f.q[h],f.q[j]);
    assert(rows(f.q[h].next).contains(id));
    assert(frame(f,j));
    pre_cut(f,j,id);
    if i<h {
        same_generation(f,id,i,h);
        assert(frame(f,h));
        let x=f.frames[h];
        let gap=x.gaps[id as int];
        assert(cut(x.pre[id as int],x.post[id as int],id,f.ops[h]));
        assert(x.pre[id as int].generation==x.post[id as int].generation);
        assert(x.pre[id as int].publisher==x.post[id as int].publisher) by {
            if f.ops[h]==Change::Pop(id) {
                destructive(f.q[h],id);
            }
        }
    }
}

proof fn selection(f:Flow,id:u8,j:int)->(i:int)
    requires flow(f,j),id<7,f.ops[j]==Change::Pop(id),
    ensures source(f.q,carries_byte(id),i,j),
        f.frames[i].post[id as int].generation==f.frames[j].pre[id as int].generation,
        f.frames[j].pre[id as int].publisher==Some(f.wakes[i].gate[f.wakes[i].claim]),
        f.q[j].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
        forall|k:int| #[trigger] source(f.q,carries_byte(id),k,j) ==> k==i,
{
    derive(f,j);
    let i=delivery(f.q,f.ops,f.wakes,id,j);
    same_generation(f,id,i,j);
    assert(frame(f,i));
    let x=f.frames[i];
    let gap=x.gaps[id as int];
    assert(f.ops[i]==Change::Push(id)) by {
        match f.ops[i] {
            Change::Push(other)=>{
                let a=rows(f.q[i].previous);
                let b=rows(f.q[i].next);
                assert(a.push(other)==a.push(id));
                assert(a.push(other)[a.len() as int]==id);
            },
            _=>{},
        }
    }
    i
}
}

verus! {
// A matching cancellation, not necessarily the first notification, is
// carried through the same generation's packed dequeue and owner swap.
proof fn suppress(f:Flow,id:u8,j:int,stores:Seq<Abort>,index:int,init:nat,
        view:ThreadView,abort:int,before:ThreadView,after:ThreadView,
        msg:ThreadView,time:nat,value:bool)->(i:int)
    requires flow(f,j),id<7,f.ops[j]==Change::Pop(id),
        0<=index<stores.len(),stores[0].before.hist().is_singleton(init,(false,view)),
        forall|k:int|0<=k<stores.len() ==> posted(#[trigger] stores[k]) && init<stores[k].ts,
        forall|k:int|0<k<stores.len() ==> #[trigger] stores[k].before==stores[k-1].after,
        forall|k:int| #[trigger] source(f.q,carries_byte(id),k,j) ==> {
            let w=f.wakes[k];
            &&& w.claim<=abort<w.begin
            &&& w.gate[abort].start.contains(stores[index].end)
            &&& w.gate[w.begin].order==begin_order()
            &&& w.gate[w.begin].next==IDLE
            &&& w.gate[w.begin].start.contains(f.q[j].end)
            &&& before.contains(w.gate[w.begin].end)
        },
        load_acquire(stores.last().after,before,after,value,time,msg),
    ensures source(f.q,carries_byte(id),i,j),!allowed(value),
        time>=stores[index].ts,after.contains(stores[index].start),
        f.frames[i].post[id as int].generation==f.frames[j].pre[id as int].generation,
        f.frames[j].pre[id as int].publisher==Some(f.wakes[i].gate[f.wakes[i].claim]),
{
    derive(f,j);
    let i=selection(f,id,j);
    let source_index=delivered_abort(f.q,f.ops,f.wakes,id,j,stores,index,init,view,
        abort,before,after,msg,time,value);
    assert(source_index==i);
    i
}
}
