// An initially empty word receives a fresh task. Other producers may
// append while its gate coalesces. Follow the first successful receive
// through the owner begin and a terminal poll with no new wake debt.
include!("worker_install.rs");
include!("../../ritsu/src/ticket_owned.rs");
macro_rules! checked_owned {
    (fn take_job<T>($j:ident:&mut Option<T>,$p:ident:bool)->Option<T> $body:block) => {
        verus! {
            fn take_job<T>($j:&mut Option<T>,$p:bool)->(out:Option<T>)
                ensures $p ==> out.is_none() && *final($j)==*old($j),
                    !$p ==> out==*old($j) && final($j).is_none(),
            {
                if cfg!(orphan_job_control) {return None;}
                $body
            }
        }
    };
}
owned_steps!(checked_owned);
macro_rules! check_branch {
    ($store:item fn can_poll($flag:ident:&AtomicBool)->bool {
        $neg:tt $read:ident.load(Ordering::$order:ident)
    }) => {
        verus! {
            fn observed_poll(value:bool)->(out:bool)
                ensures out==allowed(value),
            {
                $neg value
            }
        }
    };
}
abort_steps!(check_branch);

verus! {
struct Round {
    initial:First,
    f:Flow,
    last:int,
    byte:u8,
    shard:usize,
    after_begin:Seat,
    finish:Rmw<u8>,
    retired:Seat,
}

spec fn dispatched(r:Round)->bool {
    let f=r.f;
    let j=r.last;
    let id=r.byte;
    let w=f.wakes[0];
    let begin=w.gate[w.begin];
    &&& physical(f,j) && j>0 && id<7
    &&& f.q[0]==r.initial.put && r.initial.gate==w.gate[w.claim]
    &&& f.ops[0]==Change::Push(id) && f.ops[j]==Change::Pop(id)
    &&& forall|k:int|0<k<j ==> #[trigger] f.ops[k]!=Change::Pop(id)
    &&& begin.start.contains(f.q[j].end)
    &&& between(f.frames[j].post[id as int],r.after_begin,Event::Begin(begin))
    &&& between(r.after_begin,r.retired,Event::Retire(r.finish))
    &&& r.finish.before==begin.after
    &&& r.finish.start.contains(begin.end)
}

// Recover the initial publication without requiring a source annotation
// on any receipt. A later publication of the same byte would need a pop.
proof fn first_source(f:Flow,id:u8,j:int)
    requires physical(f,j),j>0,id<7,
        f.ops[0]==Change::Push(id),f.ops[j]==Change::Pop(id),
        f.q[0].before.hist().is_max_timestamp(f.q[0].op.load_timestamp),
        forall|k:int|0<k<j ==> #[trigger] f.ops[k]!=Change::Pop(id),
    ensures source(f.q,carries_byte(id),0,j),selected_byte(f,j,id),
{
    reveal(linked);
    let i=selection(f,id,j);
    if i>0 {
        still_present(f,id,0,i-1);
        link(f.q[i-1],f.q[i]);
        assert(rows(f.q[i].previous).contains(id));
    }
    assert(i==0);
    assert(source(f.q,carries_byte(id),0,j));
}

proof fn live_dispatch(r:Round,current:u64)
    requires dispatched(r),first(r.initial,current,r.byte),
    ensures source(r.f.q,carries_byte(r.byte),0,r.last),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        !r.f.frames[r.last].pre[r.byte as int].draining,
        safe(r.after_begin,false),!r.after_begin.owed,!r.retired.draining,
        r.finish.start.contains(r.initial.gate.end),
{
    let f=r.f;
    let id=r.byte;
    let j=r.last;
    first_source(f,id,j);
    let i=selection(f,id,j);
    assert(i==0);
    pop_state(f,j,id);
    derive(f,j);
    let w=f.wakes[0];
    let g=w.gate[w.begin];
    let s=f.frames[j].post[id as int];
    assert(safe(s,false));
    interleaved(s,r.after_begin,Event::Begin(g),false);
    interleaved(r.after_begin,r.retired,Event::Retire(r.finish),false);
    assert(frame(f,0));
    owner_begin(w.gate,w.claim,w.begin,f.q,0,j);
    ThreadView::contains_trans(g.start,f.q[j].end,r.initial.gate.end);
    ThreadView::contains_strict_contains(g.end,g.op.intermediate_thread_view);
    ThreadView::contains_trans(g.end,g.op.intermediate_thread_view,g.start);
    ThreadView::contains_trans(g.end,g.start,r.initial.gate.end);
    ThreadView::contains_trans(r.finish.start,g.end,r.initial.gate.end);
}
}

