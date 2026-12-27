// A read-only projection for a nonspurious miss. A matching
// observation cannot replace the real CAS in slab_node.
include!("slab_node.rs");

mod observation {
include!("retry.rs");
include!("../proofs/support/failed_load.rs");
use vstd::thread_view::ViewSeen;
use super::{READ,down};
verus! {
pub(super) fn sample(counter:&PAtomicWeakUsize,mut expected:usize,
    Tracked(points):Tracked<&AtomicPointsTo<usize>>,Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(usize,Ghost<nat>))
    requires counter.loc()==points.loc(),expected>0,
    ensures final(view)@.contains(old(view)@),
        points.hist().contains_timestamp(out.1@),
        points.hist().get(out.1@).unwrap().0==out.0,
{
    let (actual,Tracked(acq),Ghost(ld))=counter.load(READ,Tracked(&mut *view),Tracked(points));
    let ghost event=read_cut(*points,expected,actual,old(view)@,view@,acq@,ld,READ);
    if actual!=expected {
        assert(retry::missed(event));
        proof {excludes_expected(event);}
        let rejected:Result<usize,usize>=Err(actual);
        let attempt=group_update!(expected,down,_next,rejected);
        let result=refresh_word!(expected,attempt.unwrap());
        assert(result.is_none() && expected==actual);
    }
    (expected,Ghost(ld.timestamp))
}
}

}

verus! {
#[verifier::spinoff_prover]
fn after_read<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    ticket:Tracked<Group>,Tracked(view):Tracked<&mut ViewSeen>,key:Key,expected:usize)
    ->(out:(usize,Ghost<nat>,Result<Option<Key>,Tracked<Group>>))
    requires linked(p,s),owns(s,owner),live(s,old(g)),held(old(g),&ticket@),
        key==old(g).key,expected>0,
    ensures live(s,final(g)),final(view)@.contains(old(view)@),
        old(g).count.hist().get(out.1@).unwrap().0==out.0,out.0>0,
        old(g).base<=out.1@<=old(g).last,final(g).key==key,
        final(g).auth.id()==old(g).auth.id(),
        match out.2 {
            Err(right)=>right==ticket && *final(g)==*old(g),
            Ok(removed)=>out.0==expected && expected==old(g).n && final(g).n+1==old(g).n
                && final(g).auth@==old(g).auth@.remove(ticket@.key())
                && removed==if final(g).n==0 {Some(key)} else {None},
        },
{
    proof {
        owner.agree(&s.credit);
        ticket.borrow().agree(&g.auth);
        assert(g.auth@.dom().contains(ticket@.key()));
        assert(g.auth@.dom().len()>0);
    }
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(owner))]);
    let (actual,time)=observation::sample(&node.count,expected,Tracked(&g.count),Tracked(&mut *view));
    assert(g.base<=time@<=g.last);
    assert(actual>0);
    if actual!=expected {return (actual,time,Err(ticket));}
    let ghost before=view@;
    let result=debit(p,Tracked(s),Tracked(owner),Tracked(&mut *g),ticket,Tracked(&mut *view),key,actual);
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (actual,time,result)
}
}
