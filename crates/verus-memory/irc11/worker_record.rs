// An erased history under construction. No padding or future service
// assumption is required for a prefix that has executed so far.
verus! {
spec fn travelling(f:Flow,id:u8,i:int,log:Seq<Site>,view:Tour)->bool {
    &&& activated(f,id,i,log)
    &&& log.last().view==view && view.words==log[0].view.words
    &&& !view.search.selected && tour::routed(view)
    &&& log.len()-1+tour::turns(view)<=tour::turns(log[0].view)
}

spec fn silent(view:Tour)->Site {Site{view,receipt:None}}

proof fn advance_record(f:Flow,id:u8,i:int,log:Seq<Site>,s:Site)
    requires travelling(f,id,i,log,log.last().view),
        tour::visit()(log.last().view,s.view),visited_word(f,id,i,s),
    ensures activated(f,id,i,log.push(s)),log.len()<=13*log[0].view.words,
        !s.view.search.selected ==> travelling(f,id,i,log.push(s),s.view),
        s.view.search.selected ==> s.receipt.is_some() && first_live(f,id,i,s.receipt.unwrap()),
{
    let next=log.push(s);
    assert(next[0]==log[0]);
    assert forall|k:int|0<k<next.len() && !next[k-1].view.search.selected implies
        #[trigger] tour::visit()(next[k-1].view,next[k].view) && visited_word(f,id,i,next[k]) by {
        assert(next[k-1]==log[k-1]);
        if k<log.len() {assert(next[k]==log[k]);}
    }
    tour::advance_tour(log.last().view,s.view);
    tour::route_bound(log[0].view);
    if s.view.search.selected {
        let j=s.receipt.unwrap();
        assert(f.ops[j]==Change::Pop(id));
        initial_receipt(f,id,i,j);
    }
}

fn record_install(free:&mut Vec<usize>,regions:&mut Vec<usize>,extent:&mut usize,
        live:&mut usize,cap:usize,words:usize,cursor:usize,prior:u8,current:u64,put:Result<u64,u64>,
        Ghost(used):Ghost<Set<usize>>,Ghost(f):Ghost<Flow>,Ghost(i):Ghost<int>,Ghost(id):Ghost<u8>)
        ->(out:usize)
    requires partition(used,cap,old(free)@,old(regions)@),old(free)@.no_duplicates(),
        old(free)@.len()>0,*old(live)+old(free)@.len()<=cap,
        routes::covers(used,*old(extent)),*old(extent)<=words,cap<=words as int*7,
        cursor==0 || cursor<*old(extent),physical(f,i),pending_byte(f,id,i,i),
        old(free)@.last() as int%7==id,current==f.q[i].previous,put==Ok(current),
        prior==f.wakes[i].gate[f.wakes[i].claim].previous,
    ensures out==old(free)@.last(),out<cap,cursor<*final(extent)<=words,
        final(free)@==old(free)@.drop_last(),final(free)@.no_duplicates(),*final(live)==*old(live)+1,
        partition(used.insert(out),cap,final(free)@,final(regions)@),
        routes::covers(used.insert(out),*final(extent)),
        routes::occupied_regions(used.insert(out),final(regions)@),
        f.q[i].end.contains(f.wakes[i].gate[f.wakes[i].claim].end),
        ({
            let first=placed(searching(f.q[i].next,id),cursor,out,words);
            travelling(f,id,i,seq![silent(first)],first)
        }),
{
    let slot=install_pending(free,regions,extent,live,cap,words,prior,current,put,
        Ghost(used),Ghost(f),Ghost(i),Ghost(id));
    proof {
        assert(used.insert(slot).contains(slot));
        assert(slot as int/7<*extent);
        assert(cursor<*extent);
        probe_ready(f,id,i,i);
        let first=placed(searching(f.q[i].next,id),cursor,slot,words);
        assert(first.distance<words);
        assert(frame(f,i));
        assert(tour::routed(first));
    }
    slot
}

fn record_other(cursor:usize,count:usize,words:usize,budget:usize,slot:usize,
        free:usize,capacity:usize,regions:&Vec<usize>,Ghost(used):Ghost<Set<usize>>,
        Ghost(s):Ghost<Search>,Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,
        Ghost(i):Ghost<int>,Ghost(log):Ghost<Seq<Site>>)->(out:(usize,usize))
    requires cursor<count<=words,0<budget<=count,count<=regions@.len()*8,
        free<=capacity,routes::covers(used,count),used.contains(slot),
        routes::occupied_regions(used,regions@),cursor!=slot as int/7,
        travelling(f,id,i,log,placed(s,cursor,slot,words)),
    ensures out.0<count,out.1<budget,({
        let view=placed(s,out.0,slot,words);
        travelling(f,id,i,log.push(silent(view)),view)
    }),
{
    let out=visit_other(cursor,count,words,budget,slot,free,capacity,regions,Ghost(used),Ghost(s));
    proof {advance_record(f,id,i,log,silent(placed(s,out.0,slot,words)));}
    out
}
}

