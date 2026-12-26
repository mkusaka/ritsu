// A claimant may stall after taking the gate while other bytes of the
// same word continue to move. Until this byte posts, its owner cannot
// consume a stale ticket, retire twice or install another generation.
verus! {
spec fn paused(l:Late,first:int,n:int)->bool {
    let g=l.f.frames[first].gaps[l.id as int];
    &&& 0<=first<=l.put && 0<=n<g.events.len()
    &&& g.states[n]==l.seat && g.events[n]==Event::Retire(l.close)
    &&& forall|k:int|first<=k<l.put ==> #[trigger] l.f.ops[k]!=Change::Push(l.id)
}
spec fn owed_seat(s:Seat,g:nat)->bool {
    safe(s,false) && s.owed && s.draining && s.gate>=RETIRED && s.generation==g
}
proof fn paused_gap(g:Gap,s:Seat,t:Seat,i:int,j:int,generation:nat)
    requires connects(g,s,t),0<=i<=j<=g.events.len(),owed_seat(g.states[i],generation),
    ensures owed_seat(g.states[j],generation),
        i<j ==> g.events[j-1] is Notify,
    decreases j-i,
{
    if i==j {return;}
    paused_gap(g,s,t,i,j-1,generation);
    let a=g.states[j-1];
    let b=g.states[j];
    let e=g.events[j-1];
    assert(between(a,b,e));
    interleaved(a,b,e,false);
    match e {
        Event::Notify(_)=>{},
        _=>{assert(false);}
    }
}

proof fn paused_word(l:Late,first:int,n:int,k:int)
    requires delayed(l),paused(l,first,n),first<=k<=l.put,
    ensures ({
        let g=l.f.frames[k].gaps[l.id as int];
        let start=if k==first {n+1} else {0};
        &&& owed_seat(g.states[start],l.seat.generation)
        &&& owed_seat(l.f.frames[k].pre[l.id as int],l.seat.generation)
        &&& k<l.put ==> l.f.ops[k]!=Change::Pop(l.id)
        &&& k<l.put ==> owed_seat(l.f.frames[k].post[l.id as int],l.seat.generation)
    }),
    decreases k-first,
{
    reveal(linked);
    let f=l.f;
    let id=l.id;
    let x=f.frames[k];
    let s=prior(f,k,id);
    let t=x.pre[id as int];
    let g=x.gaps[id as int];
    let start=if k==first {n+1} else {0};
    assert(frame(f,k));
    assert(connects(g,s,t));
    if k==first {
        assert(between(g.states[n],g.states[n+1],g.events[n]));
        interleaved(l.seat,g.states[n+1],Event::Retire(l.close),false);
        assert(l.seat.gate==QUEUED);
    } else {
        paused_word(l,first,n,k-1);
    }
    paused_gap(g,s,t,start,g.events.len() as int,l.seat.generation);
    assert(g.states[g.events.len() as int]==t);
    if k<l.put {
        if k>0 {
            derive(f,k-1);
            link(f.q[k-1],f.q[k]);
        }
        pre_cut(f,k,id);
        assert(!rows(f.q[k].previous).contains(id));
        if f.ops[k]==Change::Pop(id) {
            assert(rows(f.q[k].previous)[0]==id);
        }
        assert(cut(t,x.post[id as int],id,f.ops[k]));
        assert(f.ops[k]!=Change::Push(id));
    }
}
}

verus! {
spec fn before_publication(a:Activity,l:Late,first:int,n:int,k:int,m:int)->bool {
    &&& paused(l,first,n)
    &&& first<=k<=l.put
    &&& match a {
        Activity::Admit=>true,
        Activity::Retire(id,waiting)=>{
            let g=l.f.frames[k].gaps[id as int%7];
            &&& (if k==first {n+1} else {0})<=m<g.events.len()
            &&& g.events[m] is Retire && g.states[m+1].draining==waiting
        },
        Activity::Drain(id)=>k<l.put && l.f.ops[k]==Change::Pop((id as int%7) as u8)
            && l.f.frames[k].pre[id as int%7].draining,
    }
}

spec fn witnessed(a:Activity,shard:int,l:Late)->bool {
    recorded(a,shard,l) ||
        exists|first:int,n:int,k:int,m:int| #[trigger] before_publication(a,l,first,n,k,m)
}

proof fn release_exclusion(l:Late,target:usize,a:Activity)
    requires delayed(l),target as int%7==l.id,witnessed(a,target as int/7,l),
    ensures foreign(a,target),
{
    if recorded(a,target as int/7,l) {
        local_exclusion(l,target,a);
        return;
    }
    let (first,n,k,m)=choose|first:int,n:int,k:int,m:int| #[trigger] before_publication(a,l,first,n,k,m);
    paused_word(l,first,n,k);
    match a {
        Activity::Retire(id,_)=>{
            if id==target {
                let x=l.f.frames[k];
                let g=x.gaps[l.id as int];
                let start=if k==first {n+1} else {0};
                assert(frame(l.f,k));
                let s=prior(l.f,k,l.id);
                let t=x.pre[l.id as int];
                assert(connects(g,s,t));
                paused_gap(g,s,t,start,m+1,l.seat.generation);
                assert(g.events[m] is Notify);
            }
        },
        _=>{},
    }
}
}
