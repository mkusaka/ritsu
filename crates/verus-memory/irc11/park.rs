// The Parker signal is a single RMW modification order. Other publishers
// can replace SIGNAL with SIGNAL before either consumer operation runs.
include!("queue.rs");
include!("../../ritsu/src/primitives/park_steps.rs");
macro_rules! checked_parking {
    ($i:item $s:item $w:item
     fn consumed($p:ident:u8)->bool $claim:block
     fn must_notify($q:ident:u8)->bool $notify:block) => {
        verus! {
            $i $s $w
            fn consumed($p:u8)->(out:bool)
                ensures out==($p==SIGNAL),
            $claim
            fn must_notify($q:u8)->(out:bool)
                ensures out==($q==WAITING),
            $notify
        }
    }
}
park_steps!(checked_parking);

verus! {
spec fn consuming_order()->Ordering {
    if cfg!(park_relaxed_control) {Ordering::Relaxed} else {Ordering::Acquire}
}

// Both the fast fetch_sub from SIGNAL and the slow final swap to IDLE
// observe the latest signal. Every coalesced release contributes its
// publishing thread view to the consumer's view.
proof fn merged_visibility(cuts:Seq<Rmw<u8>>,first:int,last:int)
    requires chain(cuts,first,last),first<last,
        forall|k:int|first<=k<last ==> #[trigger] cuts[k].order==Ordering::Release
            && cuts[k].next==SIGNAL,
        (cuts[last].order==consuming_order() || cuts[last].order==Ordering::Acquire),cuts[last].next==IDLE,
    ensures cuts[last].previous==SIGNAL,
        forall|k:int|first<=k<last ==> #[trigger] cuts[last].end.contains(cuts[k].start),
{
    reveal(linked);
    link(cuts[last-1],cuts[last]);
    assert forall|k:int|first<=k<last implies #[trigger] cuts[last].end.contains(cuts[k].start) by {
        assert(chain(cuts,k,last));
        if receives(cuts[last]) { visible(cuts,k,last); }
    }
}

// Registration is an Acquire fetch_sub from IDLE to WAITING. If a
// publisher wins the next modification, it must observe the registration
// and take the wake path. Repeated publishers need no second wake.
proof fn observed_registration(claim:Rmw<u8>,publish:Rmw<u8>,repeat:Rmw<u8>)
    requires valid(claim),valid(publish),valid(repeat),
        adjacent(claim,publish),adjacent(publish,repeat),
        claim.previous==IDLE,claim.next==WAITING,claim.order==Ordering::Acquire,
        publish.next==SIGNAL,publish.order==Ordering::Release,
        repeat.next==SIGNAL,repeat.order==Ordering::Release,
    ensures publish.previous==WAITING,repeat.previous==SIGNAL,
{
    link(claim,publish);
    link(publish,repeat);
}
}

include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/primitives/park_atomic.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen,AcquireViewSeen};

