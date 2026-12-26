// Shared free-mask orderings and returning RMW.
macro_rules! mask_orders {
    ($swap:ident,$load:ident,$claim:ident,$retire:ident) => {
        verus! {
            const MASK_READ:Ordering=Ordering::$load;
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
    let (previous,Tracked(acq),Ghost(op))=queue_atomic!(release a,bits,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *p)));
    let ghost r=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous,next:previous|bits,op,order:RECLAIM};
    proof {extend(r,base,last,current);}
    (previous,Ghost(r))
}

}
