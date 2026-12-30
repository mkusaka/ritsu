#![feature(proc_macro_hygiene)]
include!("credit_handles.rs");
#[path = "../src/blocking/elastic_steps.rs"]
mod steps;
#[path = "../src/blocking/locked.rs"]
mod locked;
#[path = "../src/channel_steps.rs"]
mod channel;
mod files;
use locked::{Next, State as Workers};
use std::collections::VecDeque;

verus! {
// A key is local to one GhostMapAuth. Outside includes staging, refusal
// after unlocking, worker ownership and delayed destructor calls.
type Entry<J,P> = (J,Permit<P>);
struct History<J,P> {
    accepted:Seq<Entry<J,P>>,
    head:nat,
    outside:Set<nat>,
    returned:Seq<nat>,
}
impl<J,P> History<J,P> {
    spec fn valid<W>(self,p:&Pool<P,W>,q:Seq<Entry<J,P>>) -> bool {
        &&& p.inv()
        &&& self.head<=self.accepted.len()
        &&& q==self.accepted.skip(self.head as int)
        &&& self.outside.subset_of(p.held@@.dom())
        &&& p.held@@.dom().len()==q.len()+self.outside.len()
        &&& p.issued@==p.held@@.dom().len()+self.returned.len()
        &&& self.returned.no_duplicates()
        &&& forall|k:nat| #[trigger] self.returned.contains(k) <==>
            k<p.issued@ && !p.held@@.contains_key(k)
        &&& forall|i:int| 0<=i<q.len() ==> {
            let a=(#[trigger] q[i]).1;
            p.owns(&a) && p.held@@.contains_key(a.grant@.key()) && !self.outside.contains(a.grant@.key())
        }
        &&& forall|i:int,j:int| 0<=i<j<q.len() ==>
            (#[trigger] q[i]).1.grant@.key()!=(#[trigger] q[j]).1.grant@.key()
    }
    spec fn issue(self,k:nat)->Self { Self{outside:self.outside.insert(k),..self} }
    spec fn give(self,k:nat)->Self {
        Self{outside:self.outside.remove(k),returned:self.returned.push(k),..self}
    }
    spec fn enqueue(self,e:Entry<J,P>)->Self {
        Self{accepted:self.accepted.push(e),outside:self.outside.remove(e.1.grant@.key()),..self}
    }
    spec fn pop(self)->Self {
        Self{head:self.head+1,outside:self.outside.insert(self.accepted[self.head as int].1.grant@.key()),..self}
    }
    proof fn room<W>(self,p:&Pool<P,W>,q:Seq<Entry<J,P>>,k:nat)
        requires self.valid(p,q),self.outside.contains(k),
        ensures q.len()<p.cap,
    {
        vstd::set_lib::lemma_len_subset(p.queue@.dom(),p.live@@.dom());
        assert(self.outside.len()>0);
    }
    proof fn append<W>(self,p:&Pool<P,W>,q:Seq<Entry<J,P>>,e:Entry<J,P>)
        requires self.valid(p,q),p.owns(&e.1),self.outside.contains(e.1.grant@.key()),
        ensures self.enqueue(e).valid(p,q.push(e)),
            forall|i:int| 0<=i<q.len() ==> #[trigger] q.push(e)[i]==q[i],
    {
        assert(q.push(e) =~= self.accepted.push(e).skip(self.head as int));
        assert forall|i:int,j:int| 0<=i<j<q.push(e).len() implies
            (#[trigger] q.push(e)[i]).1.grant@.key()!=(#[trigger] q.push(e)[j]).1.grant@.key() by {
            assert(!self.outside.contains(q[i].1.grant@.key()));
        }
    }
    proof fn claim<W>(self,p:&Pool<P,W>,q:Seq<Entry<J,P>>)
        requires self.valid(p,q),q.len()>0,
        ensures self.pop().valid(p,q.drop_first()),q[0]==self.accepted[self.head as int],
            self.pop().outside.contains(q[0].1.grant@.key()),p.owns(&q[0].1),
            forall|i:int| 0<i<q.len() ==> #[trigger] q.drop_first()[i-1]==q[i] && 0<=i-1<i,
    {
        assert(q.drop_first() =~= self.accepted.skip(self.head as int+1));
        assert forall|i:int| 0<=i<q.drop_first().len() implies {
            let a=(#[trigger] q.drop_first()[i]).1;
            p.owns(&a) && p.held@@.contains_key(a.grant@.key()) && !self.pop().outside.contains(a.grant@.key())
        } by {
            assert(q[i+1].1.grant@.key()!=q[0].1.grant@.key());
        }
        assert forall|i:int,j:int| 0<=i<j<q.drop_first().len() implies
            (#[trigger] q.drop_first()[i]).1.grant@.key()!=(#[trigger] q.drop_first()[j]).1.grant@.key() by {
            assert(q[i+1].1.grant@.key()!=q[j+1].1.grant@.key());
        }
    }
    proof fn drained<W>(self,p:&Pool<P,W>,q:Seq<Entry<J,P>>)
        requires self.valid(p,q),q.len()==0,self.outside.is_empty(),p.live@@.is_empty(),
        ensures p.free==p.cap,self.head==self.accepted.len(),self.returned.len()==p.issued@,
            self.returned.no_duplicates(),forall|k:nat| k<p.issued@ ==> #[trigger] self.returned.contains(k),
    {
        assert(p.held@@.dom() =~= Set::empty());
        p.restored();
    }
}

// Compose any two classes at arbitrary cuts. Numerical keys (including
// zero) may coincide; only the authority identifies the returning pool.
proof fn independent<A,B,P,W,V>(a:&Pool<P,W>,b:&Pool<P,V>,x:History<A,P>,y:History<B,P>,
    q:Seq<Entry<A,P>>,r:Seq<Entry<B,P>>,permit:&Permit<P>)
    requires x.valid(a,q),y.valid(b,r),a.held@.id()!=b.held@.id(),a.owns(permit),
    ensures !b.owns(permit),
        a.issued@+b.issued@==x.returned.len()+y.returned.len()+q.len()+r.len()+x.outside.len()+y.outside.len(),
        a.free+b.free+q.len()+r.len()+x.outside.len()+y.outside.len()
            +a.live@@.dom().len()+b.live@@.dom().len()==a.cap+b.cap+a.queue@.dom().len()+b.queue@.dom().len(),
{}

spec fn zero<J,P>()->History<J,P> {
    History{accepted:Seq::empty(),head:0,outside:Set::empty(),returned:Seq::empty()}
}
fn begin<J,P,W>(cap:usize)->(p:Pool<P,W>)
    ensures zero::<J,P>().valid(&p,Seq::empty()),p.cap==cap,
{
    let p=Pool::new(cap);
    assert(Seq::<Entry<J,P>>::empty().skip(0) =~= Seq::empty());
    assert forall|k:nat| !Seq::<nat>::empty().contains(k) by {}
    p
}

fn file_acquire<J,P,W>(p:&mut Pool<P,W>,source:&mut Option<P>,Ghost(q):Ghost<Seq<Entry<J,P>>>,
    Ghost(h):Ghost<History<J,P>>)->(out:Option<Permit<P>>)
    requires h.valid(old(p),q),old(source).is_some(),
    ensures if let Some(a)=out {
        final(p).owns(&a) && a.grant@.key()==old(p).issued@ && h.issue(a.grant@.key()).valid(final(p),q)
    } else { h.valid(final(p),q) },
{
    let out=p.fast(source);
    proof { assert(!old(p).held@@.contains_key(old(p).issued@)); }
    out
}

fn shared_poll<J,P,W>(p:&mut Pool<P,W>,source:&mut Option<P>,ticket:&mut Option<u128>,
    Tracked(t):Tracked<Option<Waiting<P>>>,w:W,Ghost(q):Ghost<Seq<Entry<J,P>>>,Ghost(h):Ghost<History<J,P>>)
    ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
    requires h.valid(old(p),q),old(source).is_some(),
        pending_handle(&old(p).live@,t,*old(ticket),old(source).unwrap()),
        old(ticket).is_some() || old(p).free>0 || old(p).next<u128::MAX,
    ensures pending_handle(&final(p).live@,out.1@,*final(ticket),old(source).unwrap()),
        if let Some(a)=out.0 {
            final(p).staged(&a) && a.grant@.key()==old(p).issued@ && h.issue(a.grant@.key()).valid(final(p),q)
        } else { h.valid(final(p),q) },
{
    let out=p.poll(source,ticket,Tracked(t),w);
    proof { assert(!old(p).held@@.contains_key(old(p).issued@)); }
    out
}

fn abandon_wait<J,P,W>(p:&mut Pool<P,W>,source:P,id:u128,Tracked(t):Tracked<Waiting<P>>,
    Ghost(q):Ghost<Seq<Entry<J,P>>>,Ghost(h):Ghost<History<J,P>>)->(out:(P,Option<W>,Option<(u128,W)>))
    requires h.valid(old(p),q),pending_handle(&old(p).live@,Some(t),Some(id),source),
    ensures h.valid(final(p),q),final(p).live@@==old(p).live@@.remove(id),
        !old(p).queue@.contains_key(id) ==> given(old(p).queue@,old(p).free,final(p).queue@,final(p).free,out.2,false),
{ p.withdraw_waiter(source,id,Tracked(t)) }

// Both normal Drop and unwind of an unexposed reservation consume the
// matching linear fragment. No restriction on intervening admissions.
fn dispose<J,P,W>(p:&mut Pool<P,W>,a:Result<Permit<P>,Staged<P>>,Ghost(k):Ghost<nat>,
    Ghost(q):Ghost<Seq<Entry<J,P>>>,Ghost(h):Ghost<History<J,P>>)->(out:(P,Option<(u128,W)>))
    requires h.valid(old(p),q),h.outside.contains(k),match a {
        Ok(r)=>old(p).owns(&r) && k==r.grant@.key(),Err(d)=>old(p).staged(&d) && k==d.grant@.key(),
    },
    ensures same_pool(old(p),final(p)),final(p).live@==old(p).live@,final(p).issued@==old(p).issued@,
        h.give(k).valid(final(p),q),!h.returned.contains(k),!final(p).held@@.contains_key(k),
        given(old(p).queue@,old(p).free,final(p).queue@,final(p).free,out.1,false),
{
    let out=match a { Ok(r)=>p.release(r), Err(d)=>p.unwind(d) };
    proof {
        assert(!h.returned.contains(k));
        assert forall|i:nat| #[trigger] h.returned.push(k).contains(i) <==>
            i<p.issued@ && !p.held@@.contains_key(i) by {
            vstd::seq_lib::lemma_seq_contains_after_push(h.returned,k,i);
        }
    }
    out
}

fn admit_shared<J,P,W,E>(s:&mut Workers<Entry<J,P>>,p:&mut Pool<P,W>,j:J,a:Permit<P>,
    spawn:impl Fn(usize)->Result<(),E>,Ghost(h):Ghost<History<J,P>>)->(out:Result<(),(E,J,P,Option<(u128,W)>)>)
    requires old(s).valid(),h.valid(old(p),old(s).queue@),old(p).owns(&a),h.outside.contains(a.grant@.key()),
        forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures final(s).valid(),same_pool(old(p),final(p)),final(p).issued@==old(p).issued@,
        final(p).live@==old(p).live@,if out.is_ok() {
        h.enqueue((j,a)).valid(final(p),final(s).queue@) && final(s).threads>0
    } else {
        h.give(a.grant@.key()).valid(final(p),final(s).queue@) && out.unwrap_err().1==j && old(s).threads==0
    },
{
    match s.admit((j,a),spawn) {
        Ok(())=>{ proof { h.append(p,old(s).queue@,(j,a)); } Ok(()) },
        Err((e,(j,r)))=>{
            let (source,w)=dispose::<J,P,W>(p,Ok(r),Ghost(a.grant@.key()),Ghost(s.queue@),Ghost(h));
            Err((e,j,source,w))
        },
    }
}

// A worker releases before invoking the closure, even with an abandoned
// receiver. Neither the caught result nor the subsequent return owns a key.
fn serve_shared<J,P,W>(s:&mut Workers<Entry<J,P>>,p:&mut Pool<P,W>,expired:bool,
    Ghost(h):Ghost<History<J,P>>)->(out:Option<(J,P,Option<(u128,W)>)>)
    requires old(s).valid(),old(s).idle>0,h.valid(old(p),old(s).queue@),
    ensures final(s).valid(),same_pool(old(p),final(p)),final(p).issued@==old(p).issued@,
        final(p).live@==old(p).live@,out.is_some()==(h.head<h.accepted.len()),
        if let Some((j,_,_))=out {
            let e=h.accepted[h.head as int];
            j==e.0 && h.pop().give(e.1.grant@.key()).valid(final(p),final(s).queue@)
                && final(s).busy()==old(s).busy()+1
        } else { h.valid(final(p),final(s).queue@) },
{
    match s.next(expired) {
        Next::Run((j,a))=>{
            proof { h.claim(p,old(s).queue@); }
            let (source,w)=dispose::<J,P,W>(p,Ok(a),Ghost(a.grant@.key()),Ghost(s.queue@),Ghost(h.pop()));
            Some((j,source,w))
        },
        _=>None,
    }
}

fn return_worker<J,P,W,T,E>(s:&mut Workers<Entry<J,P>>,p:&Pool<P,W>,caught:Result<T,E>,
    Ghost(h):Ghost<History<J,P>>)->(out:Result<T,E>)
    requires old(s).valid(),old(s).busy()>0,h.valid(p,old(s).queue@),
    ensures final(s).valid(),final(s).idle>0,h.valid(p,final(s).queue@),out==caught,
{ s.returned(); caught }

// Once selected, observer disposal may unwind before exposure. A start
// failure after exposure has the same debit, but returns the closure too.
fn after_poll<J,P,W,E>(s:&mut Workers<Entry<J,P>>,p:&mut Pool<P,W>,job:J,d:Staged<P>,
    unwind:bool,spawn:impl Fn(usize)->Result<(),E>,Ghost(h):Ghost<History<J,P>>)->(accepted:bool)
    requires old(s).valid(),h.valid(old(p),old(s).queue@),old(p).staged(&d),h.outside.contains(d.grant@.key()),
        forall|n:usize| #[trigger] spawn.requires((n,)),
    ensures final(s).valid(),same_pool(old(p),final(p)),final(p).issued@==old(p).issued@,
        if accepted {
            !unwind && final(s).threads>0 && exists|a:Permit<P>| a.grant@==d.grant@
                && #[trigger] h.enqueue((job,a)).valid(final(p),final(s).queue@)
        } else { (unwind || old(s).threads==0) && h.give(d.grant@.key()).valid(final(p),final(s).queue@) },
{
    if unwind {
        let _=dispose::<J,P,W>(p,Err(d),Ghost(d.grant@.key()),Ghost(s.queue@),Ghost(h));
        return false;
    }
    let a=p.expose(d);
    let ok=admit_shared(s,p,job,a,spawn,Ghost(h)).is_ok();
    assert(ok ==> h.enqueue((job,a)).valid(p,s.queue@));
    ok
}

// One worker suffices. The result (including panic) and whether the
// receiver disappears before/after publication are arbitrary per position.
struct Job<T,E> { caught:Result<T,E>, early:bool, late:bool }
fn through<T,E,P,W>(s:&mut Workers<Entry<Job<T,E>,P>>,p:&mut Pool<P,W>,target:usize,
    Ghost(h):Ghost<History<Job<T,E>,P>>)->(out:(Ghost<History<Job<T,E>,P>>,Result<T,E>))
    requires old(s).valid(),old(s).idle>0,h.valid(old(p),old(s).queue@),target<old(s).queue@.len(),
    ensures final(s).valid(),final(s).idle>0,out.0@.valid(final(p),final(s).queue@),
        out.1==old(s).queue@[target as int].0.caught,
        out.0@.accepted==h.accepted,out.0@.head==h.head+target+1,out.0@.outside==h.outside,
        out.0@.returned.len()==h.returned.len()+target+1,
        out.0@.returned[h.returned.len()+target]==old(s).queue@[target as int].1.grant@.key(),
        same_pool(old(p),final(p)),final(p).issued@==old(p).issued@,final(p).live@==old(p).live@,
    decreases target,
{
    let (j,_,_)=serve_shared(s,p,true,Ghost(h)).unwrap();
    let ghost k=h.accepted[h.head as int].1.grant@.key();
    let ghost next=h.pop().give(k);
    assert(old(s).queue@[0]==h.accepted[h.head as int]);
    assert(!h.outside.contains(k));
    assert(next.outside =~= h.outside);
    let r=files::channel::assign(j.caught,j.early,j.late);
    let caught=match r {Ok(v)=>v,Err(v)=>v};
    let result=return_worker(s,p,caught,Ghost(next));
    if target==0 { (Ghost(next),result) } else {
        assert(s.queue@[target-1]==old(s).queue@[target as int]);
        through(s,p,target-1,Ghost(next))
    }
}

fn submit_file<J,P,W>(q:&mut VecDeque<Entry<J,P>>,closed:bool,p:&mut Pool<P,W>,j:J,a:Permit<P>,
    Ghost(h):Ghost<History<J,P>>)->(out:Option<(J,P,Option<(u128,W)>)>)
    requires h.valid(old(p),old(q)@),old(p).owns(&a),h.outside.contains(a.grant@.key()),
    ensures out.is_some()==closed,if closed {
        h.give(a.grant@.key()).valid(final(p),final(q)@) && out.unwrap().0==j
    } else { h.enqueue((j,a)).valid(final(p),final(q)@) },
{
    proof { h.room(p,q@,a.grant@.key()); }
    match channel::commit(q,closed,p.cap,(j,a)) {
        Ok(())=>{ proof { h.append(p,old(q)@,(j,a)); } None },
        Err(channel::TrySendError::Closed((j,r))) | Err(channel::TrySendError::Full((j,r)))=>{
            let (source,w)=dispose::<J,P,W>(p,Ok(r),Ghost(a.grant@.key()),Ghost(q@),Ghost(h));
            Some((j,source,w))
        },
    }
}

// Seal is allowed at every cut, including with producers between fast
// acquisition and commit, or while earlier requests still own replies.
fn dispatch_file<J,P,W>(q:&mut VecDeque<Entry<J,P>>,closed:&mut bool,shutdown:bool,p:&Pool<P,W>,
    Ghost(h):Ghost<History<J,P>>)->(out:Result<Entry<J,P>,channel::TryRecvError>)
    requires h.valid(p,old(q)@),
    ensures *final(closed)==(*old(closed)||shutdown),out.is_ok()==(h.head<h.accepted.len()),
        match out {
            Ok(e)=>e==h.accepted[h.head as int] && h.pop().valid(p,final(q)@)
                && h.pop().outside.contains(e.1.grant@.key()) && p.owns(&e.1),
            Err(e)=>h.valid(p,final(q)@) && ((e is Closed)==*final(closed)),
        },
{
    if shutdown { let _=channel::seal(closed); }
    let out=channel::consume(q,*closed);
    proof { if out.is_ok() { h.claim(p,old(q)@); } }
    out
}

// Environment inputs per request, not a prediction of a syscall or unwind.
struct Request {
    input:Vec<u8>, bytes:Vec<u8>, write:bool, syscall:Result<usize,u8>,
    cancelled:bool, lost:bool, early:bool, late:bool,
}
fn finish_file<P,W>(p:&mut Pool<P,W>,j:Request,a:Permit<P>,Ghost(q):Ghost<Seq<Entry<Request,P>>>,
    Ghost(h):Ghost<History<Request,P>>)->(delivered:bool)
    requires h.valid(old(p),q),old(p).owns(&a),h.outside.contains(a.grant@.key()),
    ensures h.give(a.grant@.key()).valid(final(p),q),same_pool(old(p),final(p)),
        final(p).live@==old(p).live@,final(p).issued@==old(p).issued@,
        delivered==(!j.lost && !j.early && !j.late),
{
    // Lost request: implicit reply destruction, no publication.
    if j.lost {
        let _=dispose::<Request,P,W>(p,Ok(a),Ghost(a.grant@.key()),Ghost(q),Ghost(h));
        return false;
    }
    let value=files::access_result(if j.cancelled {2} else {0},j.write,(j.input,()),j.bytes,j.syscall);
    assert(j.cancelled ==> value.1==Err(1u8));
    let _=dispose::<Request,P,W>(p,Ok(a),Ghost(a.grant@.key()),Ghost(q),Ghost(h));
    files::channel::assign(value,j.early,j.late).is_ok()
}

// Induct over the entire tail, not just one seal/pop. Concurrent owners
// outside this drain retain their obligations rather than disappearing.
fn drain_tail<P,W>(q:&mut VecDeque<Entry<Request,P>>,closed:&mut bool,p:&mut Pool<P,W>,
    Ghost(h):Ghost<History<Request,P>>)->(out:Ghost<History<Request,P>>)
    requires h.valid(old(p),old(q)@),
    ensures *final(closed),final(q)@.len()==0,out@.valid(final(p),final(q)@),
        out@.accepted==h.accepted,out@.head==h.accepted.len(),out@.outside==h.outside,
        out@.returned.len()==h.returned.len()+old(q)@.len(),
        forall|i:int| 0<=i<h.returned.len() ==> #[trigger] out@.returned[i]==h.returned[i],
        forall|i:int| 0<=i<old(q)@.len() ==> #[trigger] out@.returned[h.returned.len()+i]==old(q)@[i].1.grant@.key(),
        final(p).issued@==old(p).issued@,final(p).live@==old(p).live@,same_pool(old(p),final(p)),
        h.outside.is_empty() && old(p).live@@.is_empty() ==> final(p).free==old(p).cap
            && out@.returned.no_duplicates() && out@.returned.len()==old(p).issued@,
    decreases old(q)@.len(),
{
    match dispatch_file(q,closed,true,p,Ghost(h)) {
        Err(_)=>{
            proof { if h.outside.is_empty() && p.live@@.is_empty() { h.drained(p,q@); } }
            Ghost(h)
        },
        Ok((j,a))=>{
            let ghost k=a.grant@.key();
            let _=finish_file(p,j,a,Ghost(q@),Ghost(h.pop()));
            assert(!h.outside.contains(k)) by { assert(old(q)@[0]==h.accepted[h.head as int]); }
            assert(h.pop().give(k).outside =~= h.outside);
            let ghost rest=q@;
            let out=drain_tail(q,closed,p,Ghost(h.pop().give(k)));
            assert forall|i:int| 0<=i<old(q)@.len() implies #[trigger] out@.returned[h.returned.len()+i]==old(q)@[i].1.grant@.key() by {
                if i>0 {
                    assert(rest[i-1]==old(q)@[i]);
                    assert(out@.returned[h.returned.push(k).len()+(i-1)]==rest[i-1].1.grant@.key());
                } else { assert(out@.returned[h.returned.len() as int]==k); }
            }
            out
        },
    }
}
}
