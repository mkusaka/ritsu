// After a first live dequeue on a previously busy word, the owner enters
// the selected generation and retires it without any new wake debt.
verus! {
struct RecordExit {
    f:Flow,
    id:u8,
    put:int,
    take:int,
    active:Seat,
    finish:Rmw<u8>,
    retired:Seat,
}
spec fn closed_turn(v:RecordExit)->bool {
    let f=v.f;
    let w=f.wakes[v.put];
    let begin=w.gate[w.begin];
    &&& waiting_job(f,v.id,v.put,v.take)
    &&& f.ops[v.take]==Change::Pop(v.id)
    &&& between(f.frames[v.take].post[v.id as int],v.active,Event::Begin(begin))
    &&& begin.start.contains(f.q[v.take].end)
    &&& between(v.active,v.retired,Event::Retire(v.finish))
    &&& v.finish.before==begin.after && v.finish.start.contains(begin.end)
}

proof fn record_begin(v:RecordExit)
    requires closed_turn(v),
    ensures first_live(v.f,v.id,v.put,v.take),safe(v.active,false),!v.active.owed,!v.retired.draining,
        v.retired.generation==v.f.frames[v.put].post[v.id as int].generation,
        v.finish.start.contains(v.f.q[v.take].end),
        ({
            let w=v.f.wakes[v.put];
            &&& w.gate[w.begin].end.contains(v.f.q[v.take].end)
            &&& forall|k:int| w.claim<=k<w.begin ==>
                #[trigger] w.gate[w.begin].end.contains(w.gate[k].start)
        }),
{
    reveal(linked);
    let f=v.f;
    let id=v.id;
    let i=v.put;
    let j=v.take;
    let w=f.wakes[i];
    let begin=w.gate[w.begin];
    initial_receipt(f,id,i,j);
    derive(f,j);
    pop_state(f,j,id);
    let post=f.frames[j].post[id as int];
    assert(safe(post,false));
    interleaved(post,v.active,Event::Begin(begin),false);
    interleaved(v.active,v.retired,Event::Retire(v.finish),false);
    assert(frame(f,i));
    assert(frame(f,j));
    owner_begin(w.gate,w.claim,w.begin,f.q,i,j);
    retained(begin);
    ThreadView::contains_trans(begin.end,begin.start,f.q[j].end);
    ThreadView::contains_trans(v.finish.start,begin.end,f.q[j].end);
}

// This is the TicketExecutor abort flag. A different path tests a
// disarmed remote registration after an allowed Job::begin.
proof fn record_skip(v:RecordExit,c:Cancel,value:bool)
    requires closed_turn(v),merged_on(v.f.wakes[v.put],c,value),v.finish.start.contains(c.after),
    ensures !allowed(value),v.finish.start.contains(c.stores[c.index].start),
        c.time>=c.stores[c.index].ts,
{
    reveal(linked);
    record_begin(v);
    let f=v.f;
    let w=f.wakes[v.put];
    let a=c.stores[c.index];
    assert(frame(f,v.put));
    assert(frame(f,v.take));
    cancelled_in_burst(a,c.stores,c.index,c.init,c.view,w.gate,w.claim,c.wake,w.begin,
        f.q,v.put,v.take,c.stores.last().after,c.before,c.after,c.msg,c.time,value);
    ThreadView::contains_trans(v.finish.start,c.after,a.start);
}

fn record_abort<T>(job:&mut Option<T>,slot:usize,capacity:usize,live:&mut usize,free:&mut Vec<usize>,
        count:&mut usize,previous:u8,value:bool,Ghost(v):Ghost<RecordExit>,Ghost(c):Ghost<Cancel>,
        Ghost(set):Ghost<Set<usize>>)->(out:(T,bool))
    requires closed_turn(v),merged_on(v.f.wakes[v.put],c,value),v.finish.start.contains(c.after),
        old(job).is_some(),previous==v.finish.previous,slot as int%7==v.id,
        *old(live)>0,old(free)@.no_duplicates(),roster(set,(slot as int/7) as usize,capacity,old(free)@),
        set.contains(slot),set.len()==*old(count),
    ensures !out.1,out.0==old(job).unwrap(),final(job).is_none(),
        final(free)@==old(free)@.push(slot),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),*final(count)+1==*old(count),
        !v.retired.draining,v.finish.start.contains(c.stores[c.index].start),
        v.retired.generation==v.f.frames[v.put].post[v.id as int].generation,
        first_live(v.f,v.id,v.put,v.take),
{
    proof {
        record_begin(v);
        record_skip(v,c,value);
    }
    let poll=observed_poll(if cfg!(skip_merged_flag_control) {false} else {value});
    let handle=take_job(job,false).unwrap();
    let shard=routes::locate(slot).0;
    assert(shard==slot as int/7);
    let debt=guard_finish(previous,slot,capacity,shard,live,free,count,Ghost(set),
        Ghost(v.active),Ghost(v.retired),Ghost(v.finish),Ghost(false));
    assert(!debt);
    (handle,poll)
}
}

