// Each free slot carries the view of its last removal through every
// later mask update. A CAS win imports that view without a caller-supplied
// mask trace, even if a stale candidate happens to match again.
include!("box_reserve.rs");
verus! {
fn issue<T>(a:&PAtomicWeakU8,mut bits:u8,Ghost(word):Ghost<[u8;8]>,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(current):Ghost<u8>)
    ->(out:Result<(u8,Tracked<Reservation>),u8>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,current),0<bits<128,
        a.loc()==old(b).layout.mask,ready(old(b)),packed::repr(current&127,word,old(b).ledger.auth@),
        covered(old(b),old(p).hist().get(last).unwrap().1),
    ensures a.loc()==final(p).loc(),ready(final(b)),final(b).layout==old(b).layout,
        final(b).cells==old(b).cells,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        match out {
            Ok((id,r))=> {
                let left=packed::choice(current).1;
                &&& current==bits && left<128 && current<128 && id==packed::choice(current).0
                &&& frontier(*final(p),base,last+1,left) && prior(*old(p),*final(p),last+1)
                &&& covered(final(b),final(p).hist().get(last+1).unwrap().1)
                &&& reserved(final(b),id,&r@) && r@.event.end==final(vs)@
                &&& packed::repr(left,word,final(b).ledger.auth@)
                &&& isolated(old(b),final(b),id) && old(b).ledger.auth@[id]==Phase::Free
            },
            Err(actual)=>actual!=bits && *final(p)==*old(p) && *final(b)==*old(b),
        },
{
    let (id,left)=packed::candidate(bits).unwrap();
    let tracked rel=ReleaseViewSeen::new();
    let (cas,Tracked(acq),Ghost(op))=queue_atomic!(reserve a,bits,left,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *p)));
    if refresh_word!(bits,cas).is_none() {return Err(bits);}
    let ghost c=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous:bits,next:left,op,order:RESERVE};
    proof {
        extend(c,base,last,current);
        prior_cuts(c);
        assert(bits&127u8==bits) by(bit_vector) requires bits<128u8;
    }
    let _selected=packed::reserve(bits,Ghost(word),Ghost(b.ledger.auth@));
    proof {
        assert(aligned(&b.ledger,b.cells,b.layout,id));
        assert(corresponds(b,id));
        if b.cells.dom().contains(id) {
            ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
            ThreadView::contains_trans(vs@,op.store_message_view,op.load_message_view);
            ThreadView::contains_trans(vs@,op.load_message_view,b.cells[id].last.end);
        }
    }
    let tracked lease=checkout(&mut b.ledger,id,Phase::Reserved);
    proof {
        frame(old(b),b,id);
        retain_free(old(b),b,id,c);
    }
    Ok((id,Tracked(Reservation{lease,event:c})))
}
}
