// Relate cursor traversal, losing refresh and winning pop to one
// well-founded service measure. A failed attempt remains at distance
// zero while retrying, even if the owner saved the following cursor.
include!("worker_probe.rs");
mod tour {
    use super::probe::{Search,valid,rank,attempt,decreases_on_attempt};
    use vstd::prelude::*;
    include!("../../verus-async/proofs/shared/probe_tour.rs");
}
use tour::Tour;
verus! {
spec fn placed(s:Search,cursor:usize,slot:usize,words:usize)->Tour {
    Tour{search:s,distance:routes::distance(cursor as int,slot as int/7,words as int) as nat,words:words as nat}
}

fn visit_other(cursor:usize,count:usize,words:usize,budget:usize,slot:usize,
        free:usize,capacity:usize,regions:&Vec<usize>,Ghost(used):Ghost<Set<usize>>,Ghost(s):Ghost<Search>)
        ->(out:(usize,usize))
    requires cursor<count<=words,0<budget<=count,count<=regions@.len()*8,
        free<=capacity,routes::covers(used,count),used.contains(slot),
        routes::occupied_regions(used,regions@),cursor!=slot as int/7,
        probe::valid(s),!s.selected,
    ensures out.0<count,out.1<budget,({
        let old=placed(s,cursor,slot,words);
        let new=placed(s,out.0,slot,words);
        &&& tour::visit()(old,new)
        &&& tour::turns(new)<tour::turns(old)<=13*words
    }),
{
    let next=routes::foreign_visit(cursor,count,words,budget,slot,free,capacity,regions,Ghost(used));
    proof {
        let old=placed(s,cursor,slot,words);
        let new=placed(s,next.0,slot,words);
        tour::advance_tour(old,new);
        tour::route_bound(old);
    }
    next
}

spec fn on_word(w:u64,id:u8,words:usize)->Tour {
    Tour{search:searching(w,id),distance:0,words:words as nat}
}

fn visit_retry(mut word:u64,actual:u64,words:usize,Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,
        Ghost(i):Ghost<int>,Ghost(b):Ghost<int>,Ghost(j):Ghost<int>,Ghost(r):Ghost<ScanLoad>,
        Ghost(a):Ghost<retry::Attempt<u64>>)->(out:u64)
    requires words>0,raced_probe(f,id,i,b,j,r,a),word==r.word,actual==a.actual,
    ensures out==actual,tour::visit()(on_word(word,id,words),on_word(out,id,words)),
        tour::turns(on_word(out,id,words))<tour::turns(on_word(word,id,words))<=13*words,
        loaded(f,b,ScanLoad{start:a.start,end:a.end,index:j,word:out,
            ts:a.op.load_timestamp,msg:a.op.load_message_view}),
{
    word=refresh_probe(word,actual,Ghost(f),Ghost(id),Ghost(i),Ghost(b),Ghost(j),Ghost(r),Ghost(a));
    proof {
        let old=on_word(r.word,id,words);
        let next=on_word(word,id,words);
        tour::advance_tour(old,next);
        tour::route_bound(old);
    }
    word
}

fn visit_receipt(slot:usize,count:usize,words:usize,word:u64,cas:Result<u64,u64>,
        Ghost(f):Ghost<Flow>,Ghost(id):Ghost<u8>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
        ->(out:(u8,usize))
    requires physical(f,j),pending_byte(f,id,i,j-1),f.ops[j] is Pop,
        slot as int/7<count<=words,slot as int%7==id,word==f.q[j].previous,cas==Ok(word),
    ensures out.1<count,selected_byte(f,j,out.0),id!=out.0 ==> pending_byte(f,id,i,j),
        ({
            let old=on_word(word,id,words);
            let next=placed(selected_or_waiting(f,id,j),out.1,slot,words);
            &&& tour::visit()(old,next)
            &&& tour::turns(next)<tour::turns(old)<=13*words
            &&& (tour::turns(next)==0)==(out.0==id)
        }),
{
    let cursor=routes::advance(routes::locate(slot).0,count);
    let byte=finish_probe(word,cas,Ghost(f),Ghost(id),Ghost(i),Ghost(j));
    proof {
        let old=on_word(word,id,words);
        let next=placed(selected_or_waiting(f,id,j),cursor,slot,words);
        assert(next.distance<words);
        tour::route_bound(old);
        tour::route_bound(next);
        tour::advance_tour(old,next);
    }
    (byte,cursor)
}
}

verus! {
// The target word may have grown while the cursor visited other
// shards. The first synchronized load never restores spent rank.
proof fn visit_load(f:Flow,id:u8,i:int,b:int,r:ScanLoad,words:usize)
    requires words>0,producers(f,id,i,b,r.index),loaded(f,b,r),
    ensures ({
        let previous=on_word(f.q[b].next,id,words);
        let current=on_word(r.word,id,words);
        &&& tour::routed(current)
        &&& previous==current || tour::visit()(previous,current)
        &&& tour::turns(current)<=tour::turns(previous)<=13*words
    }),
{
    next_probe(f,id,i,b,r);
    let previous=on_word(f.q[b].next,id,words);
    let current=on_word(r.word,id,words);
    tour::route_bound(previous);
    if previous!=current {tour::advance_tour(previous,current);}
}
}
