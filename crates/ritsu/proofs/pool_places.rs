#![feature(proc_macro_hygiene)]
include!("credit_handles.rs");
#[path = "../src/blocking/elastic_steps.rs"]
mod steps;
#[path = "../src/blocking/locked.rs"]
mod locked;
use locked::{Next,State as Workers};

verus! {
// Relate each queued permit to a distinct live semaphore charge. Other
// charges can be staged, on their way into admission, or being returned.
spec fn charged<J,P,W>(s:&Workers<(J,Permit<P>)>,p:&Pool<P,W>,keys:Set<nat>) -> bool {
    let q=s.queue@;
    &&& p.inv() && s.valid()
    &&& keys.subset_of(p.held@@.dom())
    &&& keys.len()==q.len()
    &&& forall|i:int| 0<=i<q.len() ==> {
        let permit=(#[trigger] q[i]).1;
        p.owns(&permit) && keys.contains(permit.grant@.key())
    }
    &&& forall|i:int,j:int| 0<=i<j<q.len() ==>
        (#[trigger] q[i]).1.grant@.key() != (#[trigger] q[j]).1.grant@.key()
}

proof fn bound<J,P,W>(s:&Workers<(J,Permit<P>)>,p:&Pool<P,W>,keys:Set<nat>)
    requires charged(s,p,keys),
    ensures s.queue@.len()<=p.cap,
        forall|k:nat| #[trigger] p.held@@.contains_key(k) && !keys.contains(k) ==> s.queue@.len()<p.cap,
{
    vstd::set_lib::lemma_len_subset(p.queue@.dom(),p.live@@.dom());
    vstd::set_lib::lemma_len_subset(keys,p.held@@.dom());
    assert forall|k:nat| #[trigger] p.held@@.contains_key(k) && !keys.contains(k) implies s.queue@.len()<p.cap by {
        vstd::set_lib::lemma_len_subset(keys.insert(k),p.held@@.dom());
    }
}

fn empty<J,P,W>(limit:usize,cap:usize)->(out:(Workers<(J,Permit<P>)>,Pool<P,W>))
    requires limit>0,
    ensures charged(&out.0,&out.1,Set::empty()),out.1.cap==cap,
{ (Workers::new(limit),Pool::new(cap)) }

// Both a first poll and the observation of an earlier reservation charge
// a fresh key. A pending poll leaves all existing charges alone.
fn poll_place<J,P,W>(s:&Workers<(J,Permit<P>)>,p:&mut Pool<P,W>,source:&mut Option<P>,
    ticket:&mut Option<u128>,Tracked(h):Tracked<Option<Waiting<P>>>,w:W,Ghost(keys):Ghost<Set<nat>>)
    ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
    requires charged(s,old(p),keys),old(source).is_some(),
        pending_handle(&old(p).live@,h,*old(ticket),old(source).unwrap()),
        old(ticket).is_some() || old(p).free>0 || old(p).next<u128::MAX,
    ensures charged(s,final(p),keys),
        pending_handle(&final(p).live@,out.1@,*final(ticket),old(source).unwrap()),
        out.0.is_some() ==> final(p).staged(&out.0.unwrap()) && !keys.contains(out.0.unwrap().grant@.key()),
{
    let out=p.poll(source,ticket,Tracked(h),w);
    proof {
        if out.0.is_some() {
            assert(!old(p).held@@.contains_key(old(p).issued@));
        }
        assert(keys.subset_of(p.held@@.dom()));
    }
    out
}

fn queue_place<J,P,W,E>(s:&mut Workers<(J,Permit<P>)>,p:&Pool<P,W>,job:J,place:Permit<P>,
    spawn:impl Fn(usize)->Result<(),E>,Ghost(keys):Ghost<Set<nat>>)
    ->(out:Result<(),(E,(J,Permit<P>))>)
    requires charged(old(s),p,keys),p.owns(&place),!keys.contains(place.grant@.key()),
        forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures old(s).queue@.len()<p.cap,final(s).queue@.len()<=p.cap,
        match out {
            Ok(()) => charged(final(s),p,keys.insert(place.grant@.key())),
            Err((_,entry)) => entry==(job,place) && charged(final(s),p,keys),
        },
{
    proof {
        place.grant.borrow().agree(p.held.borrow());
        bound(s,p,keys);
    }
    let out=s.admit((job,place),spawn);
    proof {
        if out.is_ok() {
            let k=place.grant@.key();
            assert(keys.insert(k).subset_of(p.held@@.dom()));
            assert forall|i:int,j:int| 0<=i<j<s.queue@.len() implies
                (#[trigger] s.queue@[i]).1.grant@.key() != (#[trigger] s.queue@[j]).1.grant@.key() by {
                assert(keys.contains(old(s).queue@[i].1.grant@.key()));
            }
        }
    }
    out
}

// The charge leaves the FIFO before any waker can reenter. Time between
// the two locks is allowed: release_place uses the current queue image.
fn take_place<J,P,W>(s:&mut Workers<(J,Permit<P>)>,p:&Pool<P,W>,expired:bool,Ghost(keys):Ghost<Set<nat>>)
    ->(out:Next<(J,Permit<P>)>)
    requires charged(old(s),p,keys),old(s).idle>0,
    ensures match out {
        Next::Run((_,permit)) => p.owns(&permit) && keys.contains(permit.grant@.key())
            && charged(final(s),p,keys.remove(permit.grant@.key())),
        _ => charged(final(s),p,keys),
    },
{
    let out=s.next(expired);
    proof {
        if let Next::Run((_,permit))=&out {
            let k=permit.grant@.key();
            assert(keys.contains(k));
            assert forall|i:int| 0<=i<s.queue@.len() implies {
                let guard=(#[trigger] s.queue@[i]).1;
                p.owns(&guard) && keys.remove(k).contains(guard.grant@.key())
            } by {
                assert(s.queue@[i]==old(s).queue@[i+1]);
                assert(old(s).queue@[i+1].1.grant@.key()!=old(s).queue@[0].1.grant@.key());
            }
        }
    }
    out
}

fn release_place<J,P,W>(s:&Workers<(J,Permit<P>)>,p:&mut Pool<P,W>,place:Permit<P>,Ghost(keys):Ghost<Set<nat>>)
    ->(out:(P,Option<(u128,W)>))
    requires charged(s,old(p),keys),old(p).owns(&place),!keys.contains(place.grant@.key()),
    ensures charged(s,final(p),keys),final(p).held@@.dom().len()+1==old(p).held@@.dom().len(),
        s.queue@.len()<=final(p).cap,
{
    let out=p.release(place);
    proof {
        assert(keys.subset_of(p.held@@.dom()));
        assert(charged(s,p,keys));
        bound(s,p,keys);
    }
    out
}
}
