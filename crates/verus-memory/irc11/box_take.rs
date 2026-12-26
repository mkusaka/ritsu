// The successful RMW identifies a current occurrence. The speculative
// bytes carry no rights even when they originated in an older cycle.
include!("box_fifo.rs");
verus! {
spec fn won_claim(c:Rmw<u64>,v:ThreadView,p:AtomicPointsTo<u64>,last:nat)->bool {
    c.end==v && c.after==p && c.op.load_timestamp==last
}

spec fn popped_header(before:[u8;8],after:[u8;8])->bool {
    (before[7]>=8)==(after[7]>=8) && after[7]+1==before[7]
}

spec fn selected_cell<T>(a:&Board<T>,b:&Board<T>,id:u8)->bool {
    isolated(a,b,id) && a.ledger.auth@[id]==Phase::Published
        && closing_action(a.ledger.auth@,b.ledger.auth@,Some(id))
}

fn take<T>(a:&PAtomicWeakU64,before:[u8;8],peer:bool,oldest:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(bits):Ghost<u8>,Ghost(head):Ghost<u64>)
    ->(out:Result<Option<([u8;8],u8,Tracked<Lease>)>,u64>)
    requires a.loc()==old(p).loc(),frontier(*old(p),base,last,head),packed::snapshot(before),
        a.loc()==old(b).layout.fifo,ready(old(b)),available(old(b),old(p).hist().get(last).unwrap().1),
        head==spec_u64_from_le_bytes(before@) ==> packed::repr(bits,before,old(b).ledger.auth@),
    ensures a.loc()==final(p).loc(),ready(final(b)),final(b).layout==old(b).layout,
        final(b).cells==old(b).cells,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        match out {
            Ok(Some((after,id,r)))=> {
                &&& head==spec_u64_from_le_bytes(before@) && popped_header(before,after)
                &&& advances(*old(p),*final(p),base,last+1,after)
                &&& available(final(b),final(p).hist().get(last+1).unwrap().1)
                &&& held(&final(b).ledger,&r@,id,Phase::Claimed)
                &&& packed::repr(bits,after,final(b).ledger.auth@)
                &&& selected_cell(old(b),final(b),id)
                &&& peer ==> packed::movable(before,oldest,id)
                &&& match final(b).edges[id] {
                    Edge::Taking(c)=>won_claim(c,final(vs)@,*final(p),last),
                    _=>false,
                }
            },
            Ok(None)=>packed::idle(before,peer) && *final(p)==*old(p) && *final(b)==*old(b),
            Err(actual)=>actual!=spec_u64_from_le_bytes(before@)
                && *final(p)==*old(p) && *final(b)==*old(b),
        },
{
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let (after,result,next)=packed::preview(before,peer,oldest);
    let Some(id)=result else {return Ok(None);};
    let trial=attempt(a,current,next,Tracked(&mut *p),Tracked(&mut *vs),Ghost(base),Ghost(last),Ghost(head));
    let Ghost(c)=match trial {
        Ok(event)=>event,
        Err(actual)=>return Err(actual),
    };
    proof {
        extend(c,base,last,head);
        prior_cuts(c);
        packed::confirm(before,after,id,bits,b.ledger.auth@);
        assert(aligned(&b.ledger,b.cells,b.layout,id));
    }
    let tracked token=checkout(&mut b.ledger,id,Phase::Claimed);
    proof {
        b.edges=b.edges.insert(id,Edge::Taking(c));
        assert forall|k:u8|k<7 && k!=id implies #[trigger] stays(old(b),b,k) by {}
        carry_tickets(old(b),b,id,c);
        frame(old(b),b,id);
    }
    Ok(Some((after,id,Tracked(token))))
}
}
