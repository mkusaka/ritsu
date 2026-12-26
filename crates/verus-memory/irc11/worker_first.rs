// Service of an initial ticket on a word with arbitrary predecessors.
// This is included by worker_visits.rs after both worker histories.
verus! {
spec fn protected_gap(g:Gap)->bool {
    cfg!(retire_before_first_control) || forall|u:int|0<=u<g.events.len() ==> !(#[trigger] g.events[u] is Retire)
}
spec fn waiting_job(f:Flow,id:u8,i:int,j:int)->bool {
    &&& id<7 && physical(f,j) && 0<=i<j
    &&& pending_byte(f,id,i,j-1)
    &&& !f.frames[i].post[id as int].draining
    &&& forall|k:int|i<k<=j ==> #[trigger] protected_gap(f.frames[k].gaps[id as int])
}

proof fn remains_live(g:Gap,a:Seat,b:Seat,n:int)
    requires connects(g,a,b),safe(a,true),!a.draining,0<=n<=g.events.len(),
        protected_gap(g),
    ensures !g.states[n].draining && g.states[n].generation==a.generation,
    decreases n,
{
    if n>0 {
        remains_live(g,a,b,n-1);
        bridge(g,a,b,n,true);
        let prev=g.states[n-1];
        let next=g.states[n];
        let op=g.events[n-1];
        assert(between(prev,next,op));
        match op {
            Event::Notify(_)=>{},
            Event::Begin(_)=>{},
            Event::Retire(_)=>{},
            Event::Reuse=>{},
        }
    }
}

proof fn untouched_seat(a:Seat,b:Seat,id:u8,op:Change)
    requires cut(a,b,id,op),!a.draining,op!=Change::Pop(id),
    ensures !b.draining,
{
    match op {Change::Push(_)=>{},Change::Pop(_)=>{},Change::Close=>{}}
}

proof fn pending_at(f:Flow,id:u8,i:int,j:int,n:int)
    requires waiting_job(f,id,i,j),i<n<=j,
    ensures safe(f.frames[n-1].post[id as int],true),
        connects(f.frames[n].gaps[id as int],f.frames[n-1].post[id as int],f.frames[n].pre[id as int]),
        protected_gap(f.frames[n].gaps[id as int]),
{
    reveal(linked);
    assert(pending_byte(f,id,i,n-1));
    still_present(f,id,i,n-1);
    derive(f,n-1);
    assert(frame(f,n));
}

proof fn unpolled(f:Flow,id:u8,i:int,j:int,n:int)
    requires waiting_job(f,id,i,j),i<n<=j,
    ensures !f.frames[n].pre[id as int].draining,
    decreases n-i,
{
    let k=n-1;
    if i<k {
        unpolled(f,id,i,j,k);
        assert(frame(f,k));
        let evidence=f.frames[k].gaps[id as int];
        assert(f.ops[k]!=Change::Pop(id));
        untouched_seat(f.frames[k].pre[id as int],f.frames[k].post[id as int],id,f.ops[k]);
    }
    pending_at(f,id,i,j,n);
    let gap=f.frames[n].gaps[id as int];
    let a=f.frames[k].post[id as int];
    let b=f.frames[n].pre[id as int];
    assert(!a.draining);
    remains_live(gap,a,b,gap.events.len() as int);
}

proof fn initial_receipt(f:Flow,id:u8,i:int,j:int)
    requires waiting_job(f,id,i,j),f.ops[j]==Change::Pop(id),
    ensures source(f.q,carries_byte(id),i,j),selected_byte(f,j,id),
        f.frames[i].post[id as int].generation==f.frames[j].post[id as int].generation,
        f.frames[j].post[id as int].selected,
        f.q[j].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
{
    reveal(linked);
    let k=selection(f,id,j);
    if k>i {
        still_present(f,id,i,k-1);
        link(f.q[k-1],f.q[k]);
        assert(rows(f.q[k].previous).contains(id));
    }
    if k<i {
        derive(f,i);
        assert(transition(f.q[i],f.ops[i],f.wakes[i]));
        assert(rows(f.q[i].previous).contains(id));
    }
    assert(k==i);
    unpolled(f,id,i,j,j);
    pop_state(f,j,id);
}
}

verus! {
// The tour is the one already checked for cursor advances, refreshed
// CAS attempts and the active-extent path. Successful receives record
// the index of the commit in this word's modification order.
struct Site {
    view:Tour,
    receipt:Option<int>,
}

spec fn visited_word(f:Flow,id:u8,put:int,s:Site)->bool {
    match s.receipt {
        None=>!s.view.search.selected,
        Some(j)=>waiting_job(f,id,put,j) && (f.ops[j] is Pop)
            && s.view.search==selected_or_waiting(f,id,j),
    }
}

spec fn activated(f:Flow,id:u8,put:int,log:Seq<Site>)->bool {
    &&& log.len()>0 && id<7 && physical(f,put) && f.ops[put]==Change::Push(id)
    &&& tour::routed(log[0].view)
    &&& log[0].view.search==searching(f.q[put].next,id)
    &&& forall|i:int|0<i<log.len() && !log[i-1].view.search.selected ==>
        #[trigger] tour::visit()(log[i-1].view,log[i].view) && visited_word(f,id,put,log[i])
}

spec fn first_live(f:Flow,id:u8,put:int,j:int)->bool {
    &&& source(f.q,carries_byte(id),put,j) && selected_byte(f,j,id)
    &&& f.frames[put].post[id as int].generation==f.frames[j].post[id as int].generation
    &&& f.frames[j].post[id as int].selected
    &&& f.q[j].end.contains(f.wakes[put].gate[f.wakes[put].claim].end)
}

spec fn won(f:Flow,id:u8,put:int,log:Seq<Site>,n:int)->bool {
    exists|i:int| 0<i<=n && #[trigger] log[i].receipt.is_some()
        && first_live(f,id,put,log[i].receipt.unwrap())
}

proof fn before_receipt(f:Flow,id:u8,put:int,log:Seq<Site>,n:int)
    requires activated(f,id,put,log),0<=n<log.len(),!won(f,id,put,log,n),
    ensures !log[n].view.search.selected,tour::routed(log[n].view),
        n+tour::turns(log[n].view)<=tour::turns(log[0].view),
    decreases n,
{
    if n>0 {
        before_receipt(f,id,put,log,n-1);
        let s=log[n];
        assert(tour::visit()(log[n-1].view,s.view));
        tour::advance_tour(log[n-1].view,s.view);
        assert(visited_word(f,id,put,s));
        if s.view.search.selected {
            let j=s.receipt.unwrap();
            assert(f.ops[j]==Change::Pop(id));
            initial_receipt(f,id,put,j);
            assert(first_live(f,id,put,j));
            assert(won(f,id,put,log,n));
        }
    }
}

proof fn ready_bound(f:Flow,id:u8,put:int,log:Seq<Site>)
    requires activated(f,id,put,log),log.len()>13*log[0].view.words,
    ensures won(f,id,put,log,13*(log[0].view.words as int)),
{
    let n=13*log[0].view.words;
    tour::route_bound(log[0].view);
    if !won(f,id,put,log,n as int) {
        before_receipt(f,id,put,log,n as int);
        tour::route_bound(log[n as int].view);
    }
}
}

verus! {
// The source release precedes the new owner's initial notification.
// This is the program-order edge at installation on the destination.
spec fn transferred(x:Theft,d:LeaseTrace,f:Flow,id:u8,put:int,log:Seq<Site>)->bool {
    &&& shipped(x,d) && activated(f,id,put,log)
    &&& log.len()>13*log[0].view.words
    &&& f.wakes[put].gate[f.wakes[put].claim].start.contains(x.origin.mask[x.origin.release].end)
}

spec fn arrived(x:Theft,d:LeaseTrace,f:Flow,id:u8,put:int,j:int)->bool {
    &&& first_live(f,id,put,j)
    &&& f.q[j].end.contains(x.initialized)
    &&& f.q[j].end.contains(d.mask[d.claim].end)
}

proof fn carry_visibility(x:Theft,d:LeaseTrace,f:Flow,id:u8,put:int,j:int)
    requires shipped(x,d),physical(f,put),f.ops[put]==Change::Push(id),
        f.wakes[put].gate[f.wakes[put].claim].start.contains(x.origin.mask[x.origin.release].end),
        first_live(f,id,put,j),
    ensures arrived(x,d,f,id,put,j),
{
    reveal(linked);
    stolen(x,d);
    let end=f.q[j].end;
    let released=x.origin.mask[x.origin.release].end;
    let w=f.wakes[put];
    let gate=w.gate[w.claim];
    assert(frame(f,put));
    assert(posted_byte(f.q[put],id,w));
    retained(gate);
    ThreadView::contains_trans(gate.end,gate.start,released);
    ThreadView::contains_trans(end,gate.end,released);
    ThreadView::contains_trans(end,released,x.initialized);
    ThreadView::contains_trans(end,released,d.mask[d.claim].end);
}

proof fn first_carried(x:Theft,d:LeaseTrace,f:Flow,id:u8,put:int,log:Seq<Site>)->(k:int)
    requires transferred(x,d,f,id,put,log),
    ensures 0<k<=13*log[0].view.words,log[k].receipt.is_some(),
        arrived(x,d,f,id,put,log[k].receipt.unwrap()),
{
    ready_bound(f,id,put,log);
    let k=choose|k:int|0<k<=13*log[0].view.words && #[trigger] log[k].receipt.is_some()
        && first_live(f,id,put,log[k].receipt.unwrap());
    let j=log[k].receipt.unwrap();
    carry_visibility(x,d,f,id,put,j);
    k
}

proof fn admission_to_receipt(x:Theft,d:LeaseTrace,f:Flow,id:u8,put:int,log:Seq<Site>,
        ops:Seq<Mutation>,fs:Seq<BusyFrame>,r:Ring)->(n:int)
    requires transferred(x,d,f,id,put,log),
        active_schedule(x.ready,ops,fs,r,x.origin.index),
        fs[0].end@==x.put,fs.last().end@<x.steal,
        forall|k:int|x.put<k<x.steal && #[trigger] took(x.ready[k].previous,ops[k],x.origin.index)
            ==> !ticket(x.origin.index)(x.ready[k].next),
    ensures 0<n<=13*log[0].view.words,log[n].receipt.is_some(),
        arrived(x,d,f,id,put,log[n].receipt.unwrap()),
        observed_ticks(fs,fs.len()-1)<238*(r.workers as int*r.lanes),
{
    let q=x.ready;
    let lane=x.origin.index;
    stolen(x,d);
    if observed_ticks(fs,fs.len()-1)>=238*(r.workers as int*r.lanes) {
        busy_service(q,ops,fs,r,lane);
        let k=choose|k:int|fs[0].end@<k<=fs.last().end@ && #[trigger] took(q[k].previous,ops[k],lane);
        assert(ticket(lane)(q[k].previous));
    }
    first_carried(x,d,f,id,put,log)
}
}
