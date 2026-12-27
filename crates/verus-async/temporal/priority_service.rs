// Follow one accepted message, including a final insert at u64::MAX.
// A live ticket prevents the empty-queue reset of the serial number.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress {include!("role_progress.rs");}
include!("../../ritsu/proofs/priority.rs");

verus! {
enum Driver { Receiver }
enum Receipt { Pending,Received,Detached }
enum Change { Append,Extract,Purge,Idle }
struct Ticket<T> {
    id:u128, payload:(u8,T), queue:Map<u128,(u8,T)>, bound:nat,
    receipt:Receipt,last:Change,
}

spec fn active<T>(s:Ticket<T>)->bool { s.receipt==Receipt::Pending }
spec fn coherent<T>(s:Ticket<T>)->bool {
    &&& s.bound<=18446744073709551616
    &&& history(s.queue,s.bound as int)
    &&& active(s) ==> s.queue.contains_key(s.id) && s.queue[s.id]==s.payload
}

spec fn step<T>()->ActionPred<Ticket<T>>{
    |s:Ticket<T>,t:Ticket<T>|{
        &&& coherent(s) && coherent(t) && s.id==t.id && s.payload==t.payload
        &&& if !active(s) {s.receipt==t.receipt} else {
            match t.last {
                Change::Append=>{
                    &&& active(t) && t.queue.dom().len()==s.queue.dom().len()+1
                    &&& t.bound==s.bound+1 || (cfg!(reset_nonempty_control) && t.bound==s.bound)
                },
                Change::Extract=>{
                    &&& t.receipt!=Receipt::Detached
                    &&& t.queue.dom().len()+1==s.queue.dom().len()
                    &&& if active(t) {t.bound==s.bound} else {!t.queue.contains_key(s.id)}
                },
                Change::Purge=>t.receipt==Receipt::Detached && t.queue.is_empty(),
                Change::Idle=>t.queue==s.queue && t.bound==s.bound && active(t),
            }
        }
    }
}

fn admitted<T>(q:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,p:u8,v:T)
    ->(out:(bool,Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),history(old(q)@,*old(next) as int),
    ensures btree_map_wf(final(q)),out.0==(*old(next)==u64::MAX),
        coherent(out.1@),active(out.1@),out.1@.queue==final(q)@,
        out.1@.payload==(p,v),out.1@.id==key(p,*old(next)),
        out.1@.bound==*old(next)+1,!out.0 ==> *final(next)==out.1@.bound,
{
    let ghost payload=(p,v);
    let ghost id=key(p,*old(next)) as u128;
    let sealed=enqueue(q,next,p,v);
    let ghost ticket=Ticket{id,payload,queue:q@,bound:(*old(next) as nat)+1,
        receipt:Receipt::Pending,last:Change::Append};
    (sealed,Ghost(ticket))
}

fn append<T>(q:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,p:u8,v:T,Ghost(s):Ghost<Ticket<T>>)
    ->(out:(bool,Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,s.bound==*old(next),
    ensures btree_map_wf(final(q)),out.0==(*old(next)==u64::MAX),step()(s,out.1@),
        out.1@.queue==final(q)@,!out.0 ==> *final(next)==out.1@.bound,
        final(q)@==old(q)@.insert(key(p,*old(next)) as u128,(p,v)),
{
    let ghost k=key(p,*old(next)) as u128;
    let sealed=enqueue(q,next,p,v);
    assert(!s.queue.contains_key(k));
    assert(q@.dom() =~= s.queue.dom().insert(k));
    assert(q@.dom().len()==s.queue.dom().len()+1);
    let ghost t=Ticket{queue:q@,bound:s.bound+1,last:Change::Append,..s};
    (sealed,Ghost(t))
}

// The serial reset is outside receive(), in the Rust caller after the
// map becomes empty. The history uses zero then and only then.
fn extract_one<T>(q:&mut BTreeMap<u128,(u8,T)>,Ghost(s):Ghost<Ticket<T>>)
    ->(out:((u128,(u8,T)),Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,
    ensures btree_map_wf(final(q)),step()(s,out.1@),out.1@.queue==final(q)@,
        s.queue.contains_key(out.0.0),out.0.1==s.queue[out.0.0],
        final(q)@==s.queue.remove(out.0.0),
        out.1@.bound==(if final(q)@.is_empty() {0nat} else {s.bound}),
        (out.1@.receipt==Receipt::Received) <==> (out.0.0==s.id),
        out.0.0==s.id ==> out.0.1==s.payload,
{
    let entry=receive(q,Ghost(s.bound as int));
    assert(s.queue.contains_key(s.id));
    assert(entry.is_some());
    let (k,pair)=entry.unwrap();
    assert(q@.dom() =~= s.queue.dom().remove(k));
    assert(q@.dom().len()+1==s.queue.dom().len());
    let ghost bound=if q@.is_empty() {0nat} else {s.bound};
    let ghost receipt=if k==s.id {Receipt::Received} else {Receipt::Pending};
    let ghost t=Ticket{queue:q@,bound,receipt,last:Change::Extract,..s};
    proof {
        if k!=s.id {assert(q@.contains_key(s.id));}
        if q@.is_empty() {assert(history(q@,0));}
        assert(coherent(t));
    }
    ((k,pair),Ghost(t))
}

fn purge<T>(q:&mut BTreeMap<u128,(u8,T)>,Ghost(s):Ghost<Ticket<T>>)
    ->(out:(BTreeMap<u128,(u8,T)>,Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,
    ensures btree_map_wf(final(q)),btree_map_wf(&out.0),step()(s,out.1@),
        final(q)@.is_empty(),out.0@==s.queue,out.0@[s.id]==s.payload,
        out.1@.queue==final(q)@,out.1@.receipt==Receipt::Detached,
{
    let batch=detach(q);
    let ghost t=Ticket{queue:q@,receipt:Receipt::Detached,last:Change::Purge,..s};
    (batch,Ghost(t))
}
}

verus! {
spec fn rank<T>(s:Ticket<T>)->nat {
    if active(s) {(s.queue.dom().len()+18446744073709551616-s.bound) as nat}
    else {0nat}
}

proof fn descent<T>(s:Ticket<T>,t:Ticket<T>)
    requires step()(s,t),
    ensures rank(t)<=rank(s),
        (t.last==Change::Extract || t.last==Change::Purge) && active(s) ==> rank(t)<rank(s),
        active(s)==(rank(s)>0),active(t)==(rank(t)>0),
{
    if active(s) {assert(s.queue.dom().len()>0);}
    if active(t) {assert(t.queue.dom().len()>0);}
    assert(rank(t)<=rank(s));
}

spec fn service<T>(draining:bool)->ActionPred<Ticket<T>> {
    |s:Ticket<T>,t:Ticket<T>|t.last==Change::Extract || (!draining && t.last==Change::Purge)
}
spec fn admitted_step<T>(draining:bool)->ActionPred<Ticket<T>> {
    |s:Ticket<T>,t:Ticket<T>| step()(s,t)
        && (draining ==> s.receipt!=Receipt::Detached && (!active(s) || t.last!=Change::Purge))
}
spec fn duties<T>(draining:bool)->progress::Duties<Ticket<T>,Driver>{
    progress::Duties{next:admitted_step(draining),service:service(draining),
        role:|s:Ticket<T>|Driver::Receiver,rank:|s:Ticket<T>|rank(s)}
}
spec fn settled<T>(draining:bool)->StatePred<Ticket<T>>{
    |s:Ticket<T>|s.receipt==Receipt::Received || (!draining && s.receipt==Receipt::Detached)
}

proof fn service_of_accepted<T>(model:TempPred<Ticket<T>>,draining:bool)
    requires model.entails(always(lift_action(admitted_step(draining)))),
        model.entails(weak_fairness(service(draining))),
    ensures model.entails(lift_state(|s:Ticket<T>|active(s)).leads_to(
        always(lift_state(settled(draining))))),
{
    let d=duties::<T>(draining);
    let next=admitted_step::<T>(draining);
    let work=service::<T>(draining);
    let waiting=|s:Ticket<T>|active(s);
    let finish=settled::<T>(draining);
    assert forall|s:Ticket<T>| #[trigger] enabled(work)(s) by {
        assert(work(s,Ticket{last:Change::Extract,..s}));
    }
    assert forall|s:Ticket<T>,t:Ticket<T>| #[trigger] next(s,t) implies {
        &&& rank(t)<=rank(s)
        &&& work(s,t) && rank(s)>0 ==> rank(t)<rank(s)
        &&& finish(s)==(rank(s)==0) && finish(t)==(rank(t)==0)
    } by {descent(s,t);}
    assert(d.valid());
    assert forall|r:Driver| #[trigger] model.entails(weak_fairness(d.duty(r))) by {
        assert(r==Driver::Receiver);
        assert(d.duty(r) =~= work);
    }
    d.settle(model,waiting,finish);
}
}
