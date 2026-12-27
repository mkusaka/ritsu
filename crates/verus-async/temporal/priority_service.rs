// Follow one accepted message, including a final insert at u64::MAX.
// A live ticket prevents the empty-queue reset of the serial number.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress {include!("role_progress.rs");}
include!("../../ritsu/proofs/priority_disposal.rs");

verus! {
enum Driver { Receiver }
enum Receipt { Pending,Received,Detached }
enum Change { Append(u8,u128),Extract(u128),Purge,Idle }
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

// Only the prefix through this key can be returned first. Its size is
// an exact receive count when no later, strictly higher priority arrives.
spec fn prefix<T>(s:Ticket<T>)->Set<u128>{
    s.queue.dom().filter(|k:u128| k<=s.id)
}

spec fn step<T>()->ActionPred<Ticket<T>>{
    |s:Ticket<T>,t:Ticket<T>|{
        &&& coherent(s) && coherent(t) && s.id==t.id && s.payload==t.payload
        &&& if !active(s) {s.receipt==t.receipt} else {
            match t.last {
                Change::Append(p,k)=>{
                    &&& !s.queue.contains_key(k) && s.bound<=u64::MAX
                    &&& t.queue.contains_key(k) && t.queue[k].0==p
                    &&& t.queue==s.queue.insert(k,t.queue[k])
                    &&& active(t) && t.queue.dom().len()==s.queue.dom().len()+1
                    &&& prefix(t).len()==prefix(s).len()+(if p>s.payload.0 {1int} else {0int})
                    &&& (t.bound==s.bound+1 && k==key(p,s.bound as u64))
                        || (cfg!(reset_nonempty_control) && t.bound==s.bound)
                },
                Change::Extract(k)=>{
                    &&& s.queue.contains_key(k) && t.queue==s.queue.remove(k)
                    &&& forall|j:u128| #[trigger] t.queue.contains_key(j) ==> k<j
                    &&& t.receipt==(if k==s.id {Receipt::Received} else {Receipt::Pending})
                    &&& t.bound==(if t.queue.is_empty() {0nat} else {s.bound})
                    &&& t.queue.dom().len()+1==s.queue.dom().len()
                    &&& prefix(t).len()+1==prefix(s).len()
                    &&& if active(t) {t.bound==s.bound} else {!t.queue.contains_key(s.id)}
                },
                Change::Purge=>t.receipt==Receipt::Detached && t.queue.is_empty() && t.bound==s.bound,
                Change::Idle=>t.queue==s.queue && t.bound==s.bound && active(t),
            }
        }
    }
}

fn admitted<T>(q:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,closed:&mut bool,p:u8,v:T)
    ->(out:(bool,Ghost<Ticket<T>>))
    requires !*old(closed),btree_map_wf(old(q)),history(old(q)@,*old(next) as int),
    ensures btree_map_wf(final(q)),*final(closed)==out.0,out.0==(*old(next)==u64::MAX),
        coherent(out.1@),active(out.1@),out.1@.queue==final(q)@,
        final(q)@==old(q)@.insert(key(p,*old(next)) as u128,(p,v)),
        out.0 ==> *final(next)==*old(next),
        out.1@.payload==(p,v),out.1@.id==key(p,*old(next)),
        out.1@.bound==*old(next)+1,!out.0 ==> *final(next)==out.1@.bound,
{
    let ghost payload=(p,v);
    let ghost id=key(p,*old(next)) as u128;
    let sealed=enqueue(q,next,closed,p,v);
    let ghost ticket=Ticket{id,payload,queue:q@,bound:(*old(next) as nat)+1,
        receipt:Receipt::Pending,last:Change::Append(p,id)};
    (sealed,Ghost(ticket))
}

fn append<T>(q:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,closed:&mut bool,p:u8,v:T,Ghost(s):Ghost<Ticket<T>>)
    ->(out:(bool,Ghost<Ticket<T>>))
    requires !*old(closed),btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,s.bound==*old(next),
    ensures btree_map_wf(final(q)),*final(closed)==out.0,out.0==(*old(next)==u64::MAX),step()(s,out.1@),
        out.1@.queue==final(q)@,!out.0 ==> *final(next)==out.1@.bound,
        out.0 ==> *final(next)==*old(next),
        out.1@.last==Change::Append(p,key(p,*old(next)) as u128),
        active(out.1@),out.1@.bound==s.bound+1,
        final(q)@==old(q)@.insert(key(p,*old(next)) as u128,(p,v)),
        prefix(out.1@).len()==prefix(s).len()+(if p>s.payload.0 {1int} else {0int}),
{
    let ghost k=key(p,*old(next)) as u128;
    let sealed=enqueue(q,next,closed,p,v);
    assert(!s.queue.contains_key(k));
    assert(q@.dom() =~= s.queue.dom().insert(k));
    assert(q@.dom().len()==s.queue.dom().len()+1);
    let ghost t=Ticket{queue:q@,bound:s.bound+1,last:Change::Append(p,k),..s};
    proof {
        assert(s.queue.contains_key(s.id));
        let serial=choose|i:u64| i<s.bound && s.id==#[trigger] key(s.queue[s.id].0,i);
        ordered(p,*old(next),s.payload.0,serial);
        assert((k<s.id)==(p>s.payload.0));
        if p>s.payload.0 {
            assert(!prefix(s).contains(k));
            assert(prefix(t) =~= prefix(s).insert(k));
        } else {
            assert(prefix(t) =~= prefix(s));
        }
    }
    (sealed,Ghost(t))
}

// A sealed queue stores u64::MAX even when the mathematical bound is
// one past the final serial. The helper never changes admission state.
spec fn serial(bound:nat)->u64 {
    if bound<=u64::MAX {bound as u64} else {u64::MAX}
}

fn extract_one<T>(q:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,Ghost(s):Ghost<Ticket<T>>)
    ->(out:((u128,(u8,T)),Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,
        *old(next)==serial(s.bound),
    ensures btree_map_wf(final(q)),step()(s,out.1@),out.1@.queue==final(q)@,
        *final(next)==serial(out.1@.bound),out.1@.last==Change::Extract(out.0.0),
        s.queue.contains_key(out.0.0),out.0.1==s.queue[out.0.0],
        final(q)@==s.queue.remove(out.0.0),
        out.1@.bound==(if final(q)@.is_empty() {0nat} else {s.bound}),
        (out.1@.receipt==Receipt::Received) <==> (out.0.0==s.id),
        out.0.0==s.id ==> out.0.1==s.payload,
        prefix(out.1@).len()+1==prefix(s).len(),
        (out.0.0==s.id) <==> (prefix(s).len()==1),
{
    let entry=receive(q,Ghost(s.bound as int));
    assert(s.queue.contains_key(s.id));
    assert(entry.is_some());
    let (k,pair)=entry.unwrap();
    reset_after_extract(next,q.is_empty());
    assert(q@.dom() =~= s.queue.dom().remove(k));
    assert(q@.dom().len()+1==s.queue.dom().len());
    let ghost bound=if q@.is_empty() {0nat} else {s.bound};
    let ghost receipt=if k==s.id {Receipt::Received} else {Receipt::Pending};
    let ghost t=Ticket{queue:q@,bound,receipt,last:Change::Extract(k),..s};
    proof {
        if k!=s.id {
            assert(q@.contains_key(s.id));
            assert(k<s.id);
            assert(prefix(t).contains(s.id));
            assert(prefix(t).len()>0);
        } else {
            assert forall|j:u128| #![trigger prefix(t).contains(j)] !prefix(t).contains(j) by {
                if prefix(t).contains(j) {
                    assert(q@.contains_key(j));
                    assert(k<j);
                }
            }
            assert(prefix(t) =~= Set::<u128>::empty());
        }
        assert(prefix(s).contains(k));
        assert(prefix(t) =~= prefix(s).remove(k));
        assert(prefix(t).len()+1==prefix(s).len());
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
// Compose last-receiver detachment with ordered traversal. The observer
// id is the original composite priority key, even when payloads compare
// equal. A caught panic is a visit, not permission to retry the drop.
fn purge_and_drop<T,F,R:Fn((u8,T))->Outcome<F>,D:Fn(F)>(
    q:&mut BTreeMap<u128,(u8,T)>,run:R,dispose:D,Ghost(s):Ghost<Ticket<T>>)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Seq<u128>>,Ghost<int>,Ghost<Ticket<T>>))
    requires btree_map_wf(old(q)),coherent(s),active(s),s.queue==old(q)@,
        forall|v:(u8,T)| #[trigger] run.requires((v,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(q)),step()(s,out.4@),final(q)@.is_empty(),
        out.4@.queue==final(q)@,out.4@.receipt==Receipt::Detached,
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.2@.to_set()==s.queue.dom(),out.2@.len()==out.1@.len(),
        0<=out.3@<out.2@.len(),out.2@[out.3@]==s.id,
        run.ensures((s.payload,),out.1@[out.3@]),
        forall|j:int| #![trigger out.2@[j]] 0<=j<out.2@.len() && out.2@[j]==s.id ==> j==out.3@,
{
    let (saved,log,keys)=retire_priority(q,run,dispose);
    assert(keys@.to_set().contains(s.id));
    assert(keys@.contains(s.id));
    let ghost i=choose|i:int| 0<=i<keys@.len() && #[trigger] keys@[i]==s.id;
    proof {
        assert(run.ensures((old(q)@[keys@[i]],),log@[i]));
        assert forall|j:int| #![trigger keys@[j]] 0<=j<keys@.len() && keys@[j]==s.id
            implies j==i by {
            if j<i {assert(keys@[j]<keys@[i]);}
            if i<j {assert(keys@[i]<keys@[j]);}
        }
    }
    let ghost t=Ticket{queue:q@,receipt:Receipt::Detached,last:Change::Purge,..s};
    (saved,log,keys,Ghost(i),Ghost(t))
}

spec fn rank<T>(s:Ticket<T>)->nat {
    if active(s) {
        prefix(s).len() + if s.payload.0==u8::MAX {0nat} else {(18446744073709551616-s.bound) as nat}
    }
    else {0nat}
}

proof fn descent<T>(s:Ticket<T>,t:Ticket<T>)
    requires step()(s,t),
    ensures rank(t)<=rank(s),
        ((match t.last {Change::Extract(_)=>true,_=>false}) || t.last==Change::Purge) && active(s) ==> rank(t)<rank(s),
        active(s)==(rank(s)>0),active(t)==(rank(t)>0),
{
    if active(s) {assert(prefix(s).contains(s.id));assert(prefix(s).len()>0);}
    if active(t) {assert(prefix(t).contains(t.id));assert(prefix(t).len()>0);}
    if let Change::Append(p,_)=t.last {
        if s.payload.0==u8::MAX {assert(p<=s.payload.0);}
    }
    assert(rank(t)<=rank(s));
}

spec fn service<T>(draining:bool)->ActionPred<Ticket<T>> {
    |s:Ticket<T>,t:Ticket<T>|(match t.last {Change::Extract(_)=>true,_=>false}) || (!draining && t.last==Change::Purge)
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
        assert(work(s,Ticket{last:Change::Extract(s.id),..s}));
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

verus! {
// One higher-priority arrival spends the very last serial. Its delivery
// leaves the original message queued under the sealed counter. Draining
// that survivor resets the counter but cannot reopen admission.
fn final_overtake<T>(earlier:T,later:T,low:u8,high:u8)->(out:(T,T,u64))
    requires low<high,
    ensures out==(later,earlier,0u64),
{
    let mut q=BTreeMap::<u128,(u8,T)>::new();
    let mut next=u64::MAX-1;
    assert(history(q@,next as int));
    let mut closed=false;
    let (_,first)=admitted(&mut q,&mut next,&mut closed,low,earlier);
    assert(!closed && next==u64::MAX);
    assert(q@.dom() =~= set![first@.id]);
    assert(prefix(first@) =~= set![first@.id]);
    let ghost second=key(high,next) as u128;
    let (sealed,both)=append(&mut q,&mut next,&mut closed,high,later,first);
    assert(sealed && next==u64::MAX);
    assert(q@.dom() =~= set![first@.id,second]);
    assert(prefix(both@).len()==2);
    assert(rank(both@)==2);
    let ((key1,(_,one)),remaining)=extract_one(&mut q,&mut next,both);
    assert(key1!=first@.id);
    assert(both@.queue.dom().contains(key1));
    assert(key1==second);
    assert(q@.dom() =~= set![first@.id]);
    assert(next==u64::MAX && active(remaining@));
    assert(rank(remaining@)==1);
    let ((key2,(_,two)),finished)=extract_one(&mut q,&mut next,remaining);
    assert(key2==first@.id);
    assert(q@.dom() =~= Set::empty());
    assert(closed);
    assert(finished@.receipt==Receipt::Received && rank(finished@)==0);
    (one,two,next)
}
}
