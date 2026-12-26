// The public CAS can start from any view. Every nonfinal EMPTY/FULL
// timestamp has a successor, so a successful RMW cannot read an old
// available tag even when a release store left timestamp gaps.
include!("inline_phase.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
use vstd::cell::pcell::{PCell,PointsTo};
verus! {
struct Slot<T> {
    state:PAtomicWeakU8,
    data:PCell<Option<T>>,
}
tracked struct Right<T> {
    tracked state:AtomicPointsTo<u8>,
    tracked data:PointsTo<Option<T>>,
    ghost last:nat,
    ghost view:ThreadView,
}
spec fn guarded(p:AtomicPointsTo<u8>,last:nat)->bool {
    forall|i:nat| i<last && (#[trigger] p.hist().get(i)).is_some()
        && p.hist().get(i).unwrap().0!=2 ==> p.hist().contains_timestamp(i+1)
}
spec fn owns<T>(q:&Slot<T>,r:&Right<T>)->bool {
    &&& q.state.loc()==r.state.loc() && q.data.id()==r.data.id()
    &&& r.state.hist().is_max_timestamp(r.last)
    &&& guarded(r.state,r.last)
    &&& r.state.hist().get(r.last)==Some((orders::state(r.data.value().is_some()).1,r.view))
    &&& r.state.get_timestamp(r.view).is_some() && r.state.get_timestamp(r.view).unwrap()>=r.last
}
fn slot<T>()->(out:(Slot<T>,Tracked<Right<T>>,Tracked<ViewSeen>))
    ensures owns(&out.0,&out.1@),out.1@.data.value().is_none(),out.2@@==out.1@.view,
{
    let (state,Tracked(s),Tracked(v),Ghost(t))=PAtomicWeakU8::new(0);
    let (data,Tracked(d))=PCell::new(None);
    proof {
        orders::state_pair(false);
        assert forall|i:nat| i<t && (#[trigger] s.hist().get(i)).is_some() &&
            s.hist().get(i).unwrap().0!=2 implies s.hist().contains_timestamp(i+1) by {
            history_get_contains_timestamp(s.hist(),i);
        }
    }
    (Slot{state,data},Tracked(Right{state:s,data:d,last:t,view:v@}),Tracked(v))
}
proof fn latest_claim(c:Rmw<u8>,t:nat,v:ThreadView)
    requires valid(c),c.order==orders::win(),c.before.hist().is_max_timestamp(t),
        c.before.hist().get(t).unwrap().1==v,guarded(c.before,t),c.previous<2,
    ensures c.op.load_timestamp==t,c.end.contains(v),
{
    let i=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(i));
    assert(!c.before.hist().contains_timestamp(i+1));
    assert(c.before.hist().get(i)==Some((c.previous,c.op.load_message_view)));
    assert(i==t);
    ThreadView::contains_strict_contains(c.op.store_message_view,c.op.load_message_view);
    ThreadView::contains_trans(c.end,c.op.store_message_view,v);
}

// While the winner owns BUSY, a rival can observe any older available
// byte, but no such timestamp admits a new successful update. Failed
// probes leave the exact same history for the next rival.
spec fn excludes(p:AtomicPointsTo<u8>)->bool {
    forall|other:Rmw<u8>| #[trigger] valid(other) && other.before==p ==> other.previous>=2
}

proof fn exclusive(c:Rmw<u8>,t:nat)
    requires valid(c),c.op.load_timestamp==t,c.next==2,
        c.before.hist().is_max_timestamp(t),guarded(c.before,t),
    ensures excludes(c.after),
{
    latest(c.before,c.after,t,t+1,c.next,c.op.store_message_view);
    assert forall|other:Rmw<u8>| #[trigger] valid(other) && other.before==c.after
        implies other.previous>=2 by {
        let i=other.op.load_timestamp;
        assert(c.after.hist().contains_timestamp(i));
        assert(c.after.hist().get(i)==Some((other.previous,other.op.load_message_view)));
        assert(!c.after.hist().contains_timestamp(i+1));
        if i==t+1 {
            assert(other.previous==2);
        } else {
            assert(i<t);
            assert(c.before.hist().get(i)==c.after.hist().get(i));
            if other.previous<2 {
                assert(c.before.hist().contains_timestamp(i+1));
                assert(false);
            }
        }
    }
}

// Projection of replace_cell. The claim must cover the cell at the
// instant of the move. Its return carries no loan into that cell.
fn move_claimed<T>(slot:&Slot<T>,next:Option<T>,Tracked(data):Tracked<&mut PointsTo<Option<T>>>,
    Ghost(c):Ghost<Rmw<u8>>,Ghost(previous):Ghost<ThreadView>)->(out:Option<T>)
    requires old(data).id()==slot.data.id(),c.after.loc()==slot.state.loc(),
        valid(c),c.next==2,excludes(c.after),c.end.contains(previous),
        old(data).value().is_some()!=next.is_some(),
        c.previous==orders::state(next.is_some()).0,
    ensures final(data).id()==old(data).id(),out==*old(data).value(),
        *final(data).value()==next,out.is_some()!=next.is_some(),
{
    slot.data.replace(Tracked(data),next)
}

proof fn advanced(c:Rmw<u8>,tag:Publish,t:nat,v:ThreadView)
    requires valid(c),c.order==orders::win(),c.before.hist().is_max_timestamp(t),
        c.before.hist().get(t).unwrap().1==v,guarded(c.before,t),c.previous<2,c.next==2,
        tag.before==c.after,tag.start==c.end,committed(tag),
    ensures c.before.hist().value(t)==c.previous,tag.after.hist().is_max_timestamp(tag.time),tag.time>=t+2,
        tag.end.contains(c.start),tag.end.contains(v),tag.end==tag.msg,
        guarded(tag.after,tag.time),
        tag.after.get_timestamp(tag.end).is_some(),tag.after.get_timestamp(tag.end).unwrap()>=tag.time,
{
    latest_claim(c,t,v);
    latest(c.before,c.after,t,t+1,c.next,c.op.store_message_view);
    latest(tag.before,tag.after,t+1,tag.time,tag.value,tag.msg);
    ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
    ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
    ThreadView::contains_strict_contains(tag.end,tag.start);
    ThreadView::contains_trans(tag.end,c.end,c.start);
    ThreadView::contains_trans(tag.end,c.end,v);
    assert forall|i:nat| i<tag.time && (#[trigger] tag.after.hist().get(i)).is_some() &&
        tag.after.hist().get(i).unwrap().0!=2 implies tag.after.hist().contains_timestamp(i+1) by {
        assert(c.after.hist().get(i)==tag.after.hist().get(i));
        history_get_contains_timestamp(c.after.hist(),i);
        if i==t+1 {assert(c.after.hist().get(i).unwrap().0==2);}
        assert(i<=t);
        assert(c.before.hist().get(i)==c.after.hist().get(i));
        if i<t {assert(c.before.hist().contains_timestamp(i+1));}
        assert(c.after.hist().contains_timestamp(i+1));
    }
}
}
include!("../src/atomic_slot_steps.rs");
macro_rules! slot_client {
    ($empty:item $full:item $busy:item
    fn exchange(&$this:ident,$next:ident:Option<T>)->Result<Option<T>,Option<T>> {
        let ($expected:ident,$after:ident)=$choice:expr;
        let $claim:ident=$a:ident.state.compare_exchange($before:ident,BUSY,Ordering::$win:ident,Ordering::$miss:ident);
        if $failed:ident.is_err(){return Err($reject:ident);}
        let $prior:ident=unsafe { replace_cell(&$p:ident.data,$value:ident) };
        $release:ident.state.store($state:ident,Ordering::$order:ident);
        Ok($result:ident)
    }) => {
        verus! {
            $empty $full $busy
            impl<T> Slot<T> {
                fn execute(&$this,$next:Option<T>,Tracked(r):Tracked<&mut Right<T>>,
                    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<T>,Option<T>>)
                    requires owns($this,old(r)),
                    ensures owns($this,final(r)),final(vs)@.contains(old(vs)@),
                        match out {
                            Ok(x)=>x.is_some()!=$next.is_some() && x==*old(r).data.value() && *final(r).data.value()==$next
                                && final(r).last>=old(r).last+2 && final(r).view==final(vs)@ && final(vs)@.contains(old(r).view),
                            Err(x)=>x==$next && *final(r)==*old(r),
                        },
                {
                    let ($expected,$after)=$choice;
                    let tracked rel=ReleaseViewSeen::new();
                    let ($claim,Tracked(acq),Ghost(op))=$a.state.compare_exchange($before,BUSY,
                        Ordering::$win,Ordering::$miss,Tracked(&mut *vs),Tracked(rel),Tracked(&mut r.state));
                    if $failed.is_err(){return Err($reject);}
                    let ghost c=Rmw{before:old(r).state,after:r.state,previous:$before,next:BUSY,
                        start:old(vs)@,end:vs@,release:rel@,acquire:acq@,op,order:Ordering::$win};
                    proof {
                        latest_claim(c,r.last,r.view);
                        exclusive(c,r.last);
                        orders::state_pair($next.is_some());
                        orders::state_pair(old(r).data.value().is_some());
                        assert(c.before.hist().get(r.last).unwrap().0==c.previous);
                    }
                    let $prior=move_claimed($p,$value,Tracked(&mut r.data),Ghost(c),Ghost(r.view));
                    let Ghost(st)=$release.state.store($state,Ordering::$order,Tracked(&mut *vs),
                        Tracked(rel),Tracked(&mut r.state));
                    proof {
                        orders::state_pair($next.is_some());
                        orders::state_pair(old(r).data.value().is_some());
                        let tag=Publish{before:c.after,after:r.state,start:c.end,end:vs@,release:rel@,
                            time:st.timestamp,msg:st.message_view,value:$state};
                        advanced(c,tag,r.last,r.view);
                        r.last=st.timestamp;
                        r.view=vs@;
                    }
                    Ok($result)
                }
            }
        }
    };
}
atomic_slot_steps!(slot_client);

verus! {
// This separate relation uses the actual observed Err value. The
// executable weak CAS wrapper currently relates failure to expected.
proof fn no_actual_miss<T>(q:&Slot<T>,r:&Right<T>,a:retry::Attempt<u8>,push:bool)
    requires owns(q,r),r.data.value().is_some()!=push,a.start.contains(r.view),
        a.points==r.state,a.expected==orders::state(push).0,a.order==orders::miss(),
    ensures !retry::missed(a),
{
    if retry::missed(a) {
        r.state.get_timestamp_monotonic(a.start,r.view);
        assert(r.state.hist().contains_timestamp(a.op.load_timestamp));
        assert(a.op.load_timestamp==r.last);
        orders::dual(push);
        assert(a.actual==a.expected);
    }
}
}
