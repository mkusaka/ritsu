// Execute the inbox return handshake with the production arithmetic
// and iRC11 atomics. Only one scanner ever drains the count.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/runtime/return_handshake.rs");
pub(crate) mod math {
include!("../../ritsu/proofs/returns.rs");
verus! {
pub(super) fn transfer(source:&mut usize,dest:&mut usize)
    requires *old(source)>0,*old(dest)<usize::MAX,
    ensures *final(source)+1==*old(source),*final(dest)==*old(dest)+1,
{
    transfer_live(source,dest);
}
}
}
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
verus! {
struct Returns {
    pending:PAtomicWeakUsize,
    parked_full:PAtomicWeakBool,
}
tracked struct State {
    tracked pt:AtomicPointsTo<usize>,
    tracked gate:AtomicPointsTo<bool>,
    ghost n:usize,
    ghost base:nat,
    ghost last:nat,
    ghost gbase:nat,
    ghost glast:nat,
    ghost flag:bool,
    ghost action:Option<Rmw<bool>>,
}
spec fn inv(cell:&Returns,s:&State)->bool {
    &&& s.pt.loc()==cell.pending.loc() && s.gate.loc()==cell.parked_full.loc()
    &&& frontier(s.gate,s.gbase,s.glast,s.flag)
    &&& frontier(s.pt,s.base,s.last,s.n)
}
spec fn recorded(s:&State,v:ThreadView)->bool {
    &&& s.pt.get_timestamp(v).is_some()
    &&& s.last<=s.pt.get_timestamp(v).unwrap()
}
fn add(cell:&Returns,value:usize,ord:Ordering,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    requires inv(cell,old(s)),old(s).n<usize::MAX,value==1,ord==Ordering::Release,
    ensures inv(cell,final(s)),final(s).gate==old(s).gate,final(s).glast==old(s).glast,final(s).n==old(s).n+1,
        final(s).last==old(s).last+1,recorded(final(s),final(vs)@),final(vs)@.contains(old(vs)@),
        final(s).base==old(s).base,prior(old(s).pt,final(s).pt,final(s).last),
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acq,op)=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(rel)),
        verus_exec_expr!(Tracked(&mut s.pt))],pending.fetch_add(value,ord));
    proof {
        let next=vstd::wrapping::usize_specs::wrapping_add(previous,value);
        let c=Rmw{before:old(s).pt,after:s.pt,previous,next,start:old(vs)@,end:vs@,
            release:rel@,acquire:acq@@,op:op@,order:ord};
        extend(c,s.base,s.last,s.n);
        prior_cuts(c);
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        s.n=next;
        s.last=s.last+1;
    }
}

fn gate(cell:&Returns,value:bool,ord:Ordering,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:bool)
    requires inv(cell,old(s)),ord==Ordering::AcqRel || (!value && ord==Ordering::Release),
    ensures inv(cell,final(s)),final(s).pt==old(s).pt,final(s).n==old(s).n,
        final(s).base==old(s).base,final(s).last==old(s).last,
        final(s).flag==value,final(s).glast==old(s).glast+1,
        recorded(old(s),old(vs)@) ==> recorded(final(s),final(vs)@),
        final(s).gbase==old(s).gbase,out==old(s).flag,final(s).action.is_some(),({
            let c=final(s).action.unwrap();
            &&& valid(c) && c.previous==out && c.next==value && c.order==ord
            &&& c.before==old(s).gate && c.after==final(s).gate
            &&& c.op.load_timestamp+1==final(s).glast
            &&& c.start==old(vs)@ && c.end==final(vs)@
        }),
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acq,op)=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(rel)),
        verus_exec_expr!(Tracked(&mut s.gate))],parked_full.swap(value,ord));
    proof {
        s.action=Some(Rmw{before:old(s).gate,after:s.gate,previous,next:value,start:old(vs)@,end:vs@,
            release:rel@,acquire:acq@@,op:op@,order:ord});
        let c=s.action.unwrap();
        extend(c,s.gbase,s.glast,s.flag);
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        s.pt.get_timestamp_monotonic(c.end,c.start);
        s.flag=value;
        s.glast=s.glast+1;
    }
    previous
}