verus! {
// A single movable owning handle spans installation and the final
// target visit. Moving it does not relocate the typed future allocation.
struct Installed<F> {
    slot:usize,
    body:Payload<F>,
    credit:Credit,
    history:Ghost<(Theft,LeaseTrace,Flow,u8,int)>,
}
spec fn installed<F>(job:Installed<F>,x:Theft,d:LeaseTrace,f:Flow,id:u8,i:int,dst:LaneReceipt)->bool {
    &&& job.history@==(x,d,f,id,i) && job.body.live()
    &&& job.credit.worker==dst.worker && job.credit.position==dst.lane as int*7+d.index
    &&& job.slot as int%7==id && matches_lane(dst,d)
    &&& shipped(x,d)
    &&& f.wakes[i].gate[f.wakes[i].claim].start.contains(x.origin.mask[x.origin.release].end)
}

fn record_offer<F>(cell:&PCell<Option<Cargo<Payload<F>>>>,
        Tracked(token):Tracked<&mut PointsTo<Option<Cargo<Payload<F>>>>>,
        src:&LaneReceipt,dst:&LaneReceipt,lease:Payload<F>,free:&mut Vec<usize>,regions:&mut Vec<usize>,
        extent:&mut usize,live:&mut usize,cap:usize,words:usize,cursor:usize,prior:u8,current:u64,put:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)
        ->(out:(Installed<F>,u8))
    requires cell.id()==old(token).id(),old(token).value().is_none(),lease.live(),
        shipped(x,d),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,d),
        f.wakes[i].gate[f.wakes[i].claim].start.contains(x.origin.mask[x.origin.release].end),
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        old(free)@.len()>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=words,cap<=words as int*7,
        cursor==0 || cursor<*old(extent),physical(f,i),pending_byte(f,id,i,i),
        old(free)@.last() as int%7==id,current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        installed(out.0,x,d,f,id,i,*dst),out.0.body==lease,
        src.previous|out.1==x.origin.mask[x.origin.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        out.0.slot==old(free)@.last(),out.0.slot<cap,cursor<*final(extent)<=words,
        final(free)@==old(free)@.drop_last(),final(free)@.no_duplicates(),*final(live)==*old(live)+1,
        partition(used.insert(out.0.slot),cap,final(free)@,final(regions)@),
        routes::covers(used.insert(out.0.slot),*final(extent)),
        routes::occupied_regions(used.insert(out.0.slot),final(regions)@),
        ({
            let first=placed(searching(f.q[i].next,id),cursor,out.0.slot,words);
            travelling(f,id,i,seq![silent(first)],first)
        }),
{
    let (task,source,returned)=take_stolen(cell,Tracked(&mut *token),Some(lease),src,dst,
        Ghost(stage),Ghost(x),Ghost(d));
    let task=accept_claim(Some(task),false).ok().unwrap().unwrap();
    let slot=record_install(free,regions,extent,live,cap,words,cursor,prior,current,put,
        Ghost(used),Ghost(f),Ghost(i),Ghost(id));
    let job=Installed{slot,body:task.outcome.unwrap(),credit:task.credit,history:Ghost((x,d,f,id,i))};
    (job,returned)
}

spec fn retired_route(x:Theft,a:Admission,v:RecordExit)->bool {
    let s=x.origin;
    let d=a.trace;
    let w=v.f.wakes[v.put];
    &&& reuse_after(s,x.reuse) && reuse_after(d,a.next)
    &&& a.cleaned.contains(w.gate[w.begin].end)
    &&& d.mask[d.release].start.contains(a.cleaned)
    &&& v.finish.start.contains(d.mask[d.release].end)
}

proof fn record_reuse(x:Theft,a:Admission,v:RecordExit)
    requires closed_turn(v),retired_route(x,a,v),shipped(x,a.trace),
        arrived(x,a.trace,v.f,v.id,v.put,v.take),
    ensures x.origin.mask[x.reuse].end.contains(x.empty.end),
        x.origin.mask[x.reuse].end.contains(x.initialized),
        a.trace.mask[a.next].end.contains(a.cleaned),
        a.trace.mask[a.next].end.contains(x.initialized),
        a.trace.mask[a.next].end.contains(a.trace.mask[a.trace.claim].end),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
{
    record_begin(v);
    stolen(x,a.trace);
    let s=x.origin;
    let d=a.trace;
    let receipt=v.f.q[v.take].end;
    let gate=v.f.wakes[v.put];
    let started=gate.gate[gate.begin].end;
    let reserved=d.mask[d.claim].end;
    sees_cleanup(s,x.reuse,x.empty.end);
    ThreadView::contains_trans(s.mask[x.reuse].end,x.empty.end,x.initialized);
    sees_cleanup(d,a.next,a.cleaned);
    ThreadView::contains_trans(a.cleaned,started,receipt);
    ThreadView::contains_trans(d.mask[a.next].end,a.cleaned,receipt);
    ThreadView::contains_trans(d.mask[a.next].end,receipt,reserved);
    ThreadView::contains_trans(d.mask[a.next].end,receipt,x.initialized);
}
}

