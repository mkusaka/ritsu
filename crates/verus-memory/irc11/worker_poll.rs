// PollGuard runs the same owner cleanup after Ready, abort suppression or
// unwind. A successful earlier claim may still owe the packed publication.
include!("worker_region.rs");
macro_rules! finish {
    ($admit:item fn finish_slot($id:ident:usize,$wait:ident:bool,
          $n:ident:&mut usize,$v:ident:&mut Vec<usize>) $finish:block $stale:item) => {
        verus! {
            fn finish_slot($id:usize,$wait:bool,$n:&mut usize,$v:&mut Vec<usize>)
                requires *old($n)>0,
                ensures *final($n)+1==*old($n),
                    final($v)@==if $wait {old($v)@} else {old($v)@.push($id)},
            $finish
        }
    };
}
owner_steps!(finish);
macro_rules! check_debt {
    ($idle:item $queued:item $retired:item $wake:item
     fn quarantine($v:ident:u8)->bool $body:block) => {
        verus! {
            fn quarantine($v:u8)->(out:bool)
                ensures out==debt($v),
            $body
        }
    };
}
gate_steps!(check_debt);

verus! {
fn retirement(previous:u8,Ghost(s):Ghost<Seat>,Ghost(t):Ghost<Seat>,
        Ghost(c):Ghost<Rmw<u8>>,Ghost(resident):Ghost<bool>)->(out:bool)
    requires safe(s,resident),between(s,t,Event::Retire(c)),previous==c.previous,
    ensures out==t.draining,out==(s.owed || resident),t.generation==s.generation,
        t.gate==RETIRED,safe(t,resident),
{
    proof {interleaved(s,t,Event::Retire(c),resident);}
    quarantine(if cfg!(ignore_swap_control) {IDLE} else {previous})
}

fn guard_finish(previous:u8,id:usize,capacity:usize,shard:usize,
        live:&mut usize,free:&mut Vec<usize>,count:&mut usize,Ghost(set):Ghost<Set<usize>>,
        Ghost(s):Ghost<Seat>,Ghost(t):Ghost<Seat>,Ghost(c):Ghost<Rmw<u8>>,
        Ghost(resident):Ghost<bool>)->(out:bool)
    requires safe(s,resident),between(s,t,Event::Retire(c)),previous==c.previous,
        *old(live)>0,old(free)@.no_duplicates(),roster(set,shard,capacity,old(free)@),
        set.contains(id),set.len()==*old(count),
    ensures *final(live)+1==*old(live),final(free)@.no_duplicates(),
        out==t.draining,out==(s.owed || resident),
        final(free)@.contains(id)==!out,
        final(free)@==if out {old(free)@} else {old(free)@.push(id)},
        ({
            let after=if out {set} else {set.remove(id)};
            &&& after.len()==*final(count) && roster(after,shard,capacity,final(free)@)
            &&& after.contains(id)==out
        }),
{
    let waiting=retirement(previous,Ghost(s),Ghost(t),Ghost(c),Ghost(resident));
    finish_slot(id,waiting,live,free);
    proof {
        if !waiting {
            returned(set,shard,capacity,old(free)@,id);
            let n=old(free)@.len();
            assert(free@[n as int]==id);
            assert forall|a:int,b:int|0<=a<b<free@.len() implies free@[a]!=free@[b] by {
                if b==n {assert(old(free)@.contains(free@[a]));}
            }
        }
    }
    if !waiting {release_region(count);}
    waiting
}
}