fn sampled(cell:&Returns,ord:Ordering,Tracked(s):Tracked<&State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(usize,Ghost<nat>))
    requires inv(cell,s),ord==Ordering::Acquire,
    ensures final(vs)@.contains(old(vs)@),recorded(s,old(vs)@) ==> out.0==s.n,
        s.base<=out.1@<=s.last,out.1@==s.last ==> out.0==s.n,
        s.pt.get_timestamp(old(vs)@).is_some() ==> s.pt.get_timestamp(old(vs)@).unwrap()<=out.1@,
        s.pt.get_timestamp(final(vs)@).is_some(),
        out.1@<=s.pt.get_timestamp(final(vs)@).unwrap(),
        s.pt.hist().get(out.1@).is_some(),s.pt.hist().get(out.1@).unwrap().0==out.0,
{
    let (value,_,Ghost(ld))=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(&s.pt))],pending.load(ord));
    assert(s.pt.hist().contains_timestamp(ld.timestamp));
    (value,Ghost(ld.timestamp))
}

// Seeing any positive prefix is sufficient if all later counts through
// the current frontier are positive. This is weaker than seeing the tip.
spec fn excludes_zero(s:&State,v:ThreadView)->bool {
    &&& s.pt.get_timestamp(v).is_some()
    &&& forall|i:nat|s.pt.get_timestamp(v).unwrap()<=i<=s.last ==>
        (#[trigger] s.pt.hist().get(i)).is_some() && s.pt.hist().get(i).unwrap().0>0
}

fn read(cell:&Returns,ord:Ordering,Tracked(s):Tracked<&State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:usize)
    requires inv(cell,s),ord==Ordering::Acquire,
    ensures final(vs)@.contains(old(vs)@),recorded(s,old(vs)@) ==> out==s.n,
        excludes_zero(s,old(vs)@) ==> out>0,
{
    let (value,Ghost(i))=sampled(cell,ord,Tracked(s),Tracked(vs));
    proof {
        if excludes_zero(s,old(vs)@) {
            assert(s.pt.get_timestamp(old(vs)@).unwrap()<=i<=s.last);
            assert(s.pt.hist().get(i).unwrap().0>0);
        }
    }
    value
}

fn collect(cell:&Returns,value:usize,ord:Ordering,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:usize)
    requires inv(cell,old(s)),value==0,ord==Ordering::Acquire,
    ensures inv(cell,final(s)),out==old(s).n,final(s).n==0,final(s).gate==old(s).gate,final(s).glast==old(s).glast,
        final(s).action==old(s).action,recorded(final(s),final(vs)@),
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acq,op)=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(rel)),
        verus_exec_expr!(Tracked(&mut s.pt))],pending.swap(value,ord));
    proof {
        let c=Rmw{before:old(s).pt,after:s.pt,previous,next:value,start:old(vs)@,end:vs@,
            release:rel@,acquire:acq@@,op:op@,order:ord};
        extend(c,s.base,s.last,s.n);
        s.n=value;
        s.last=s.last+1;
    }
    previous
}

}

use math::apply_returns;
macro_rules! checked_return {
    // Keep the timestamp of the production drain's own acquire, without
    // inserting a preliminary read into the admission path.
    ([$cell:ident,$s:ident,$vs:ident,$observed:ident], pending.load($o:expr)) => {{
        $observed=verus_exec_expr!(sampled($cell,$o,Tracked(&*$s),Tracked(&mut *$vs)));
        $observed.0
    }};
    ([$cell:ident,$s:ident,$vs:ident,$observed:ident], pending.swap($v:literal,$o:expr)) => {
        checked_return!([$cell,$s,$vs], pending.swap($v,$o))
    };
    ([$cell:ident,$s:ident,$vs:ident], pending.fetch_add($v:literal,$o:expr)) => {
        verus_exec_expr!(add($cell,$v,$o,Tracked(&mut *$s),Tracked(&mut *$vs)))
    };
    ([$cell:ident,$s:ident,$vs:ident], pending.load($o:expr)) => {
        verus_exec_expr!(read($cell,$o,Tracked(&*$s),Tracked(&mut *$vs)))
    };
    ([$cell:ident,$s:ident,$vs:ident], pending.swap($v:literal,$o:expr)) => {
        verus_exec_expr!(collect($cell,$v,$o,Tracked(&mut *$s),Tracked(&mut *$vs)))
    };
    ([$cell:ident,$s:ident,$vs:ident], parked_full.swap($v:literal,$o:expr)) => {
        verus_exec_expr!(gate($cell,$v,$o,Tracked(&mut *$s),Tracked(&mut *$vs)))
    };
}

