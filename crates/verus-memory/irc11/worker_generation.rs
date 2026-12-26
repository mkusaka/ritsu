// A stale receipt consumes one generation. Arbitrarily many changes
// to the other six slots may follow, but another pop of this byte
// first needs a strictly newer physical occupant.
include!("worker_interference.rs");
verus! {
spec fn spent(s:Seat)->bool {
    s.gate>=RETIRED && !s.draining
}
proof fn age_gap(g:Gap,s:Seat,t:Seat,n:int,resident:bool)
    requires safe(s,resident),connects(g,s,t),0<=n<=g.events.len(),
    ensures g.states[n].generation>=s.generation,
        spent(s) && g.states[n].generation==s.generation ==> spent(g.states[n]),
    decreases n,
{
    if n>0 {
        age_gap(g,s,t,n-1,resident);
        bridge(g,s,t,n-1,resident);
        let a=g.states[n-1];
        let b=g.states[n];
        let e=g.events[n-1];
        assert(between(a,b,e));
        match e {
            Event::Notify(c)=>{
                if spent(a) {
                    let old=a.gate;
                    assert((old|1u8)>=2) by(bit_vector) requires old>=2;
                }
            },
            _=>{},
        }
    }
}

proof fn later_frame(f:Flow,id:u8,j:int,k:int)
    requires physical(f,k),0<=j<k,selected_byte(f,j,id),f.frames[j].pre[id as int].draining,
    ensures ({
        let initial=f.frames[j].post[id as int].generation;
        let before=f.frames[k].pre[id as int];
        let after=f.frames[k].post[id as int];
        &&& before.generation==after.generation>=initial
        &&& before.generation==initial ==> spent(before) && spent(after)
            && f.ops[k]!=Change::Pop(id) && f.ops[k]!=Change::Push(id)
    }),
    decreases k-j,
{
    reveal(linked);
    let a=f.frames[j].post[id as int];
    if j+1==k {
        pop_state(f,j,id);
        assert(spent(a));
    } else {
        later_frame(f,id,j,k-1);
    }
    derive(f,k-1);
    link(f.q[k-1],f.q[k]);
    let x=f.frames[k];
    let s=prior(f,k,id);
    let t=x.pre[id as int];
    let g=x.gaps[id as int];
    let p=rows(f.q[k].previous).contains(id);
    assert(frame(f,k));
    assert(connects(g,s,t));
    age_gap(g,s,t,g.events.len() as int,p);
    bridge(g,s,t,g.events.len() as int,p);
    assert(t==g.states[g.events.len() as int]);
    assert(cut(t,x.post[id as int],id,f.ops[k]));
    if t.generation==a.generation {
        assert(spent(t));
        assert(!p && !t.owed);
        if f.ops[k]==Change::Pop(id) {
            assert(rows(f.q[k].previous)[0]==id);
        }
    }
}
}

verus! {
spec fn stale_stamp(f:Flow,k:int)->Option<(u8,nat)> {
    match f.ops[k] {
        Change::Pop(id) if f.frames[k].pre[id as int].draining=>
            Some((id,f.frames[k].pre[id as int].generation)),
        _=>None,
    }
}

proof fn stamped(f:Flow,k:int)
    requires physical(f,k),stale_stamp(f,k).is_some(),
    ensures ({
        let (id,g)=stale_stamp(f,k).unwrap();
        &&& selected_byte(f,k,id)
        &&& f.frames[k].pre[id as int].draining
        &&& f.frames[k].post[id as int].generation==g
        &&& !f.frames[k].post[id as int].selected
    }),
{
    match f.ops[k] {
        Change::Pop(id)=>{
            assert(frame(f,k));
            selection(f,id,k);
            pop_state(f,k,id);
        },
        _=>{assert(false);}
    }
}

#[verifier::spinoff_prover]
proof fn repeated_drain(f:Flow,j:int,k:int)
    requires physical(f,k),0<=j<k,stale_stamp(f,j).is_some(),stale_stamp(f,k).is_some(),
        stale_stamp(f,j).unwrap().0==stale_stamp(f,k).unwrap().0,
    ensures stale_stamp(f,j).unwrap().1<stale_stamp(f,k).unwrap().1,
{
    reveal(linked);
    stamped(f,j);
    stamped(f,k);
    let id=stale_stamp(f,j).unwrap().0;
    assert(f.frames[j].post[id as int].generation==stale_stamp(f,j).unwrap().1);
    assert(f.frames[k].post[id as int].generation==stale_stamp(f,k).unwrap().1);
    assert(selected_byte(f,k,id));
    assert(f.ops[k]==Change::Pop(id));
    later_frame(f,id,j,k);
    assert(f.frames[j].post[id as int].generation<f.frames[k].post[id as int].generation);
}

// Each position is an actual commit, so the projection allows skipped
// events but cannot conflate two reuses of an identical local byte.
spec fn stamps(f:Flow,limit:int)->Seq<Option<(u8,nat)>> {
    Seq::new((limit+1) as nat,|i:int| stale_stamp(f,i))
}
proof fn distinct_receipts(f:Flow,limit:int)
    requires physical(f,limit),
    ensures forall|i:int,j:int|0<=i<j<=limit && #[trigger] stamps(f,limit)[i].is_some()
        ==> stamps(f,limit)[i]!=#[trigger] stamps(f,limit)[j],
{
    reveal(linked);
    let s=stamps(f,limit);
    assert forall|i:int,j:int|0<=i<j<=limit && #[trigger] s[i].is_some()
        implies s[i]!=#[trigger] s[j] by {
        if s[i]==s[j] {repeated_drain(f,i,j);}
    }
}
}
