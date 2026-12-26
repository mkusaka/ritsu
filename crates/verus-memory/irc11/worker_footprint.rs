// Only the subject word needs a local explanation. In another
// shard, an equal byte still denotes a distinct physical slot.
verus! {
spec fn foreign(a:Activity,target:usize)->bool {
    match a {
        Activity::Admit=>true,
        Activity::Retire(id,_)=>id!=target,
        Activity::Drain(id)=>id!=target,
    }
}

spec fn retirement_at(l:Late,b:int,waiting:bool,k:int,n:int)->bool {
    let g=l.f.frames[k].gaps[b];
    &&& l.put<k<=l.take && 0<=n<g.events.len()
    &&& g.events[n] is Retire && g.states[n+1].draining==waiting
}
spec fn released_at(l:Late,b:int,k:int)->bool {
    &&& l.put<k<l.take && l.f.ops[k]==Change::Pop(b as u8)
    &&& l.f.frames[k].pre[b].draining
}
spec fn recorded(a:Activity,shard:int,l:Late)->bool {
    match a {
        Activity::Admit=>true,
        Activity::Retire(id,waiting)=>id as int/7!=shard ||
            exists|k:int,n:int| #[trigger] retirement_at(l,id as int%7,waiting,k,n),
        Activity::Drain(id)=>id as int/7!=shard ||
            exists|k:int| #[trigger] released_at(l,id as int%7,k),
    }
}

proof fn notify_only(l:Late,k:int,n:int)
    requires delayed(l),l.put<k<=l.take,0<=n<l.f.frames[k].gaps[l.id as int].events.len(),
    ensures l.f.frames[k].gaps[l.id as int].events[n] is Notify,
{
    reveal(linked);
    let f=l.f;
    let id=l.id;
    let gap=f.frames[k].gaps[id as int];
    let s=prior(f,k,id);
    let t=f.frames[k].pre[id as int];
    assert(frame(f,k));
    assert(connects(gap,s,t));
    still_present(f,id,l.put,k-1);
    derive(f,k-1);
    if k-1==l.put {
        posted_late(l);
    } else {
        still_draining(l,k-1);
        assert(frame(f,k-1));
        let pre=f.frames[k-1].pre[id as int];
        let route=f.frames[k-1].gaps[id as int];
        assert(cut(pre,s,id,f.ops[k-1]));
    }
    assert(s.draining && safe(s,true));
    quarantine_gap(gap,s,t,n);
    assert(between(gap.states[n],gap.states[n+1],gap.events[n]));
    bridge(gap,s,t,n,true);
    match gap.events[n] {
        Event::Notify(_)=>{},
        _=>{assert(false);}
    }
}

proof fn local_exclusion(l:Late,target:usize,a:Activity)
    requires delayed(l),target as int%7==l.id,recorded(a,target as int/7,l),
    ensures foreign(a,target),
{
    match a {
        Activity::Admit=>{},
        Activity::Retire(id,waiting)=>{
            if id==target {
                let (k,n)=choose|k:int,n:int| #[trigger] retirement_at(l,id as int%7,waiting,k,n);
                notify_only(l,k,n);
            }
        },
        Activity::Drain(id)=>{
            if id==target {
                let k=choose|k:int| #[trigger] released_at(l,id as int%7,k);
                assert(l.f.ops[k]!=Change::Pop(l.id));
            }
        },
    }
}
}
