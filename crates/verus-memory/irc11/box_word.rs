// Concrete weak atomics for the mask. The caller supplies the current
// ledger projection, not the result or history of the RMW.
include!("box_hold.rs");
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
include!("../proofs/support/history_dense.rs");
macro_rules! mask_orders {
    ($swap:ident,$load:ident,$claim:ident,$retire:ident) => {
        verus! {
            const READ:Ordering=Ordering::$load;
            const RESERVE:Ordering=Ordering::$claim;
            const RECLAIM:Ordering=Ordering::$retire;
        }
    }
}
box_orderings!(mask_orders);

verus! {
fn set_bits(a:&PAtomicWeakU8,bits:u8,Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(current):Ghost<u8>)->(out:(u8,Ghost<Rmw<u8>>))
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,current),
    ensures a.loc()==final(p).loc(),frontier(*final(p),base,last+1,current|bits),
        out.0==current,valid(out.1@),out.1@.before==*old(p),out.1@.after==*final(p),
        out.1@.previous==current,out.1@.next==current|bits,out.1@.order==recycle_order(),
        out.1@.start==old(vs)@,out.1@.end==final(vs)@,out.1@.op.load_timestamp==last,
{
    let tracked rel=ReleaseViewSeen::new();
    let (previous,Tracked(acq),Ghost(op))=a.fetch_or(bits,RECLAIM,Tracked(&mut *vs),
        Tracked(rel),Tracked(&mut *p));
    let ghost r=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous,next:previous|bits,op,order:RECLAIM};
    proof {extend(r,base,last,current);}
    (previous,Ghost(r))
}

spec fn covered<T>(b:&Board<T>,v:ThreadView)->bool {
    forall|id:u8| id<7 && #[trigger] b.cells.dom().contains(id)
        && b.ledger.auth@[id]==Phase::Free ==> v.contains(b.cells[id].last.end)
}

proof fn retain_free<T>(a:&Board<T>,b:&Board<T>,id:u8,c:Rmw<u8>)
    requires isolated(a,b,id),valid(c),covered(a,c.op.load_message_view),
        b.ledger.auth@[id]==Phase::Free ==> c.order==recycle_order()
            && c.start.contains(b.cells[id].last.end),
    ensures covered(b,c.op.store_message_view),
{
    ThreadView::contains_strict_contains(c.op.store_message_view,c.op.load_message_view);
    assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
        && b.ledger.auth@[k]==Phase::Free implies c.op.store_message_view.contains(b.cells[k].last.end) by {
        if k!=id {
            assert(stays(a,b,k));
            assert(a.cells.dom().contains(k));
            ThreadView::contains_trans(c.op.store_message_view,c.op.load_message_view,a.cells[k].last.end);
        } else {
            let mid=c.op.intermediate_thread_view;
            ThreadView::contains_strict_contains(c.end,mid);
            ThreadView::contains_trans(c.end,mid,c.start);
            ThreadView::contains_trans(c.op.store_message_view,c.end,c.start);
            ThreadView::contains_trans(c.op.store_message_view,c.start,b.cells[id].last.end);
        }
    }
}

fn restore<T>(a:&PAtomicWeakU8,id:u8,Ghost(word):Ghost<[u8;8]>,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(d):Tracked<Detached<T>>,Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(current):Ghost<u8>)->(out:Tracked<RawBox<T>>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,current),
        a.loc()==old(b).layout.mask,ready(old(b)),detached(old(b),id,&d),
        covered(old(b),old(p).hist().get(last).unwrap().1),
        old(vs)@.contains(d.take.end),packed::repr(current&127,word,old(b).ledger.auth@),
    ensures a.loc()==final(p).loc(),frontier(*final(p),base,last+1,current|(1u8<<id)),
        covered(final(b),final(p).hist().get(last+1).unwrap().1),prior(*old(p),*final(p),last+1),
        ready(final(b)),final(b).layout==old(b).layout,isolated(old(b),final(b),id),
        closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        packed::repr((current|(1u8<<id))&127,word,final(b).ledger.auth@),
        final(b).ledger.auth@[id]==Phase::Free,final(b).cells==old(b).cells,
        out@==d.payload,allocated(d.take.previous,&out@),final(vs)@.contains(d.initialized),
{
    proof {d.lease.agree(&b.ledger.auth);}
    let bitmask=packed::recycle_bit(id,Ghost(current&127),Ghost(word),Ghost(b.ledger.auth@));
    let (mask,Ghost(r))=set_bits(a,bitmask,Tracked(&mut *p),Tracked(&mut *vs),Ghost(base),Ghost(last),Ghost(current));
    proof {
        let after=r.next;
        assert(after & (1u8 << id)!=0u8) by(bit_vector)
            requires after==current | (1u8<<id),id<7;
        assert(current & (1u8 << id)==0u8) by(bit_vector)
            requires (current & 127u8) & (1u8 << id)==0u8,id<7;
    }
    let value=recycle_slot::<T>(mask,id,Ghost(word),Tracked(b),Tracked(d),Ghost(r));
    proof {
        extend(r,base,last,current);
        prior_cuts(r);
        retain_free(old(b),b,id,r);
        let mid=r.op.intermediate_thread_view;
        ThreadView::contains_strict_contains(r.end,mid);
        ThreadView::contains_trans(r.end,mid,r.start);
        ThreadView::contains_trans(vs@,r.start,d.initialized);
    }
    value
}
}
