// A wake owns a gate claim while the owner retires. The delayed
// publication keeps that exact slot unavailable until the stale pop.
include!("worker_cancel.rs");
verus! {
struct Late {
    f:Flow,
    init:ThreadView,
    put:int,
    take:int,
    id:u8,
    seat:Seat,
    close:Rmw<u8>,
}

spec fn delayed(l:Late)->bool {
    let f=l.f;
    let p=l.put;
    let j=l.take;
    let id=l.id;
    let t=f.frames[p].pre[id as int];
    let w=f.wakes[p];
    &&& physical(f,j) && started(f,j,l.init) && 0<=p<j && id<7
    &&& f.ops[p]==Change::Push(id) && f.ops[j]==Change::Pop(id)
    &&& forall|k:int|p<k<j ==> #[trigger] f.ops[k]!=Change::Pop(id)
    &&& safe(l.seat,false) && l.seat.owed
    &&& between(l.seat,t,Event::Retire(l.close))
    &&& w.gate[w.begin]==l.close
}

proof fn quarantine_gap(g:Gap,s:Seat,t:Seat,n:int)
    requires safe(s,true),s.draining,connects(g,s,t),0<=n<=g.events.len(),
    ensures g.states[n].draining,g.states[n].gate>=RETIRED,
        g.states[n].generation==s.generation,
    decreases n,
{
    if n>0 {
        quarantine_gap(g,s,t,n-1);
        let a=g.states[n-1];
        let b=g.states[n];
        let e=g.events[n-1];
        assert(between(a,b,e));
        bridge(g,s,t,n,true);
        match e {
            Event::Notify(_)=>{},
            _=>{assert(false);}
        }
    }
}

proof fn posted_late(l:Late)
    requires delayed(l),
    ensures l.f.frames[l.put].pre[l.id as int].draining,
        l.f.frames[l.put].post[l.id as int].draining,
        l.f.frames[l.put].post[l.id as int].generation==l.seat.generation,
        l.seat.publisher==Some(l.f.wakes[l.put].gate[l.f.wakes[l.put].claim]),
{
    let f=l.f;
    let p=l.put;
    let id=l.id;
    let x=f.frames[p];
    let s=x.pre[id as int];
    assert(frame(f,p));
    let gap=x.gaps[id as int];
    assert(cut(s,x.post[id as int],id,f.ops[p]));
    interleaved(l.seat,s,Event::Retire(l.close),false);
    let w=f.wakes[p];
    retire_owed(w.gate,w.claim,w.begin);
}

proof fn still_draining(l:Late,k:int)
    requires delayed(l),l.put<k<=l.take,
    ensures l.f.frames[k].pre[l.id as int].draining,
        l.f.frames[k].pre[l.id as int].gate>=RETIRED,
        l.f.frames[k].pre[l.id as int].generation==l.seat.generation,
    decreases k-l.put,
{
    reveal(linked);
    let f=l.f;
    let p=l.put;
    let id=l.id;
    let h=k-1;
    let s=f.frames[h].post[id as int];
    if h==p {
        posted_late(l);
    } else {
        still_draining(l,h);
        assert(frame(f,h));
        let old=f.frames[h].pre[id as int];
        let route=f.frames[h].gaps[id as int];
        assert(cut(old,s,id,f.ops[h]));
        assert(s.draining);
    }
    derive(f,h);
    still_present(f,id,p,h);
    assert(safe(s,true));
    let x=f.frames[k];
    let gap=x.gaps[id as int];
    assert(frame(f,k));
    quarantine_gap(gap,s,x.pre[id as int],gap.events.len() as int);
}

proof fn exact_late(l:Late)
    requires delayed(l),
    ensures source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].pre[l.id as int].draining,
        !l.f.frames[l.take].post[l.id as int].selected,
        !l.f.frames[l.take].post[l.id as int].draining,
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        l.f.frames[l.take].post[l.id as int].publisher.is_none(),
{
    reveal(linked);
    let f=l.f;
    let id=l.id;
    let j=l.take;
    let p=l.put;
    let i=selection(f,id,j);
    derive(f,j);
    assert(transition(f.q[p],f.ops[p],f.wakes[p]));
    if i<p {
        assert(rows(f.q[p].previous).contains(id));
    } else if i>p {
        still_present(f,id,p,i-1);
        link(f.q[i-1],f.q[i]);
        assert(rows(f.q[i].previous).contains(id));
    }
    assert(i==p);
    assert(selected_byte(f,j,id));
    pop_state(f,j,id);
    still_draining(l,j);
}
}

verus! {
fn late_round<T>(job:&mut Option<T>,id:usize,capacity:usize,shard:usize,previous:u8,
        head:u64,take:Result<u64,u64>,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(l):Ghost<Late>)->(out:T)
    requires delayed(l),id==shard as int*7+l.id,previous==l.close.previous,
        head==l.f.q[l.take].previous,take==Ok(head),old(job).is_some(),
        roster(set,shard,capacity,old(free)@),set.contains(id),set.len()==*old(count),
        *old(live)>0,old(free)@.no_duplicates(),
    ensures final(job).is_none(),out==old(job).unwrap(),*final(live)+1==*old(live),
        final(free)@==old(free)@.push(id),final(free)@.no_duplicates(),
        *final(count)+1==*old(count),roster(set.remove(id),shard,capacity,final(free)@),
        source(l.f.q,carries_byte(l.id),l.put,l.take),
        l.f.frames[l.take].post[l.id as int].generation==l.seat.generation,
        !l.f.frames[l.take].post[l.id as int].selected,
{
    let ghost f=l.f;
    let ghost j=l.take;
    let ghost t=f.frames[l.put].pre[l.id as int];
    let owned=take_job(job,false).unwrap();
    let mut waiting=guard_finish(previous,id,capacity,shard,live,free,count,Ghost(set),
        Ghost(l.seat),Ghost(t),Ghost(l.close),Ghost(false));
    proof {
        assert(waiting && !free@.contains(id));
        assert(*count==*old(count));
        exact_late(l);
        assert forall|k:u8| #[trigger] selected_byte(f,j,k) implies {
            let index=shard as int*7+k;
            &&& index<capacity && !free@.contains(index as usize)
            &&& f.frames[j].pre[k as int].draining==waiting
        } by {assert(k==l.id);}
    }
    let (slot,released)=recycle_worker(head,take,shard,capacity,&mut waiting,free,Ghost(f),Ghost(j));
    proof {
        let k=choose|k:u8| #[trigger] selected_byte(f,j,k) && slot==shard as int*7+k
            && released==!f.frames[j].post[k as int].selected
            && !f.frames[j].post[k as int].draining && !f.frames[j].post[k as int].owed
            && !rows(f.q[j].next).contains(k);
        assert(k==l.id);
        assert(slot==id && released && !waiting);
        returned(set,shard,capacity,old(free)@,id);
    }
    on_dequeue(count,released);
    owned
}
}
