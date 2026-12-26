// The first publisher observing WAITING must acquire the sleeping
// mutex before notifying. If the consumer acquires it afterwards,
// the lock transfer carries that publication into the consumer view.
verus! {
struct Round {
    base:nat,
    registered:nat,
    consumer:ThreadView,
    sends:Seq<Rmw<u8>>,
}
impl Round {
    spec fn last(&self)->nat {self.registered+self.sends.len()}
    spec fn word(&self)->u8 {if self.sends.len()==0 {WAITING} else {SIGNAL}}
    spec fn current(&self,p:AtomicPointsTo<u8>)->bool {
        &&& frontier(p,self.base,self.last(),self.word())
        &&& self.base<self.registered
        &&& p.get_timestamp(self.consumer).is_some()
        &&& p.get_timestamp(self.consumer).unwrap()>=self.registered
        &&& self.sends.len()>0 ==> {
            &&& released(self.sends,p,self.last())
            &&& self.sends[0].previous==WAITING
            &&& p.get_timestamp(self.sends[0].end).is_some()
            &&& p.get_timestamp(self.sends[0].end).unwrap()>self.registered
        }
        &&& forall|i:nat|self.registered<=i<=self.last() ==>
            #[trigger] p.hist().get(i).unwrap().0==if i==self.registered {WAITING} else {SIGNAL}
    }
}

fn register(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>)->(out:Ghost<Round>)
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,IDLE),
    ensures cell.loc()==final(pt).loc(),out@.current(*final(pt)),
        out@.consumer==final(vs)@,out@.sends.len()==0,out@.registered==last+1,out@.base==base,
        final(vs)@.contains(old(vs)@),
{
    let (got,_,Ghost(c))=apply(cell,Op::Claim,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(base),Ghost(last),Ghost(IDLE));
    assert(!got);
    proof {
        ThreadView::contains_strict_contains(vs@,c.op.intermediate_thread_view);
        ThreadView::contains_trans(vs@,c.op.intermediate_thread_view,old(vs)@);
    }
    Ghost(Round{base,registered:last+1,consumer:vs@,sends:Seq::empty()})
}

fn raise(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(r):Ghost<Round>)->(out:(bool,Ghost<Round>))
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),
    ensures cell.loc()==final(pt).loc(),out.1@.current(*final(pt)),
        out.0==(r.sends.len()==0),out.1@.registered==r.registered,out.1@.base==r.base,
        out.1@.consumer==r.consumer,out.1@.sends.len()==r.sends.len()+1,
        out.1@.sends[0].end==if out.0 {final(vs)@} else {r.sends[0].end},
        out.1@.sends.last().start==old(vs)@,
        forall|j:int| 0<=j<r.sends.len() ==> #[trigger] out.1@.sends[j]==r.sends[j],
{
    let (notify,Ghost(q))=publish_after(cell,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(r.base),Ghost(r.last()),Ghost(r.word()),Ghost(r.sends));
    proof {
        reveal(linked);
        let c=q.last();
        assert(c==q[q.len()-1]);
        assert(valid(c));
        prior_cuts(c);
        old(pt).get_timestamp_loc(*pt,r.consumer);
        if r.sends.len()==0 {
            assert(q[0]==c);
        } else {
            assert(q[0]==r.sends[0]);
            old(pt).get_timestamp_loc(*pt,r.sends[0].end);
        }
        assert forall|i:nat|r.registered<=i<=r.last()+1 implies
            #[trigger] pt.hist().get(i).unwrap().0==if i==r.registered {WAITING} else {SIGNAL} by {
            if i<=r.last() {assert(c.before.hist().get(i)==c.after.hist().get(i));}
        }
    }
    (notify,Ghost(Round{sends:q,..r}))
}

fn after_lock(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Ghost(r):Ghost<Round>,Ghost(notified):Ghost<bool>)
    ->(sleep:bool)
    requires cell.loc()==pt.loc(),r.current(*pt),old(vs)@.contains(r.consumer),
        notified ==> r.sends.len()>0 && old(vs)@.contains(r.sends[0].end),
    ensures notified ==> !sleep,!sleep ==> r.sends.len()>0,
        final(vs)@.contains(r.consumer),
        final(vs)@.contains(old(vs)@),
{
    proof {
        pt.get_timestamp_monotonic(vs@,r.consumer);
        if notified {pt.get_timestamp_monotonic(vs@,r.sends[0].end);}
    }
    let (sleep,_)=inspect(cell,Tracked(pt),Tracked(vs),Ghost(r.base),Ghost(r.last()),
        Ghost(r.word()),Ghost(r.registered));
    proof {ThreadView::contains_trans(vs@,old(vs)@,r.consumer);}
    sleep
}
}

verus! {
// A timeout with a racing publication consumes the token. If no
// publication reached the frontier, the swap leaves IDLE for a later
// publisher, which then buffers a token for the next park.
fn complete(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(r):Ghost<Round>,Ghost(expired):Ghost<bool>)->(got:bool)
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),old(vs)@.contains(r.consumer),
        expired || r.sends.len()>0,
    ensures cell.loc()==final(pt).loc(),frontier(*final(pt),r.base,r.last()+1,IDLE),
        got==(r.sends.len()>0),!got ==> expired,
        forall|i:int|0<=i<r.sends.len() ==> #[trigger] final(vs)@.contains(r.sends[i].start),
{
    let (got,_,Ghost(c))=apply(cell,Op::Finish,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(r.base),Ghost(r.last()),Ghost(r.word()));
    proof {
        if got {
            append_release(r.sends,c);
            merged_visibility(r.sends.push(c),0,r.sends.len() as int);
            assert forall|i:int|0<=i<r.sends.len() implies
                #[trigger] final(vs)@.contains(r.sends[i].start) by {
                assert(r.sends.push(c)[i]==r.sends[i]);
                assert(r.sends.push(c)[r.sends.len() as int]==c);
            }
        }
    }
    got
}
}
