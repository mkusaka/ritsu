// A completed job may leave an escaped wake while other bytes keep
// circulating. Locate its retirement at any interior cut of a gap.
verus! {
spec fn spent_at(v:RecordExit,k:int,n:int)->bool {
    let gap=v.f.frames[k].gaps[v.id as int];
    &&& v.take<k && 0<n<=gap.events.len()
    &&& gap.states[n]==v.retired && gap.events[n-1]==Event::Retire(v.finish)
}
spec fn after_spent(s:Seat,prior:Seat)->bool {
    s.generation>=prior.generation && (s.generation==prior.generation ==> spent(s))
}

proof fn spent_suffix(g:Gap,s:Seat,t:Seat,n:int,m:int,resident:bool)
    requires safe(s,resident),connects(g,s,t),0<=n<=m<=g.events.len(),spent(g.states[n]),
    ensures after_spent(g.states[m],g.states[n]),
    decreases m-n,
{
    if m>n {
        spent_suffix(g,s,t,n,m-1,resident);
        bridge(g,s,t,m-1,resident);
        let a=g.states[m-1];
        let b=g.states[m];
        let e=g.events[m-1];
        assert(between(a,b,e));
        match e {
            Event::Notify(_)=>{
                if spent(a) {
                    let old=a.gate;
                    assert((old|1u8)>=2) by(bit_vector) requires old>=2;
                }
            },
            _=>{},
        }
    }
}

proof fn beyond_retirement(v:RecordExit,k:int,n:int,j:int)
    requires closed_turn(v),spent_at(v,k,n),k<=j,physical(v.f,j),
    ensures ({
        let f=v.f;
        let a=f.frames[j].post[v.id as int];
        &&& after_spent(a,v.retired)
        &&& (f.ops[j]==Change::Push(v.id) || f.ops[j]==Change::Pop(v.id))
            ==> a.generation>v.retired.generation
    }),
    decreases j-k,
{
    reveal(linked);
    record_begin(v);
    let f=v.f;
    let id=v.id;
    let framej=f.frames[j];
    let a=prior(f,j,id);
    let b=framej.pre[id as int];
    let g=framej.gaps[id as int];
    let resident=rows(f.q[j].previous).contains(id);
    derive(f,j-1);
    link(f.q[j-1],f.q[j]);
    assert(frame(f,j));
    assert(connects(g,a,b));
    let m=g.events.len() as int;
    bridge(g,a,b,m,resident);
    if k==j {
        assert(spent(v.retired));
        spent_suffix(g,a,b,n,m,resident);
    } else {
        beyond_retirement(v,k,n,j-1);
        age_gap(g,a,b,m,resident);
    }
    assert(b==g.states[m]);
    assert(after_spent(b,v.retired));
    assert(cut(b,framej.post[id as int],id,f.ops[j]));
    if b.generation==v.retired.generation {
        assert(!resident && !b.owed);
        if f.ops[j]==Change::Pop(id) {assert(rows(f.q[j].previous)[0]==id);}
    }
}
}