verus! {
proof fn record_load(f:Flow,id:u8,i:int,b:int,r:ScanLoad,words:usize,log:Seq<Site>)
    requires producers(f,id,i,b,r.index),loaded(f,b,r),
        travelling(f,id,i,log,on_word(f.q[b].next,id,words)),
    ensures ({
        let view=on_word(r.word,id,words);
        travelling(f,id,i,if view==log.last().view {log} else {log.push(silent(view))},view)
    }),
{
    visit_load(f,id,i,b,r,words);
    let view=on_word(r.word,id,words);
    if view!=log.last().view {advance_record(f,id,i,log,silent(view));}
}

fn record_retry(word:u64,actual:u64,words:usize,Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,
        Ghost(i):Ghost<int>,Ghost(b):Ghost<int>,Ghost(j):Ghost<int>,Ghost(r):Ghost<ScanLoad>,
        Ghost(a):Ghost<retry::Attempt<u64>>,Ghost(log):Ghost<Seq<Site>>)->(out:u64)
    requires raced_probe(f,id,i,b,j,r,a),word==r.word,actual==a.actual,
        travelling(f,id,i,log,on_word(word,id,words)),
    ensures out==actual,({
        let view=on_word(out,id,words);
        travelling(f,id,i,log.push(silent(view)),view)
    }),loaded(f,b,ScanLoad{start:a.start,end:a.end,index:j,word:out,
            ts:a.op.load_timestamp,msg:a.op.load_message_view}),
{
    let out=visit_retry(word,actual,words,Ghost(f),Ghost(id),Ghost(i),Ghost(b),Ghost(j),Ghost(r),Ghost(a));
    proof {advance_record(f,id,i,log,silent(on_word(out,id,words)));}
    out
}

spec fn received_site(f:Flow,id:u8,j:int,cursor:usize,slot:usize,words:usize)->Site {
    let view=placed(selected_or_waiting(f,id,j),cursor,slot,words);
    Site{view,receipt:Some(j)}
}

// This returns the actual byte and the next cursor. The first target
// claim completes the prefix, while predecessor pops extend it.
fn record_receipt(slot:usize,count:usize,words:usize,word:u64,cas:Result<u64,u64>,
        Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,
        Ghost(log):Ghost<Seq<Site>>)->(out:(u8,usize))
    requires waiting_job(f,id,i,j),f.ops[j] is Pop,
        slot as int/7<count<=words,slot as int%7==id,word==f.q[j].previous,cas==Ok(word),
        travelling(f,id,i,log,on_word(word,id,words)),
    ensures out.1<count,selected_byte(f,j,out.0),log.len()<=13*words,
        out.0==id ==> first_live(f,id,i,j),
        out.0!=id ==> pending_byte(f,id,i,j),
        ({
            let next=received_site(f,id,j,out.1,slot,words);
            &&& activated(f,id,i,log.push(next))
            &&& out.0!=id ==> travelling(f,id,i,log.push(next),next.view)
        }),
{
    let out=visit_receipt(slot,count,words,word,cas,Ghost(f),Ghost(id),Ghost(i),Ghost(j));
    proof {
        let next=received_site(f,id,j,out.1,slot,words);
        advance_record(f,id,i,log,next);
        assert(next.view.search.selected==(out.0==id));
        assert(log.last().view.words==words);
        assert(log[0].view.words==words);
    }
    out
}
}

verus! {
// A winning pop of the installed slot takes the ordinary poll branch.
// Other bytes may still correspond to older wake debts and follow the
// normal discard rule. A shard match alone does not identify the job.
fn record_dequeue(slot:usize,count:usize,words:usize,word:u64,cas:Result<u64,u64>,
        capacity:usize,draining:&mut bool,free:&mut Vec<usize>,
        Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,
        Ghost(log):Ghost<Seq<Site>>,Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)
        ->(out:(usize,usize,bool))
    requires waiting_job(f,id,i,j),mapped(f,j,(slot as int/7) as usize,capacity,old(free)@,*old(draining)),
        slot as int/7<count<=words,slot as int%7==id,word==f.q[j].previous,cas==Ok(word),
        travelling(f,id,i,log,on_word(word,id,words)),shipped(x,d),
        f.wakes[i].gate[f.wakes[i].claim].start.contains(x.origin.mask[x.origin.release].end),
    ensures out.0<capacity,out.1<count,log.len()<=13*words,
        final(free)@==if out.2 {old(free)@.push(out.0)} else {old(free)@},
        out.0==slot ==> !out.2 && arrived(x,d,f,id,i,j),
        out.0!=slot ==> pending_byte(f,id,i,j) && ({
            let s=received_site(f,id,j,out.1,slot,words);
            travelling(f,id,i,log.push(s),s.view)
        }),
{
    let (byte,cursor)=record_receipt(slot,count,words,word,cas,Ghost(f),Ghost(id),Ghost(i),Ghost(j),Ghost(log));
    proof {
        pop_state(f,j,byte);
        assert(f.frames[j].pre[byte as int].draining==*draining);
        if byte==id {
            carry_visibility(x,d,f,id,i,j);
            assert(!*draining);
        }
    }
    let shard=routes::locate(slot).0;
    assert(shard==slot as int/7);
    let actual=routes::restore(shard,byte);
    assert((actual==slot)==(byte==id));
    if cfg!(discard_installed_control) && actual==slot { *draining=true; }
    let released=discard_stale(actual,draining,free);
    (actual,cursor,released)
}
}
