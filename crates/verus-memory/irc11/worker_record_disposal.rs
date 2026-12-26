// Paired clients. A nonduplicable counted handle is returned to the
// worker between publication and the final target visit.
verus! {
struct DispatchBody<F> {
    job:Installed<F>,
    refs:counter::Registry<F>,
    first:Ghost<Tour>,
}

fn record_transport<F>(future:F,src:&LaneReceipt,dst:&LaneReceipt,embedded:bool,
        free:&mut Vec<usize>,regions:&mut Vec<usize>,extent:&mut usize,live:&mut usize,
        cap:usize,words:usize,cursor:usize,prior:u8,current:u64,put:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(id):Ghost<u8>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)
        ->(out:(DispatchBody<F>,u8))
    requires shipped(x,d),staged(stage,x),src.worker!=dst.worker,
        matches_lane(*src,x.origin),matches_lane(*dst,d),
        f.wakes[i].gate[f.wakes[i].claim].start.contains(x.origin.mask[x.origin.release].end),
        partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        old(free)@.len()>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=words,cap<=words as int*7,
        cursor==0 || cursor<*old(extent),physical(f,i),pending_byte(f,id,i,i),
        old(free)@.last() as int%7==id,current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
    ensures installed(out.0.job,x,d,f,id,i,*dst),out.0.refs.valid(out.0.job.body),
        out.0.job.body.perm@.value()==Some(future),src.previous|out.1==x.origin.mask[x.origin.release].next,
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        out.0.job.slot==old(free)@.last(),out.0.job.slot<cap,cursor<*final(extent)<=words,
        final(free)@==old(free)@.drop_last(),final(free)@.no_duplicates(),*final(live)==*old(live)+1,
        partition(used.insert(out.0.job.slot),cap,final(free)@,final(regions)@),
        routes::covers(used.insert(out.0.job.slot),*final(extent)),
        routes::occupied_regions(used.insert(out.0.job.slot),final(regions)@),
        out.0.first@==placed(searching(f.q[i].next,id),cursor,out.0.job.slot,words),
        travelling(f,id,i,seq![silent(out.0.first@)],out.0.first@),
{
    let (cell,Tracked(mut token))=PCell::new(None::<Cargo<Payload<F>>>);
    let lease=Payload::new(future);
    let refs=counter::bind(&lease,embedded);
    let (job,bit)=record_offer(&cell,Tracked(&mut token),src,dst,lease,free,regions,extent,live,cap,
        words,cursor,prior,current,put,Ghost(used),Ghost(f),Ghost(i),Ghost(id),Ghost(stage),Ghost(x),Ghost(d));
    let emptied=cell.into_inner(Tracked(token));
    assert(emptied.is_none());
    let first=Ghost(placed(searching(f.q[i].next,id),cursor,job.slot,words));
    (DispatchBody{job,refs,first},bit)
}

// An already captured worker wake needs its own service path if the
// receipt is withdrawn before publication. Exclude that pending debt.
fn record_dispose<F,H,T>(body:DispatchBody<F>,dst:&LaneReceipt,handle:H,value:Option<T>,
        parent:Option<usize>,early:bool,abandoned:bool,before:bool,clean:bool,
        extent:usize,words:usize,cap:usize,live:&mut usize,free:&mut Vec<usize>,regions:&mut Vec<usize>,
        word:u64,cas:Result<u64,u64>,previous:u8,upgrade:bool,worker_first:bool,copies:usize,
        Ghost(used):Ghost<Set<usize>>,Ghost(v):Ghost<RecordExit>,Ghost(log):Ghost<Seq<Site>>,
        Ghost(x):Ghost<Theft>,Ghost(a):Ghost<Admission>)
        ->(out:(Ghost<counter::Disposal<F>>,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,u8,bool))
    requires closed_turn(v),retired_route(x,a,v),installed(body.job,x,a.trace,v.f,v.id,v.put,*dst),
        body.refs.valid(body.job.body),copies<usize::MAX,abandoned && before ==> early,
        travelling(v.f,v.id,v.put,log,on_word(word,v.id,words)),log[0]==silent(body.first@),
        word==v.f.q[v.take].previous,cas==Ok(word),previous==v.finish.previous,
        early ==> value.is_none(),extent<=words,routes::covers(used,extent),
        *old(live)>0,old(free)@.no_duplicates(),used.contains(body.job.slot),
        partition(used,cap,old(free)@,old(regions)@),
    ensures out.0@.closed(),out.0@.address==body.job.body.body,out.8 ==> upgrade,
        out.1==handle,out.2==!early,
        out.3==if abandoned || !clean {None} else {value},
        out.4==if abandoned || !clean {value} else {None},
        out.5==if abandoned && before {None} else {parent},
        out.6==if abandoned && before {parent} else {None},
        dst.previous|out.7==a.trace.mask[a.trace.release].next,out.7==1u8<<a.trace.index,
        final(free)@==old(free)@.push(body.job.slot),final(free)@.no_duplicates(),
        *final(live)+1==*old(live),!v.retired.draining,log.len()<=13*words,
        partition(used.remove(body.job.slot),cap,final(free)@,final(regions)@),
        routes::occupied_regions(used.remove(body.job.slot),final(regions)@),
        arrived(x,a.trace,v.f,v.id,v.put,v.take),
        x.origin.mask[x.reuse].end.contains(x.empty.end),
        a.trace.mask[a.next].end.contains(x.initialized),a.trace.mask[a.next].end.contains(a.cleaned),
        source(a.trace.mask,available_bit(a.trace.index),a.trace.release,a.next),
        v.retired.generation==v.f.frames[v.put].post[v.id as int].generation,
{
    let ghost initial=body.job.body;
    let (empty,owner,run,seen,rejected,wake,removed,due,bit)=record_complete(
        body.job,dst,handle,value,parent,early,abandoned,before,clean,extent,words,
        cap,live,free,regions,word,cas,previous,Ghost(used),Ghost(v),Ghost(log),Ghost(x),Ghost(a));
    assert(due.is_none());
    proof {counter::same_storage(body.refs,initial,empty);}
    let (won,disposed)=counter::observer_lifetime(body.refs,empty,upgrade,worker_first,copies);
    (disposed,owner,run,seen,rejected,wake,removed,bit,won)
}
}