verus! {
struct Captured<F> {
    slot:usize,
    byte:u8,
    empty:Payload<F>,
    refs:counter::Registry<F>,
    dispatch:Ghost<RecordExit>,
}
spec fn captured<F>(debt:Captured<F>,v:RecordExit)->bool {
    &&& debt.refs.valid(debt.empty) && debt.empty.owns() && debt.empty.perm@.value().is_none()
    &&& debt.dispatch@==v && closed_turn(v)
    &&& debt.slot as int%7==v.id && debt.byte==v.id
}

fn record_capture<F,H,T>(body:DispatchBody<F>,dst:&LaneReceipt,handle:H,value:Option<T>,
        parent:Option<usize>,clean:bool,extent:usize,words:usize,cap:usize,
        live:&mut usize,free:&mut Vec<usize>,regions:&mut Vec<usize>,
        word:u64,cas:Result<u64,u64>,previous:u8,Ghost(used):Ghost<Set<usize>>,
        Ghost(v):Ghost<RecordExit>,Ghost(log):Ghost<Seq<Site>>,Ghost(x):Ghost<Theft>,Ghost(a):Ghost<Admission>)
        ->(out:(Captured<F>,H,Option<T>,Option<usize>,u8))
    requires closed_turn(v),retired_route(x,a,v),installed(body.job,x,a.trace,v.f,v.id,v.put,*dst),
        body.refs.valid(body.job.body),
        travelling(v.f,v.id,v.put,log,on_word(word,v.id,words)),log[0]==silent(body.first@),
        word==v.f.q[v.take].previous,cas==Ok(word),previous==v.finish.previous,
        extent<=words,routes::covers(used,extent),
        *old(live)>0,old(free)@.no_duplicates(),used.contains(body.job.slot),
        partition(used,cap,old(free)@,old(regions)@),
    ensures captured(out.0,v),out.0.empty.body==body.job.body.body,out.0.slot==body.job.slot,
        out.1==handle,out.2==value,out.3==parent,dst.previous|out.4==a.trace.mask[a.trace.release].next,
        final(free)@==old(free)@.push(body.job.slot),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),!v.retired.draining,log.len()<=13*words,
        partition(used.remove(body.job.slot),cap,final(free)@,final(regions)@),
        arrived(x,a.trace,v.f,v.id,v.put,v.take),a.trace.mask[a.next].end.contains(a.cleaned),
{
    let ghost initial=body.job.body;
    let slot=body.job.slot;
    let (empty,owner,run,seen,rejected,wake,removed,due,bit)=record_complete(
        body.job,dst,handle,value,parent,false,true,true,clean,extent,words,
        cap,live,free,regions,word,cas,previous,Ghost(used),Ghost(v),Ghost(log),Ghost(x),Ghost(a));
    assert(run && seen.is_none() && wake.is_none());
    proof {counter::same_storage(body.refs,initial,empty);}
    let debt=Captured{slot,byte:due.unwrap(),empty,refs:body.refs,dispatch:Ghost(v)};
    (debt,owner,rejected,removed,bit)
}

// The successor may be several generations later. The old empty
// allocation remains owned until the escaped wake has been applied.
fn record_late<F,G>(debt:Captured<F>,new:&DispatchBody<G>,prior:u8,fresh:u8,
        upgrade:bool,worker_first:bool,copies:usize,Ghost(v):Ghost<RecordExit>,
        Ghost(k):Ghost<int>,Ghost(n):Ghost<int>,Ghost(j):Ghost<int>,Ghost(t):Ghost<Tail>)
        ->(out:(Ghost<counter::Disposal<F>>,Option<u8>,bool))
    requires captured(debt,v),debt.slot==new.job.slot,new.job.body.live(),new.refs.valid(new.job.body),
        vstd::layout::size_of::<Option<F>>()>0,vstd::layout::size_of::<Option<G>>()>0,
        new.job.history@.2==v.f,new.job.history@.3==v.id,new.job.history@.4==j,
        spent_at(v,k,n),k<=j,physical(v.f,j),v.f.ops[j]==Change::Push(v.id),
        escaped(t,v.finish),prior==t.g[t.last].previous,fresh==t.new_gate.previous,copies<usize::MAX,
        v.f.wakes[j].gate[v.f.wakes[j].claim]==t.new_gate,
    ensures out.0@.closed(),out.0@.address==debt.empty.body,out.1.is_none(),out.2 ==> upgrade,
        out.0@.address.addr()!=new.job.body.body.addr(),
        v.f.frames[j].post[v.id as int].generation>v.retired.generation,
        t.g[t.last].end.contains(v.finish.start),t.g[t.last].after.loc()!=t.new_gate.after.loc(),
{
    let mut empty=debt.empty;
    proof {
        beyond_retirement(v,k,n,j);
        empty.perm.borrow_mut().is_distinct(new.job.body.perm.borrow());
        assert(empty.body.addr()!=new.job.body.body.addr());
    }
    let (late,active)=signal_both(prior,fresh,debt.byte,Ghost(t),Ghost(v.finish));
    let (won,disposed)=counter::observer_lifetime(debt.refs,empty,upgrade,worker_first,copies);
    (disposed,if cfg!(deliver_expired_control) {active} else {late},won)
}
}
