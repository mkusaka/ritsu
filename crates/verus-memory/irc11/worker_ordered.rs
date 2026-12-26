// Project each commit between a late publication and the matching
// stale receipt. Decode actual winning CAS replies in commit order.
include!("worker_generation.rs");
verus! {
struct OwnerReply {
    word:u64,
    cas:Result<u64,u64>,
    draining:bool,
}
spec fn replayable(f:Flow,k:int,shard:usize,entry:Option<OwnerReply>)->bool {
    match f.ops[k] {
        Change::Pop(id)=>entry.is_some() && entry.unwrap().word==f.q[k].previous
            && entry.unwrap().cas==Ok(f.q[k].previous)
            && entry.unwrap().draining==f.frames[k].pre[id as int].draining
            && shard as int*7+id<=usize::MAX,
        _=>entry.is_none(),
    }
}

spec fn moves(f:Flow,shard:usize,first:int,bound:int)->Seq<Activity>
    decreases bound-first,
{
    if bound<=first {Seq::empty()} else {
        let prev=moves(f,shard,first,bound-1);
        match stale_stamp(f,bound-1) {
            Some((id,_))=>prev.push(Activity::Drain((shard as int*7+id) as usize)),
            None=>prev,
        }
    }
}

fn decode_move(foreign:&mut Vec<Activity>,entry:&Option<OwnerReply>,shard:usize,
        Ghost(l):Ghost<Late>,Ghost(k):Ghost<int>)
    requires delayed(l),l.put<k<l.take,replayable(l.f,k,shard,*entry),
        old(foreign)@==moves(l.f,shard,l.put+1,k),
        forall|i:int|0<=i<old(foreign)@.len() ==> recorded(#[trigger] old(foreign)@[i],shard as int,l),
    ensures final(foreign)@==moves(l.f,shard,l.put+1,k+1),
        forall|i:int|0<=i<final(foreign)@.len() ==> recorded(#[trigger] final(foreign)@[i],shard as int,l),
{
    let ghost f=l.f;
    proof {reveal(linked);}
    if let Some(reply)=entry {
        let id=take_owner(reply.word,reply.cas,Ghost(f),Ghost(k)).unwrap();
        assert(f.ops[k]==Change::Pop(id));
        if reply.draining && !cfg!(omit_drain_control) {
            let slot=routes::restore(shard,id);
            let next=Activity::Drain(slot);
            proof {
                assert(released_at(l,slot as int%7,k));
                assert(recorded(next,shard as int,l));
            }
            foreign.push(next);
            proof {
                assert forall|i:int|0<=i<foreign@.len() implies recorded(#[trigger] foreign@[i],shard as int,l) by {
                    if i<old(foreign)@.len() {assert(old(foreign)@[i]==foreign@[i]);}
                }
            }
        }
    } else {
        proof {
            match f.ops[k] {Change::Pop(_)=>{assert(false);}, _=>{},}
        }
    }
}

fn ordered_moves(shard:usize,entries:&Vec<Option<OwnerReply>>,Ghost(l):Ghost<Late>)
        ->(out:Vec<Activity>)
    requires delayed(l),entries@.len()==l.take-l.put-1,
        forall|i:int|0<=i<entries@.len() ==> replayable(l.f,l.put+1+i,shard,#[trigger] entries@[i]),
    ensures out@==moves(l.f,shard,l.put+1,l.take),
        forall|i:int|0<=i<out@.len() ==> witnessed(#[trigger] out@[i],shard as int,l),
        forall|i:int,j:int|0<=i<j<=l.take && #[trigger] stamps(l.f,l.take)[i].is_some()
            ==> stamps(l.f,l.take)[i]!=#[trigger] stamps(l.f,l.take)[j],
{
    let mut i=0usize;
    let mut out=Vec::new();
    while i<entries.len()
        invariant delayed(l),entries@.len()==l.take-l.put-1,i<=entries.len(),
            forall|p:int|0<=p<entries@.len() ==> replayable(l.f,l.put+1+p,shard,#[trigger] entries@[p]),
            out@==moves(l.f,shard,l.put+1,l.put+1+i),
            forall|p:int|0<=p<out@.len() ==> recorded(#[trigger] out@[p],shard as int,l),
        decreases entries.len()-i,
    {
        decode_move(&mut out,&entries[i],shard,Ghost(l),Ghost(l.put+1+i));
        i+=1;
    }
    proof {distinct_receipts(l.f,l.take);}
    out
}
}