// Extract the exact operands and orders. Each successful weak operation
// records the RMW required for chain composition and advances the dense
// history. The load has no RMW effect and may observe an older value.
macro_rules! weak_word {
    (fn claim($c:ident) { consumed($ca:ident.fetch_sub($n:literal, Ordering::$co:ident)) }
     fn waiting($w:ident) { $wa:ident.load(Ordering::$wo:ident) == $waiting:ident }
     fn finish($f:ident) { consumed($fa:ident.swap($idle:ident, Ordering::$fo:ident)) }
     fn advertise($a:ident) { must_notify($aa:ident.swap($signal:ident, Ordering::$ao:ident)) }) => {
        verus! {
            enum Op { Claim, Finish, Publish }
            spec fn order(kind:Op)->Ordering {
                match kind {
                    Op::Claim=>Ordering::$co,
                    Op::Finish=>Ordering::$fo,
                    Op::Publish=>Ordering::$ao,
                }
            }
            spec fn effect(kind:Op,prior:u8)->u8 {
                match kind {
                    Op::Claim=>if prior==SIGNAL {IDLE} else {WAITING},
                    Op::Finish=>IDLE,
                    Op::Publish=>SIGNAL,
                }
            }

            fn apply(cell:&PAtomicWeakU8,kind:Op,
                    Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
                    Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
                    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<u8>)
                ->(out:(bool,Tracked<AcquireViewSeen>,Ghost<Rmw<u8>>))
                requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
                    value==IDLE || value==WAITING || value==SIGNAL,
                    kind==Op::Claim ==> value!=WAITING,
                    kind==Op::Finish ==> value!=IDLE,
                ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,effect(kind,value)),
                    out.0==if kind==Op::Publish {value==WAITING} else {value==SIGNAL},
                    ({
                        let c=out.2@;
                        &&& valid(c) && c.order==order(kind)
                        &&& c.order==if kind==Op::Publish {Ordering::Release} else {Ordering::Acquire}
                        &&& c.previous==value && c.next==effect(kind,value)
                        &&& c.op.load_timestamp==last
                        &&& c.before==*old(pt) && c.after==*final(pt)
                        &&& c.start==old(vs)@ && c.end==final(vs)@ && c.acquire==out.1@@
                    }),
            {
                let ghost before=*pt;
                let ghost start=vs@;
                let (old,acquire,data)=match kind {
                    Op::Claim=>cell.fetch_sub_wrapping($n,Ordering::$co,Tracked(vs),Tracked(rel),Tracked(pt)),
                    Op::Finish=>cell.swap($idle,Ordering::$fo,Tracked(vs),Tracked(rel),Tracked(pt)),
                    Op::Publish=>cell.swap($signal,Ordering::$ao,Tracked(vs),Tracked(rel),Tracked(pt)),
                };
                let ghost next=match kind {
                    Op::Claim=>vstd::wrapping::u8_specs::wrapping_sub(old,$n),
                    Op::Finish=>$idle,
                    Op::Publish=>$signal,
                };
                let ghost c=Rmw{before,after:*pt,previous:old,next,start,end:vs@,
                    release:rel@,acquire:acquire@@,op:data@,order:order(kind)};
                proof {extend(c,base,last,value);}
                let result=match kind {
                    Op::Publish=>must_notify(old),
                    _=>consumed(old),
                };
                (result,acquire,Ghost(c))
            }

            fn inspect(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&AtomicPointsTo<u8>>,
                    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
                    Ghost(value):Ghost<u8>,Ghost(registered):Ghost<nat>)
                ->(out:(bool,Ghost<LoadData>))
                requires cell.loc()==pt.loc(),frontier(*pt,base,last,value),
                    base<=registered<=last,pt.get_timestamp(old(vs)@).is_some(),
                    registered<=pt.get_timestamp(old(vs)@).unwrap(),
                    forall|i:nat|registered<=i<=last ==>
                        #[trigger] pt.hist().get(i).unwrap().0==if i==registered {WAITING} else {SIGNAL},
                ensures registered<=out.1@.timestamp<=last,
                    out.0==(out.1@.timestamp==registered),
                    final(vs)@.contains(out.1@.message_view),
                    final(vs)@.contains(old(vs)@),
                    pt.get_timestamp(old(vs)@).unwrap()>registered ==> !out.0,
                    value==WAITING ==> out.0,
            {
                let (v,_,data)=cell.load(Ordering::$wo,Tracked(vs),Tracked(pt));
                assert(pt.hist().contains_timestamp(data@.timestamp));
                assert(pt.hist().get(data@.timestamp).unwrap().0==v);
                (v==$waiting,data)
            }
        }
    };
}
park_atomic!(weak_word);

