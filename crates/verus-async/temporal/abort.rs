// Post-Pending remote cancellation. Track one retained join and a single
// worker byte while unrelated tasks can append or rotate indefinitely.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../proofs/remote.rs");
include!("../proofs/shared/receipt.rs");

verus! {
enum Abort {
    Captured, Owed, Published(nat), Claimed, Cleaning, Resolved, Taken,
}

spec fn rank(s:Abort)->nat {
    match s {
        Abort::Captured=>12, Abort::Owed=>11, Abort::Published(n)=>n+4,
        Abort::Claimed=>3, Abort::Cleaning=>2, Abort::Resolved=>1, Abort::Taken=>0,
    }
}
spec fn legal(s:Abort)->bool {
    match s { Abort::Published(n)=>n<7, _=>true }
}
spec fn posting()->ActionPred<Abort> {
    |s:Abort,t:Abort|match s {
        Abort::Captured=>t==Abort::Owed,
        Abort::Owed=>match t {Abort::Published(n)=>n<7,_=>false},
        _=>s==t,
    }
}
spec fn owner_service()->ActionPred<Abort> {
    |s:Abort,t:Abort|match s {
        Abort::Published(n)=>t==if n==0 {Abort::Claimed} else {Abort::Published((n-1) as nat)},
        Abort::Claimed=>t==Abort::Cleaning,
        Abort::Cleaning=>t==Abort::Resolved,
        _=>s==t,
    }
}
spec fn parent()->ActionPred<Abort> {
    |s:Abort,t:Abort|if s==Abort::Resolved {t==Abort::Taken} else {s==t}
}
spec fn next()->ActionPred<Abort> {
    |s:Abort,t:Abort|s==t || posting()(s,t) || owner_service()(s,t) || parent()(s,t)
}
spec fn bounded(n:nat)->StatePred<Abort> {
    |s:Abort|legal(s) && rank(s)<=n
}
spec fn driver(n:nat)->ActionPred<Abort> {
    if n>=11 {posting()} else if n>1 {owner_service()} else {parent()}
}
proof fn decrease(s:Abort,t:Abort,n:nat)
    requires n>0,bounded(n)(s),next()(s,t),
    ensures bounded(n)(t), driver(n)(s,t) ==> bounded((n-1) as nat)(t),
{}
proof fn abort_progress(model:TempPred<Abort>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(posting())),
        model.entails(weak_fairness(owner_service())),
        model.entails(weak_fairness(parent())),
    ensures model.entails(lift_state(bounded(12)).leads_to(lift_state(bounded(0)))),
        forall|s:Abort| #[trigger] bounded(12)(s)==legal(s),
        forall|s:Abort| #[trigger] bounded(0)(s)==(s==Abort::Taken),
{
    let p=|n:nat|lift_state(bounded(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=bounded(n);
        let b=bounded((n-1) as nat);
        let action=driver(n);
        assert forall|s:Abort| #[trigger] a(s) implies enabled(action)(s) by {
            let t=if n>=11 {
                match s {Abort::Captured=>Abort::Owed,Abort::Owed=>Abort::Published(0),_=>s}
            } else if n>1 {
                match s {
                    Abort::Published(i)=>if i==0 {Abort::Claimed} else {Abort::Published((i-1) as nat)},
                    Abort::Claimed=>Abort::Cleaning,
                    Abort::Cleaning=>Abort::Resolved,
                    _=>s,
                }
            } else {Abort::Taken};
            assert(action(s,t));
        }
        assert forall|s:Abort,t:Abort|a(s) && #[trigger] next()(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {decrease(s,t,n);}
        wf1(model,next(),action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(12).leads_to(p(0))));
}
}

