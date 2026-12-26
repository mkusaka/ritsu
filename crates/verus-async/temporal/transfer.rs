// Zero represents a returned result. A suspended call has rank one
// plus its remaining byte budget. Repeated interrupts can stutter.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/copy.rs");

verus! {
spec fn service()->ActionPred<nat>{
    |n:nat,m:nat| m<n || (n==0 && m==0)
}
spec fn step()->ActionPred<nat>{ |n:nat,m:nat| m<=n }
spec fn bounded(n:nat)->StatePred<nat>{ |m:nat| m<=n }

proof fn eventually_returns(model:TempPred<nat>,budget:nat)
    requires model.entails(always(lift_action(step()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(bounded(budget+1)).leads_to(lift_state(bounded(0)))),
{
    let p=|n:nat| lift_state(bounded(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=bounded(n);
        let b=bounded((n-1) as nat);
        assert forall|s:nat| #[trigger] a(s) implies enabled(service())(s) by {
            assert(service()(s,0));
        }
        wf1(model,step(),service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(budget+1).leads_to(p(0))));
}

fn exact_step(pos:&mut usize,end:usize,count:usize)->(ok:bool)
    requires *old(pos)<end,
    ensures service()((end-*old(pos)+1) as nat,
        if !ok || *final(pos)==end {0nat} else {(end-*final(pos)+1) as nat}),
        !ok ==> *final(pos)==*old(pos),
{
    commit_count(pos,end,count)
}

fn record_step(input:&[u8],delimiter:u8,dst:&mut Vec<u8>,limit:usize,
    begin:usize,end:usize)->(out:(usize,bool))
    requires begin<end,old(dst).len()<limit,
        input.len()==if end-begin<limit-old(dst).len(){end-begin}else{limit-old(dst).len()},
    ensures service()((limit-old(dst).len()+1) as nat,
        if out.1 {0nat} else {(limit-final(dst).len()+1) as nat}),
        begin<out.0<=end,final(dst).len()<=limit,
{
    transfer_chunk(input,delimiter,dst,limit,begin,end)
}
}

verus! {
// Fixed finite input bound. Count one unit for every byte still to
// read and one for every byte still to confirm, plus the EOF probe.
spec fn copy_rank(left:nat,buffered:nat)->nat {2*left+buffered+1}

fn copy_read(buf:&[u8],total:u64,n:usize,Ghost(done):Ghost<Seq<u8>>,Ghost(left):Ghost<nat>)
    ->(out:Option<usize>)
    requires total==done.len(), n<=left,
    ensures service()(copy_rank(left,0),
        if out.is_none() || n==0 {0nat} else {copy_rank((left-n) as nat,n as nat)}),
        out.is_some() ==> exact(done+buf@.take(n as int),done,buf@,0,n,total),
{
    fill(total,buf,n,Ghost(done))
}

fn copy_write(buf:&[u8],pos:&mut usize,end:usize,total:&mut u64,n:usize,
    Ghost(src):Ghost<Seq<u8>>,Ghost(done):Ghost<Seq<u8>>,Ghost(left):Ghost<nat>)->(ok:bool)
    requires exact(src,done,buf@,*old(pos),end,*old(total)),*old(pos)<end,
    ensures service()(copy_rank(left,(end-*old(pos)) as nat),
        if ok {copy_rank(left,(end-*final(pos)) as nat)} else {0nat}),
        !ok ==> *final(pos)==*old(pos) && *final(total)==*old(total),
        ok ==> exact(src,done+buf@.subrange(*old(pos) as int,*final(pos) as int),buf@,*final(pos),end,*final(total)),
{
    drain(buf,pos,end,total,n,Ghost(src),Ghost(done))
}

proof fn resume_copy(model:TempPred<nat>,unread:nat,buffered:nat)
    requires model.entails(always(lift_action(step()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(bounded(copy_rank(unread,buffered))).leads_to(lift_state(bounded(0)))),
{
    eventually_returns(model,2*unread+buffered);
}
}
