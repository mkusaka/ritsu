// Execute the inbox return handshake with the production arithmetic
// and iRC11 atomics. Only one scanner ever drains the count.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/runtime/return_handshake.rs");
mod math {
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
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,acq,op)=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(rel)),
        verus_exec_expr!(Tracked(&mut s.pt))],pending.fetch_add(value,ord));
    proof {
        let next=vstd::wrapping::usize_specs::wrapping_add(previous,value);
        let c=Rmw{before:old(s).pt,after:s.pt,previous,next,start:old(vs)@,end:vs@,
            release:rel@,acquire:acq@@,op:op@,order:ord};
        extend(c,s.base,s.last,s.n);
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
        final(s).last==old(s).last,final(s).flag==value,final(s).glast==old(s).glast+1,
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
        extend(s.action.unwrap(),s.gbase,s.glast,s.flag);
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
{
    let (value,_,Ghost(ld))=return_atomic!([cell,verus_exec_expr!(Tracked(vs)),verus_exec_expr!(Tracked(&s.pt))],pending.load(ord));
    assert(s.pt.hist().contains_timestamp(ld.timestamp));
    (value,Ghost(ld.timestamp))
}

fn read(cell:&Returns,ord:Ordering,Tracked(s):Tracked<&State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:usize)
    requires inv(cell,s),ord==Ordering::Acquire,
    ensures final(vs)@.contains(old(vs)@),recorded(s,old(vs)@) ==> out==s.n,
{
    sampled(cell,ord,Tracked(s),Tracked(vs)).0
}

fn collect(cell:&Returns,value:usize,ord:Ordering,Tracked(s):Tracked<&mut State>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:usize)
    requires inv(cell,old(s)),value==0,ord==Ordering::Acquire,
    ensures inv(cell,final(s)),out==old(s).n,final(s).n==0,final(s).gate==old(s).gate,final(s).glast==old(s).glast,
        final(s).action==old(s).action,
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
    ensures inv(cell,final(s)),final(s).n==0,*final(live)==0,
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

// One release and a scan with no intervening pending update. Expose
// the timestamp read by the same helper used in the drain path.
verus! {
pub(crate) fn publication_sample()->(out:(usize,Ghost<nat>,Ghost<nat>))
    ensures out.1@<=out.2@,out.1@==out.2@ ==> out.0==1,
{
    let (pending,Tracked(pt),_,Ghost(base))=PAtomicWeakUsize::new(0);
    let (parked_full,Tracked(gate),_,Ghost(gbase))=PAtomicWeakBool::new(false);
    let cell=Returns{pending,parked_full};
    let tracked mut s=State{pt,gate,n:0,base,last:base,gbase,glast:gbase,flag:false,action:None};
    let tracked mut worker=ViewSeen::new();
    let tracked mut publisher=ViewSeen::new();
    let notified=publish(&cell,Tracked(&mut s),Tracked(&mut publisher),Ghost(1nat));
    let (value,stamp)=sampled(&cell,Ordering::Acquire,Tracked(&s),Tracked(&mut worker));
    (value,stamp,Ghost(s.last))
}
}