verus! {
// Derive the selected-slot mapping from the first receipt and the
// occupied index. The owner does not take a caller-supplied drain bit.
fn record_collect(slot:usize,extent:usize,words:usize,cap:usize,free:&mut Vec<usize>,
        word:u64,cas:Result<u64,u64>,Ghost(v):Ghost<RecordExit>,Ghost(log):Ghost<Seq<Site>>,
        Ghost(x):Ghost<Theft>,Ghost(a):Ghost<Admission>)->(out:(usize,u8))
    requires closed_turn(v),retired_route(x,a,v),shipped(x,a.trace),
        v.f.wakes[v.put].gate[v.f.wakes[v.put].claim].start.contains(x.origin.mask[x.origin.release].end),
        travelling(v.f,v.id,v.put,log,on_word(word,v.id,words)),
        word==v.f.q[v.take].previous,cas==Ok(word),
        slot as int%7==v.id,slot<cap,slot as int/7<extent<=words,
        old(free)@.no_duplicates(),!old(free)@.contains(slot),
    ensures out.0==slot,out.1==v.id,log.len()<=13*words,final(free)@==old(free)@,
        arrived(x,a.trace,v.f,v.id,v.put,v.take),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        a.trace.mask[a.next].end.contains(x.initialized),a.trace.mask[a.next].end.contains(a.cleaned),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
        v.retired.generation==v.f.frames[v.put].post[v.id as int].generation,
{
    let ghost f=v.f;
    let ghost id=v.id;
    let ghost j=v.take;
    let (shard,byte)=routes::locate(slot);
    let mut draining=false;
    proof {
        assert(shard==slot as int/7 && byte==id);
        record_begin(v);
        pop_state(f,j,id);
        assert forall|b:u8| #[trigger] selected_byte(f,j,b) implies {
            let index=shard as int*7+b;
            &&& index<cap && !free@.contains(index as usize)
            &&& f.frames[j].pre[b as int].draining==draining
        } by {assert(b==id);}
    }
    let (actual,_,discarded)=record_dequeue(slot,extent,words,word,cas,cap,&mut draining,free,
        Ghost(f),Ghost(id),Ghost(v.put),Ghost(j),Ghost(log),Ghost(x),Ghost(a.trace));
    proof {
        if actual!=slot {
            assert(pending_byte(f,id,v.put,j));
            assert(f.ops[j]!=Change::Pop(id));
        }
        assert(!discarded);
        record_reuse(x,a,v);
    }
    (actual,byte)
}