verus! {
spec fn admitted(r:Round,capacity:usize,set:Set<usize>,free:Seq<usize>,live:usize,
        count:usize,current:u64,put:Result<u64,u64>)->bool {
    &&& dispatched(r) && first(r.initial,current,r.byte) && put==Ok(current)
    &&& free.no_duplicates() && live+free.len()<=capacity && free.len()>0
    &&& roster(set,r.shard,capacity,free) && set.len()==count
    &&& free.last()<capacity && free.last()==r.shard as int*7+r.byte
}

fn receive_first(free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>)->(slot:usize)
    requires admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),
    ensures slot==old(free)@.last(),slot<capacity,slot as int/7==r.shard,
        final(free)@==old(free)@.drop_last(),final(free)@.no_duplicates(),
        *final(live)==*old(live)+1,*final(count)==*old(count)+1,
        roster(set.insert(slot),r.shard,capacity,final(free)@),!set.contains(slot),
        set.insert(slot).len()==*final(count),
        source(r.f.q,carries_byte(r.byte),0,r.last),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        safe(r.after_begin,false),!r.after_begin.owed,!r.retired.draining,
        r.finish.start.contains(r.initial.gate.end),
{
    let ghost f=r.f;
    let ghost j=r.last;
    let ghost b=r.byte;
    let ghost id=old(free)@.last();
    let (shard,byte)=routes::locate(*free.last().unwrap());
    let success=install_first(free,live,count,capacity,current,put,Ghost(set),Ghost(r.initial),
        Ghost(r.shard),Ghost(b));
    assert(success.is_ok());
    assert(shard==r.shard && byte==b);
    let mut draining=false;
    proof {
        live_dispatch(r,current);
        assert forall|k:u8| #[trigger] selected_byte(f,j,k) implies {
            let slot=r.shard as int*7+k;
            &&& slot<capacity && !free@.contains(slot as usize)
            &&& f.frames[j].pre[k as int].draining==draining
        } by {
            assert(k==b);
        }
    }
    let (slot,released)=recycle_worker(head,take,shard,capacity,&mut draining,free,Ghost(f),Ghost(j));
    proof {
        let k=choose|k:u8| #[trigger] selected_byte(f,j,k) && slot==r.shard as int*7+k
            && released==!f.frames[j].post[k as int].selected
            && !f.frames[j].post[k as int].draining && !f.frames[j].post[k as int].owed
            && !rows(f.q[j].next).contains(k);
        assert(k==b);
        assert(slot==id);
        assert(!released);
    }
    on_dequeue(count,released);
    assert(!set.contains(slot));
    slot
}

fn round_trip<T>(job:&mut Option<T>,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,value:bool,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>)->(out:(usize,T,bool))
    requires old(job).is_some(),admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
    ensures final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        out.0==old(free)@.last(),out.0<capacity,
        final(job).is_none(),out.1==old(job).unwrap(),out.2==allowed(value),
        source(r.f.q,carries_byte(r.byte),0,r.last),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        !r.retired.draining,r.finish.start.contains(r.initial.gate.end),
{
    let ghost id=old(free)@.last();
    let slot=receive_first(free,live,count,capacity,current,put,head,take,Ghost(set),Ghost(r));
    let (shard,_)=routes::locate(slot);
    let poll=observed_poll(value);
    let owned=take_job(job,false).unwrap();
    let debt=guard_finish(previous,slot,capacity,shard,live,free,count,Ghost(set.insert(id)),
        Ghost(r.after_begin),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    proof {
        assert(!debt);
        assert(free@ =~= old(free)@);
        assert(set.insert(id).remove(id) =~= set);
    }
    (if cfg!(round_slot_control) {slot^1usize} else {slot},owned,poll)
}
}