mod packet {
    use super::{Abort,posting,owner_service,next};
    include!("../../ritsu/proofs/worker_history.rs");
    verus! {
    pub open spec fn position(q:[u8;8],byte:u8,i:nat)->bool {
        q[7]<=7 && i<q[7] && q[i as int]==byte &&
            forall|j:int|0<=j<q[7] && j!=i ==> #[trigger] q[j]!=byte
    }
    fn publish(fifo:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
               q:[u8;8],byte:u8,gate:&PAtomicU8,Tracked(perm):Tracked<&PermissionU8>)->(out:[u8;8])
        requires old(word).id()==fifo.id(),old(word).value()==packet(q),backlog(q,byte),
            perm.id()==gate.id(),perm.value()==QUEUED,
        ensures final(word).id()==fifo.id(),final(word).value()==packet(out),
            position(out,byte,q[7] as nat),
            posting()(Abort::Owed,Abort::Published(q[7] as nat)),
    {
        let new=replace_word(fifo,Tracked(word),q,true,byte);
        assert(new[q[7] as int]==contents(new)[q[7] as int]);
        assert forall|j:int|0<=j<q[7] implies #[trigger] new[j]!=byte by {
            assert(new[j]==contents(new)[j]);
            assert(q[j]==contents(q)[j]);
        }
        new
    }
    fn peer_append(fifo:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
                   q:[u8;8],byte:u8,peer:u8,Ghost(i):Ghost<nat>)->(out:[u8;8])
        requires old(word).id()==fifo.id(),old(word).value()==packet(q),
            position(q,byte,i),q[7]<7,peer!=byte,
        ensures final(word).id()==fifo.id(),final(word).value()==packet(out),
            position(out,byte,i),next()(Abort::Published(i),Abort::Published(i)),
    {
        let new=replace_word(fifo,Tracked(word),q,true,peer);
        assert(q[i as int]==contents(q)[i as int]);
        assert(new[i as int]==contents(new)[i as int]);
        assert forall|j:int|0<=j<new[7] && j!=i implies #[trigger] new[j]!=byte by {
            assert(new[j]==contents(new)[j]);
            if j<q[7] {assert(q[j]==contents(q)[j]);}
        }
        new
    }
    fn dequeue(fifo:&PAtomicU64,Tracked(word):Tracked<&mut PermissionU64>,
               q:[u8;8],gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,
               byte:u8,Ghost(i):Ghost<nat>)->(out:[u8;8])
        requires old(word).id()==fifo.id(),old(word).value()==packet(q),position(q,byte,i),
            old(perm).id()==gate.id(),old(perm).value()==QUEUED,
        ensures final(word).id()==fifo.id(),final(word).value()==packet(out),
            final(perm).id()==gate.id(),
            if q[0]==byte {
                final(perm).value()==IDLE && backlog(out,byte)
                    && owner_service()(Abort::Published(i),Abort::Claimed)
            } else {
                final(perm).value()==QUEUED && position(out,byte,(i-1) as nat)
                    && owner_service()(Abort::Published(i),Abort::Published((i-1) as nat))
            },
    {
        let new=replace_word(fifo,Tracked(word),q,false,0);
        proof {
            assert forall|j:int|0<=j<new[7] implies #[trigger] new[j]==q[j+1] by {
                assert(new[j]==contents(new)[j]);
                assert(contents(q)[j+1]==contents(new)[j]);
                assert(contents(q)[j+1]==q[j+1]);
            }
            assert forall|j:int|0<=j<new[7] && j+1!=i implies #[trigger] new[j]!=byte by {
                assert(q[j+1]!=byte);
            }
        }
        if q[0]==byte {
            assert(i==0);
            let old=gate.swap(Tracked(perm),IDLE);
            assert(old==QUEUED);
        } else {assert(new[i-1]==byte);}
        new
    }
    }
}
use vstd::atomic::{PAtomicU8,PermissionU8};
use vstd::simple_pptr::{PPtr,PointsTo};
verus! {
fn capture(worker:&mut Option<Option<u8>>,gate:&PAtomicU8,Tracked(perm):Tracked<&mut PermissionU8>,
           byte:u8)->(out:bool)
    requires *old(worker)==Some(Some(byte)),old(perm).id()==gate.id(),old(perm).value()<2,
    ensures final(worker).is_none(),final(perm).id()==gate.id(),final(perm).value()==1,
        out==(old(perm).value()==0),
        out ==> posting()(Abort::Captured,if final(perm).value()==1 {Abort::Owed} else {Abort::Captured}),
        !out ==> final(perm).value()==old(perm).value(),
{
    let selected=disarm(worker).unwrap();
    assert(selected==byte);
    packet::notify(gate,Tracked(perm))
}
fn skip_poll(worker:&mut Option<Option<u8>>,byte:u8)->(run:bool)
    requires old(worker).is_none(),
    ensures final(worker).is_none(),!run,owner_service()(Abort::Claimed,
        if run {Abort::Claimed} else {Abort::Cleaning}),
{
    let (run,retired)=arm(worker,byte);
    assert(retired==Some(byte));
    run
}
fn release<W>(worker:&mut Option<Option<u8>>,slot:&mut Slot<Option<u64>,W>,
        marker:PPtr<u64>,Tracked(right):Tracked<PointsTo<u64>>,mask:&PAtomicU8,
        Tracked(lease):Tracked<&mut PermissionU8>,index:u8)->(out:(u64,Option<W>))
    requires old(worker).is_none(),matches!(*old(slot),Slot::Waiting(_)),
        right.pptr()==marker,right.is_init(),index<7,
        old(lease).id()==mask.id(),old(lease).value()&(1u8<<index)==0,
    ensures final(worker).is_none(),*final(slot)==Slot::<Option<u64>,W>::Finished(None),
        final(lease).id()==mask.id(),final(lease).value()==old(lease).value() | (1u8<<index),
        out.0==right.value(),*old(slot)==Slot::<Option<u64>,W>::Waiting(out.1),
        owner_service()(Abort::Cleaning,
            if *final(slot)==Slot::<Option<u64>,W>::Finished(None)
                && final(lease).value()!=old(lease).value() {Abort::Resolved} else {Abort::Cleaning}),
{
    let id=marker.into_inner(Tracked(right));
    let previous=mask.fetch_or(Tracked(lease),1u8<<index);
    assert(previous!=(previous | (1u8<<index))) by(bit_vector)
        requires index<7u8,previous & (1u8<<index)==0u8;
    let _=disarm(worker);
    let result=finish(slot,None).unwrap();
    (id,result)
}
fn consume<W>(slot:&mut Slot<Option<u64>,W>,receipt:&mut Option<u64>)->(out:u64)
    requires *old(slot)==Slot::<Option<u64>,W>::Finished(None),old(receipt).is_some(),
    ensures *final(slot)==Slot::<Option<u64>,W>::Taken,final(receipt).is_none(),
        *old(receipt)==Some(out),parent()(Abort::Resolved,
            if final(receipt).is_none() && *final(slot)==Slot::<Option<u64>,W>::Taken {
                Abort::Taken
            } else {Abort::Resolved}),
{
    let (value,_)=observe(slot,None);
    release_receipt(receipt,&value).unwrap()
}
}