fn record_finish(slot:usize,cap:usize,previous:u8,live:&mut usize,free:&mut Vec<usize>,
        regions:&mut Vec<usize>,Ghost(used):Ghost<Set<usize>>,Ghost(v):Ghost<RecordExit>)
    requires closed_turn(v),slot as int%7==v.id,previous==v.finish.previous,
        *old(live)>0,old(free)@.no_duplicates(),used.contains(slot),
        partition(used,cap,old(free)@,old(regions)@),
    ensures final(free)@==old(free)@.push(slot),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),!v.retired.draining,
        partition(used.remove(slot),cap,final(free)@,final(regions)@),
        routes::occupied_regions(used.remove(slot),final(regions)@),
{
    let (shard,_)=routes::locate(slot);
    let index=routes::slot_region(slot);
    let ghost region=region_members(used,index as int);
    proof {
        record_begin(v);
        occupied_snapshot(used,cap,free@,regions@,shard);
        released_partition(used,cap,free@,regions@,slot);
        assert(index==shard as int/8);
        assert(region.contains(slot));
    }
    let mut count=regions[index];
    let debt=guard_finish(previous,slot,cap,shard,live,free,&mut count,Ghost(region),
        Ghost(v.active),Ghost(v.retired),Ghost(v.finish),Ghost(false));
    assert(!debt);
    regions.set(index,count);
    proof {occupied_snapshot(used.remove(slot),cap,free@,regions@,shard);}
}
}

verus! {
// The ticket signal permits entry. An early remote cancellation still
// disarms registration before the user future runs. Transfer a single
// body permission through release and return its empty allocation.
fn record_complete<F,H,T>(job:Installed<F>,dst:&LaneReceipt,handle:H,value:Option<T>,
        parent:Option<usize>,early:bool,abandoned:bool,before:bool,clean:bool,
        extent:usize,words:usize,cap:usize,live:&mut usize,free:&mut Vec<usize>,regions:&mut Vec<usize>,
        word:u64,cas:Result<u64,u64>,previous:u8,Ghost(used):Ghost<Set<usize>>,
        Ghost(v):Ghost<RecordExit>,Ghost(log):Ghost<Seq<Site>>,Ghost(x):Ghost<Theft>,Ghost(a):Ghost<Admission>)
        ->(out:(Payload<F>,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>,u8))
    requires closed_turn(v),retired_route(x,a,v),installed(job,x,a.trace,v.f,v.id,v.put,*dst),
        travelling(v.f,v.id,v.put,log,on_word(word,v.id,words)),
        word==v.f.q[v.take].previous,cas==Ok(word),previous==v.finish.previous,
        early ==> value.is_none(),extent<=words,routes::covers(used,extent),
        *old(live)>0,old(free)@.no_duplicates(),used.contains(job.slot),
        partition(used,cap,old(free)@,old(regions)@),
    ensures out.0.owns(),out.0.body==job.body.body,out.0.perm@.value().is_none(),
        out.1==handle,out.2==!early,
        out.3==if abandoned || !clean {None} else {value},
        out.4==if abandoned || !clean {value} else {None},
        out.5==if abandoned && before {None} else {parent},
        out.6==if abandoned && before {parent} else {None},
        out.7==if abandoned && before && !early {Some(v.id)} else {None},
        dst.previous|out.8==a.trace.mask[a.trace.release].next,out.8==1u8<<a.trace.index,
        final(free)@==old(free)@.push(job.slot),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),!v.retired.draining,log.len()<=13*words,
        partition(used.remove(job.slot),cap,final(free)@,final(regions)@),
        routes::occupied_regions(used.remove(job.slot),final(regions)@),
        arrived(x,a.trace,v.f,v.id,v.put,v.take),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        a.trace.mask[a.next].end.contains(x.initialized),a.trace.mask[a.next].end.contains(a.cleaned),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
        v.retired.generation==v.f.frames[v.put].post[v.id as int].generation,
{
    let (slot,byte)=record_collect(job.slot,extent,words,cap,free,word,cas,
        Ghost(v),Ghost(log),Ghost(x),Ghost(a));
    let enter=observed_poll(false);
    assert(enter);
    let Payload{body,perm}=job.body;
    let mut credit=Some(job.credit.position);
    let mut receipt=Some(handle);
    let (perm,owner,run,seen,rejected,wake,removed,due,bit)=reply::finish_body(
        body,perm,&mut credit,&mut receipt,byte,value,Some(None),early,abandoned,before,clean,
        parent,dst.previous,Ghost(a.trace),Ghost(dst.lane));
    assert(credit.is_none() && receipt.is_none());
    let mut stored=Some(Payload{body,perm});
    let retired=take_job(&mut stored,false).unwrap();
    assert(stored.is_none());
    record_finish(slot,cap,previous,live,free,regions,Ghost(used),Ghost(v));
    (retired,owner,run,seen,rejected,wake,removed,due,bit)
}
}