verus! {
spec fn released(q:Seq<Rmw<u8>>,pt:AtomicPointsTo<u8>,last:nat)->bool {
    &&& q.len()>0 && chain(q,0,q.len()-1)
    &&& q.last().after==pt && q.last().op.load_timestamp+1==last
    &&& forall|i:int|0<=i<q.len() ==> #[trigger] q[i].order==Ordering::Release
        && q[i].next==SIGNAL
}

proof fn append_release(q:Seq<Rmw<u8>>,c:Rmw<u8>)
    requires valid(c),q.len()>0 ==> released(q,c.before,c.op.load_timestamp),
    ensures chain(q.push(c),0,q.len() as int),
        c.order==Ordering::Release && c.next==SIGNAL ==>
            released(q.push(c),c.after,c.op.load_timestamp+1),
        forall|i:int|0<=i<q.len() ==> #[trigger] q.push(c)[i].order==Ordering::Release
            && q.push(c)[i].next==SIGNAL,
{
    reveal(linked);
    let r=q.push(c);
    let n=q.len() as int;
    assert forall|i:int|0<=i<=n implies valid(#[trigger] r[i]) by {
        if i<n {assert(r[i]==q[i]);} else {assert(r[i]==c);}
    }
    assert forall|i:int|0<=i<n implies adjacent(#[trigger] r[i],r[i+1]) by {
        assert(r[i]==q[i]);
        if i+1<n {assert(r[i+1]==q[i+1]);}
        else {assert(r[i]==q.last() && r[i+1]==c);}
    }
    assert forall|i:int|0<=i<n implies #[trigger] r[i].order==Ordering::Release
        && r[i].next==SIGNAL by {assert(r[i]==q[i]);}
    if c.order==Ordering::Release && c.next==SIGNAL {
        assert forall|i:int|0<=i<=n implies #[trigger] r[i].order==Ordering::Release
            && r[i].next==SIGNAL by {if i==n {assert(r[i]==c);}}
    }
}

// Return the consumer's actual updated thread view. The prefix may
// contain arbitrarily many publishers, each with a different view.
fn consume_after(cell:&PAtomicWeakU8,kind:Op,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(q):Ghost<Seq<Rmw<u8>>>)
    ->(got:bool)
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,SIGNAL),
        released(q,*old(pt),last),kind==Op::Claim || kind==Op::Finish,
    ensures got,cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,IDLE),
        forall|i:int|0<=i<q.len() ==> #[trigger] final(vs)@.contains(q[i].start),
{
    let (got,_,Ghost(c))=apply(cell,kind,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(base),Ghost(last),Ghost(SIGNAL));
    proof {
        append_release(q,c);
        merged_visibility(q.push(c),0,q.len() as int);
        assert forall|i:int|0<=i<q.len() implies #[trigger] final(vs)@.contains(q[i].start) by {
            assert(q.push(c)[i]==q[i]);
            assert(q.push(c)[q.len() as int]==c);
        }
    }
    got
}
}

verus! {
fn publish_after(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<u8>,Ghost(q):Ghost<Seq<Rmw<u8>>>)
    ->(out:(bool,Ghost<Seq<Rmw<u8>>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
        value==IDLE || value==WAITING || value==SIGNAL,
        if value==SIGNAL {released(q,*old(pt),last)} else {q.len()==0},
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),base,last+1,SIGNAL),
        out.0==(value==WAITING),released(out.1@,*final(pt),last+1),
        out.1@.len()==q.len()+1,out.1@.last().start==old(vs)@,
        out.1@.last().end==final(vs)@,out.1@.last().before==*old(pt),
        out.1@.last().previous==value,out.1@.last().op.load_timestamp==last,
        forall|i:int|0<=i<q.len() ==> #[trigger] out.1@[i]==q[i],
{
    let (notify,_,Ghost(c))=apply(cell,Op::Publish,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(base),Ghost(last),Ghost(value));
    proof {append_release(q,c);}
    (notify,Ghost(q.push(c)))
}
}

include!("park_round.rs");
include!("../proofs/support/mutex_transfer.rs");
include!("park_lock.rs");