verus! {
fn publish(cell:&Returns,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(live):Ghost<nat>)
    ->(wake:bool)
    requires inv(cell,old(s)),old(s).n<live<=usize::MAX,
    ensures inv(cell,final(s)),final(s).n==old(s).n+1,final(s).n<=live,posted(final(s)),recorded(final(s),final(vs)@),
        final(s).base==old(s).base,final(s).last==old(s).last+1,
        prior(old(s).pt,final(s).pt,final(s).last),
        final(s).action.is_some(),({
            let c=final(s).action.unwrap();
            &&& valid(c) && c.order==Ordering::AcqRel && !c.next && wake==c.previous
            &&& c.before==old(s).gate && c.after==final(s).gate && recorded(final(s),c.start)
        }),
{
    let wake=publish_return!(checked_return,[cell,s,vs]);
    proof {
        let c=s.action.unwrap();
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        s.pt.get_timestamp_monotonic(c.end,c.start);
    }
    wake
}

fn drain(cell:&Returns,live:&mut usize,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    requires inv(cell,old(s)),old(s).n<=*old(live),
    ensures inv(cell,final(s)),final(s).n<=*final(live),*final(live)<=*old(live),
        *final(live)+old(s).n==*old(live)+final(s).n,
        recorded(old(s),old(vs)@) ==> final(s).n==0,
        excludes_zero(old(s),old(vs)@) ==> final(s).n==0,
        old(s).n>0 && final(s).n==0 ==> recorded(final(s),final(vs)@),
        final(s).n>0 ==> final(s).pt==old(s).pt && final(s).last==old(s).last,
        final(s).gate==old(s).gate,final(s).glast==old(s).glast,final(s).action==old(s).action,
{
    drain_returns!(checked_return,[cell,s,vs],live);
}

fn scan(cell:&Returns,live:&mut usize,cap:usize,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(ok:bool)
    requires inv(cell,old(s)),old(s).n<=*old(live)<=cap,
    ensures inv(cell,final(s)),final(s).n<=*final(live),ok==(*final(live)<cap),
        *final(live)+old(s).n==*old(live)+final(s).n,
        old(s).n>0 && final(s).n==0 ==> recorded(final(s),final(vs)@),
        final(s).n>0 ==> final(s).pt==old(s).pt && final(s).last==old(s).last,
        !ok ==> final(s).action.is_some() && ({
            let c=final(s).action.unwrap();
            &&& valid(c) && c.order==Ordering::AcqRel && c.next
            &&& c.before==old(s).gate && c.after==final(s).gate
            &&& c.op.load_timestamp+1==final(s).glast
            &&& old(s).n==0 || !recorded(old(s),c.end)
        }),
{
    scan_returns!(checked_return,[cell,s,vs],live,cap,
        verus_exec_expr!(drain(cell,live,Tracked(&mut *s),Tracked(&mut *vs))))
}
}

verus! {
proof fn pair(first:Rmw<bool>,last:Rmw<bool>,base:nat,tip:nat,value:bool)
    requires valid(first),valid(last),frontier(first.before,base,tip,value),
        first.after==last.before,sends(first),receives(last),
    ensures first.next==last.previous,last.end.contains(first.start),
{
    extend(first,base,tip,value);
    extend(last,base,tip+1,first.next);
    link(first,last);
    reveal(linked);
    let q=seq![first,last];
    assert(chain(q,0,1));
    visible(q,0,1);
}

spec fn posted(s:&State)->bool {
    &&& s.n>0 && s.action.is_some()
    &&& valid(s.action.unwrap()) && sends(s.action.unwrap())
    &&& s.action.unwrap().after==s.gate
    &&& recorded(s,s.action.unwrap().start)
    &&& s.action.unwrap().op.load_timestamp+1==s.glast
}

// Exercise both serial orders of the producer and the saturated thief
// using distinct views. The pending word need not initially be empty.
fn race(cell:&Returns,live:&mut usize,cap:usize,Tracked(s):Tracked<&mut State>,
    Tracked(producer):Tracked<&mut ViewSeen>,Tracked(worker):Tracked<&mut ViewSeen>,
    early:bool)
    ->(out:(bool,bool))
    requires inv(cell,old(s)),old(s).n<*old(live)==cap,
    ensures out.0 || out.1,inv(cell,final(s)),final(s).n<=*final(live)<=cap,
        !out.0 ==> posted(final(s)),out.0==(*final(live)<cap),
        *final(live)+old(s).n+1==*old(live)+final(s).n,
{
    if early {
        let wake=publish(cell,Tracked(&mut *s),Tracked(producer),Ghost(cap as nat));
        let ghost pending=*s;
        let ok=scan(cell,live,cap,Tracked(&mut *s),Tracked(worker));
        if !ok {
            proof {
                let first=pending.action.unwrap();
                let last=s.action.unwrap();
                pair(first,last,old(s).gbase,old(s).glast,old(s).flag);
                pending.pt.get_timestamp_monotonic(last.end,first.start);
                assert(recorded(&pending,last.end));
                assert(false);
            }
        }
        (ok,wake)
    } else {
        let ok=scan(cell,live,cap,Tracked(&mut *s),Tracked(worker));
        let ghost parked=*s;
        let wake=publish(cell,Tracked(&mut *s),Tracked(producer),Ghost(*live as nat));
        if !ok {
            proof {pair(parked.action.unwrap(),s.action.unwrap(),old(s).gbase,old(s).glast,old(s).flag);}
            assert(wake);
        }
        (ok,wake)
    }
}
}

// Pause the publisher between its increment and its exchange. The
// scanner may miss the increment because the gate has not carried it
// yet. In that case the delayed exchange must take the wake obligation.
macro_rules! interrupted {
    ([$cell:ident,$s:ident,$vs:ident,$worker:ident,$live:ident,$cap:ident,$ok:ident,$armed:ident],
        pending.fetch_add($v:literal,$o:expr)) => {
        verus_exec_expr!({
            add($cell,$v,$o,Tracked(&mut *$s),Tracked(&mut *$vs));
            $ok=scan($cell,$live,$cap,Tracked(&mut *$s),Tracked($worker));
            proof {$armed=*$s;}
        })
    };
    ([$cell:ident,$s:ident,$vs:ident,$worker:ident,$live:ident,$cap:ident,$ok:ident,$armed:ident],
        parked_full.swap($v:literal,$o:expr)) => {
        verus_exec_expr!(gate($cell,$v,$o,Tracked(&mut *$s),Tracked(&mut *$vs)))
    };
}

verus! {
fn interrupted_publish(cell:&Returns,live:&mut usize,cap:usize,Tracked(s):Tracked<&mut State>,
    Tracked(producer):Tracked<&mut ViewSeen>,Tracked(worker):Tracked<&mut ViewSeen>)
    ->(out:(bool,bool))
    requires inv(cell,old(s)),old(s).n<*old(live)==cap,
    ensures out.0 || out.1,inv(cell,final(s)),final(s).n<=*final(live)<=cap,
        !out.0 ==> posted(final(s)),out.0==(*final(live)<cap),
        *final(live)+old(s).n+1==*old(live)+final(s).n,
{
    let ok;
    let ghost armed;
    let wake=publish_return!(interrupted,[cell,s,producer,worker,live,cap,ok,armed]);
    if !ok {
        proof {pair(armed.action.unwrap(),s.action.unwrap(),old(s).gbase,old(s).glast,old(s).flag);}
        assert(wake);
    }
    (ok,wake)
}
}

verus! {
// The publisher owes a wake. Once the worker gets its next turn, the
// gate and count are sufficient, even if its preliminary load is stale.
fn service(cell:&Returns,live:&mut usize,Tracked(s):Tracked<&mut State>,Tracked(worker):Tracked<&mut ViewSeen>)
    requires inv(cell,old(s)),posted(old(s)),old(s).n==1,*old(live)==1,
    ensures inv(cell,final(s)),final(s).n==0,*final(live)==0,recorded(final(s),final(worker)@),
{
    let ok=scan(cell,live,1,Tracked(&mut *s),Tracked(worker));
    if !ok {
        proof {
            let first=old(s).action.unwrap();
            let last=s.action.unwrap();
            extend(last,old(s).gbase,old(s).glast,old(s).flag);
            reveal(linked);
            let q=seq![first,last];
            assert(chain(q,0,1));
            visible(q,0,1);
            old(s).pt.get_timestamp_monotonic(last.end,first.start);
            assert(recorded(old(s),last.end));
            assert(false);
        }
    }
}

// Exercise arbitrary finite repetitions without assuming a fresh gate
// on each round. A notification grants another serial scanner turn.
fn repeat(schedule:Vec<u8>) {
    let (pending,Tracked(pt),_,Ghost(base))=PAtomicWeakUsize::new(0);
    let (parked_full,Tracked(gate),_,Ghost(gbase))=PAtomicWeakBool::new(false);
    let cell=Returns{pending,parked_full};
    let tracked mut s=State{pt,gate,n:0,base,last:base,gbase,glast:gbase,flag:false,action:None};
    let tracked mut worker=ViewSeen::new();
    let mut i=0usize;
    while i<schedule.len()
        invariant i<=schedule.len(),inv(&cell,&s),s.n==0,
        decreases schedule.len()-i,
    {
        let tracked mut producer=ViewSeen::new();
        let mut live=1usize;
        let order=schedule[i];
        let (ok,wake)=if order==0 {
            interrupted_publish(&cell,&mut live,1,Tracked(&mut s),Tracked(&mut producer),Tracked(&mut worker))
        } else {
            race(&cell,&mut live,1,Tracked(&mut s),Tracked(&mut producer),Tracked(&mut worker),order==1)
        };
        if !ok {
            assert(wake);
            service(&cell,&mut live,Tracked(&mut s),Tracked(&mut worker));
        }
        assert(live==0);
        i+=1;
    }
}
}

verus! {
fn observed_drain(cell:&Returns,live:&mut usize,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    -> (out:(usize,Ghost<nat>))
    requires inv(cell,old(s)),old(s).n<=*old(live),
    ensures inv(cell,final(s)),old(s).base<=out.1@<=old(s).last,
        old(s).pt.get_timestamp(old(vs)@).is_some() ==>
            old(s).pt.get_timestamp(old(vs)@).unwrap()<=out.1@,
        old(s).pt.hist().get(out.1@).is_some(),old(s).pt.hist().get(out.1@).unwrap().0==out.0,
        out.0==0 ==> *final(live)==*old(live) && final(s).n==old(s).n,
        out.0>0 ==> *final(live)+old(s).n==*old(live) && final(s).n==0,
{
    let observed:(usize,Ghost<nat>);
    drain_returns!(checked_return,[cell,s,vs,observed],live);
    observed
}
}

// A burst of publications from distinct producer views with no drain.
// The chosen credit may be anywhere in the burst.
verus! {
spec fn counted_at(p:AtomicPointsTo<usize>,base:nat,t:nat)->bool {
    p.hist().get(t).is_some() && p.hist().get(t).unwrap().0==t-base
}

#[verifier::spinoff_prover]
pub(crate) fn publication_sample(total:usize,selected:usize,prior_rounds:usize,cap:usize,recheck:bool)
        ->(out:(usize,Ghost<nat>,Ghost<nat>,usize,bool))
    requires 0<selected<=total<=cap,
    ensures out.0<=total,(out.1@>=out.2@) == (out.0>=selected),
        out.4==(out.0>0),out.4 ==> out.3+total==cap+1,!out.4 ==> out.3==cap,
{
    let (pending,Tracked(pt),_,Ghost(base))=PAtomicWeakUsize::new(0);
    let (parked_full,Tracked(gate),_,Ghost(gbase))=PAtomicWeakBool::new(false);
    let cell=Returns{pending,parked_full};
    let tracked mut s=State{pt,gate,n:0,base,last:base,gbase,glast:gbase,flag:false,action:None};
    let tracked mut worker=ViewSeen::new();
    // The inbox holder has already drained any number of earlier
    // full-to-vacant cycles. Reuse both physical atomics and its view.
    let mut completed=0usize;
    while completed<prior_rounds
        invariant completed<=prior_rounds,inv(&cell,&s),s.n==0,
            s.last==s.base || recorded(&s,worker@),
        decreases prior_rounds-completed,
    {
        let tracked mut prior_publisher=ViewSeen::new();
        let mut prior_live=1usize;
        let wake=publish(&cell,Tracked(&mut s),Tracked(&mut prior_publisher),Ghost(1nat));
        service(&cell,&mut prior_live,Tracked(&mut s),Tracked(&mut worker));
        completed+=1;
    }
    let ghost epoch=s.last;
    let mut sent=0usize;
    assert(inv(&cell,&s));
    assert(counted_at(s.pt,epoch,epoch));
    while sent<total
        invariant sent<=total,inv(&cell,&s),s.base==epoch || (s.pt.get_timestamp(worker@).is_some()
                && s.pt.get_timestamp(worker@).unwrap()>=epoch),s.n==sent,s.last==epoch+sent,
            forall|t:nat|epoch<=t<=s.last ==> #[trigger] counted_at(s.pt,epoch,t),
        decreases total-sent,
    {
        let ghost previous=s.pt;
        let tracked mut publisher=ViewSeen::new();
        let notified=publish(&cell,Tracked(&mut s),Tracked(&mut publisher),Ghost(total as nat));
        sent+=1;
        proof {
            s.pt.get_timestamp_loc(previous,worker@);
            assert forall|t:nat|epoch<=t<=s.last implies #[trigger] counted_at(s.pt,epoch,t) by {
                if t<s.last {
                    assert(counted_at(previous,epoch,t));
                    assert(s.pt.hist().get(t)==previous.hist().get(t));
                } else {
                    assert(t==s.last);
                    assert(s.pt.hist().get(t).unwrap().0==s.n);
                }
            }
        }
    }
    let mut live=cap;
    let ghost before=s.pt;
    let (value,stamp)=if recheck {
        sampled(&cell,Ordering::Acquire,Tracked(&s),Tracked(&mut worker))
    } else {
        observed_drain(&cell,&mut live,Tracked(&mut s),Tracked(&mut worker))
    };
    assert(stamp@>=epoch);
    assert(counted_at(before,epoch,stamp@));
    if recheck && value>0 {
        proof {
            assert(stamp@>epoch);
            assert forall|t:nat|s.pt.get_timestamp(worker@).unwrap()<=t<=s.last implies
                (#[trigger] s.pt.hist().get(t)).is_some() && s.pt.hist().get(t).unwrap().0>0 by {
                assert(epoch<t);
                assert(counted_at(s.pt,epoch,t));
            }
            assert(excludes_zero(&s,worker@));
        }
        drain(&cell,&mut live,Tracked(&mut s),Tracked(&mut worker));
        assert(s.n==0 && live+total==cap);
    }
    let admitted=live!=cap;
    if admitted && (!cfg!(skip_refill_control) || total==cap) {
        math::admit_live(&mut live);
    }
    (value,stamp,Ghost((epoch+selected) as nat),live,admitted)
}
}
