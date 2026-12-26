// An escaped Arc may notify the old gate after a seat is reused.
// Equal packed bytes name different physical gates in this interval.
include!("worker_withdraw.rs");

verus! {
struct Tail {
    g:Seq<Rmw<u8>>,
    last:int,
    new_gate:Rmw<u8>,
}
spec fn escaped(t:Tail,retire:Rmw<u8>)->bool {
    let g=t.g;
    &&& chain(g,0,t.last) && 0<t.last && g[0]==retire
    &&& retire.next==RETIRED && retire.order==retire_order()
    &&& forall|k:int|0<k<=t.last ==> signal(#[trigger] g[k])
    &&& valid(t.new_gate) && signal(t.new_gate) && t.new_gate.previous==IDLE
    &&& t.new_gate.before.loc()!=retire.before.loc()
}

proof fn old_allocation(t:Tail,j:int)
    requires chain(t.g,0,j),
    ensures t.g[j].before.loc()==t.g[0].before.loc(),
        t.g[j].after.loc()==t.g[0].before.loc(),
    decreases j,
{
    reveal(linked);
    if j>0 {old_allocation(t,j-1);}
}

fn signal_both(stale:u8,new:u8,byte:u8,Ghost(t):Ghost<Tail>,Ghost(retire):Ghost<Rmw<u8>>)
        ->(out:(Option<u8>,Option<u8>))
    requires escaped(t,retire),stale==t.g[t.last].previous,new==t.new_gate.previous,
    ensures out==(None,Some(byte)),t.g[t.last].end.contains(retire.start),
        t.g[t.last].after.loc()!=t.new_gate.after.loc(),
{
    proof {
        no_revival(t.g,0,t.last);
        old_allocation(t,t.last);
    }
    let first=if post_worker(new) {Some(byte)} else {None};
    let prior=if cfg!(alias_gate_control) {new} else {stale};
    let late=if post_worker(prior) {Some(byte)} else {None};
    (late,first)
}

// At a successful stale drain the old job is gone, and reserve_slot
// can immediately choose the same numeric seat for a new generation.
fn reinstall<J>(job:&mut Option<J>,next:J,id:usize,capacity:usize,shard:usize,
        previous:u8,head:u64,take:Result<u64,u64>,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,
        stale:u8,new:u8,Ghost(set):Ghost<Set<usize>>,Ghost(l):Ghost<Late>,Ghost(t):Ghost<Tail>)
        ->(out:(J,Option<u8>,Option<u8>))
    requires delayed(l),id==shard as int*7+l.id,previous==l.close.previous,
        head==l.f.q[l.take].previous,take==Ok(head),old(job).is_some(),
        roster(set,shard,capacity,old(free)@),set.contains(id),set.len()==*old(count),
        *old(live)>0,*old(live)+old(free)@.len()<=capacity,old(free)@.no_duplicates(),
        escaped(t,l.close),stale==t.g[t.last].previous,new==t.new_gate.previous,
    ensures out==(old(job).unwrap(),None,Some(l.id)),*final(job)==Some(next),
        *final(live)==*old(live),*final(count)==*old(count),final(free)@==old(free)@,
        source(l.f.q,carries_byte(l.id),l.put,l.take),
        t.g[t.last].end.contains(l.close.start),t.g[t.last].after.loc()!=t.new_gate.after.loc(),
        between(l.f.frames[l.take].post[l.id as int],initial(l.seat.generation+1),Event::Reuse),
{
    let prior=late_round(job,id,capacity,shard,previous,head,take,free,live,count,Ghost(set),Ghost(l));
    proof {
        exact_late(l);
        assert(id<capacity);
        assert(id as int/7==shard);
        assert(set.remove(id).insert(id) =~= set);
        let f=l.f;
        let j=l.take;
        assert(frame(f,j));
        let x=f.frames[j];
        let gap=x.gaps[l.id as int];
        assert(cut(x.pre[l.id as int],x.post[l.id as int],l.id,f.ops[j]));
        still_draining(l,j);
    }
    let (slot,_,byte)=reserve_slot(free,live,count,capacity,Ghost(set.remove(id)),Ghost(shard)).unwrap();
    assert(slot==id && byte==l.id);
    assert(free@ =~= old(free)@);
    *job=Some(next);
    let (old_wake,new_wake)=signal_both(stale,new,byte,Ghost(t),Ghost(l.close));
    (prior,old_wake,new_wake)
}
}
