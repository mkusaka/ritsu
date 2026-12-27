// A read-only projection for a nonspurious miss. A matching
// observation cannot replace the real CAS in slab_node.
include!("slab_claim.rs");

mod observation {
include!("retry.rs");
include!("../proofs/support/failed_load.rs");
use vstd::thread_view::ViewSeen;
use super::{READ,down,increment};
verus! {
pub(super) fn sample(counter:&PAtomicWeakUsize,mut expected:usize,retain:bool,
    Tracked(points):Tracked<&AtomicPointsTo<usize>>,Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(usize,Ghost<nat>))
    requires counter.loc()==points.loc(),expected>0,retain ==> expected<usize::MAX,
    ensures final(view)@.contains(old(view)@),
        points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=out.1@,
        points.get_timestamp(final(view)@).is_some(),points.get_timestamp(final(view)@).unwrap()>=out.1@,
        points.hist().contains_timestamp(out.1@),points.hist().get(out.1@).is_some(),
        points.hist().get(out.1@).unwrap().0==out.0,
{
    let (actual,Tracked(acq),Ghost(ld))=counter.load(READ,Tracked(&mut *view),Tracked(points));
    let ghost event=read_cut(*points,expected,actual,old(view)@,view@,acq@,ld,READ);
    if actual!=expected {
        assert(retry::missed(event));
        proof {excludes_expected(event);}
        let rejected:Result<usize,usize>=Err(actual);
        let attempt=if retain {
            group_update!(expected,increment,_next,rejected)
        } else {
            group_update!(expected,down,_next,rejected)
        };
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
    let (actual,time)=observation::sample(&node.count,expected,false,Tracked(&g.count),Tracked(&mut *view));
    assert(g.base<=time@<=g.last);
    assert(actual>0);
    if actual!=expected {return (actual,time,Err(ticket));}
    let ghost before=view@;
    let result=debit(p,Tracked(s),Tracked(owner),Tracked(&mut *g),ticket,Tracked(&mut *view),key,actual);
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (actual,time,result)
}
}

verus! {
#[verifier::spinoff_prover]
fn retry_claim<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    fresh:Tracked<Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,expected:usize)
    ->(out:(Tracked<Share<Node<T>>>,Option<Tracked<Group>>,usize))
    requires linked(p,s),owns(s,&fresh@),live(s,old(g)),admission(old(g)),
        old(g).n<s.n,!old(g).auth@.dom().contains(id),0<expected<usize::MAX,
    ensures live(s,final(g)),admission(final(g)),final(g).n<=s.n,
        out.0==fresh,out.2>0,final(view)@.contains(old(view)@),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        match out.1 {
            None=>*final(g)==*old(g),
            Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 && out.2==expected
                && expected==old(g).n && final(g).n==old(g).n+1
                && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    proof {fresh.borrow().agree(&s.credit);}
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(fresh.borrow()))]);
    let (actual,time)=observation::sample(&node.count,expected,true,Tracked(&g.count),Tracked(&mut *view));
    assert(g.auth@.dom().len()>0);
    assert(g.base<=time@<=g.last);
    assert(actual>0);
    if actual!=expected {return (fresh,None,actual);}
    let ghost before=view@;
    let result=claim(p,Tracked(s),Tracked(fresh.borrow()),Tracked(&mut *g),Tracked(&mut *view),actual,Ghost(id));
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (fresh,result,actual)
}
}

verus! {
#[verifier::spinoff_prover]
fn acquire_and_refresh<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<&mut Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize)
    ->(out:Option<(Tracked<Share<Node<T>>>,Option<Tracked<Group>>)>)
    requires linked(p,old(s)),owns(old(s),entry),live(old(s),old(g)),
        admission(old(g)),!old(g).auth@.dom().contains(id),old(g).n<=old(s).n,
        0<candidate<usize::MAX,
    ensures linked(p,final(s)),owns(final(s),entry),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        live(final(s),final(g)),admission(final(g)),final(g).n<=final(s).n,
        retired ==> out.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(vs)@.contains(old(vs)@),
        match out {
            None=>*final(g)==*old(g) && final(s).n==old(s).n,
            Some(pair)=>owns(final(s),&pair.0@) && final(s).n==old(s).n+1 &&
                match pair.1 {
                    None=>*final(g)==*old(g) && final(g).n<final(s).n,
                    Some(t)=>held(final(g),&t@) && t@.key()==id && id!=0 &&
                        final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
                },
        },
{
    let start=acquire(p,retired,Tracked(&mut *s),Tracked(entry),Tracked(&mut *g),
        Tracked(&mut *vs),Ghost(id));
    let Some((fresh,logical))=start else {return None;};
    if logical.is_some() {return Some((fresh,logical));}
    let ghost middle=vs@;
    let (survivor,grant,_)=retry_claim(p,Tracked(&*s),fresh,Tracked(&mut *g),
        Tracked(&mut *vs),Ghost(id),candidate);
    proof {ThreadView::contains_trans(vs@,middle,old(vs)@);}
    Some((survivor,grant))
}
}

verus! {
#[verifier::spinoff_prover]
fn stable_read(counter:&PAtomicWeakUsize,Tracked(points):Tracked<&AtomicPointsTo<usize>>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(n):Ghost<usize>)
    ->(out:(usize,Ghost<nat>,Ghost<nat>,Ghost<nat>))
    requires counter.loc()==points.loc(),dense(*points,base,last,n),n>0,
    ensures out.0>0,base<=out.1@,out.1@+out.3@<=out.2@<=last,
        points.hist().get(out.2@).unwrap().0==out.0,
        points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=out.1@,
        final(view)@.contains(old(view)@),
{
    let (mut current,_,Ghost(load))=counter.load(READ,Tracked(&mut *view),Tracked(points));
    let ghost first=load.timestamp;
    let ghost mut at=first;
    let ghost mut misses=0nat;
    assert(points.hist().contains_timestamp(at));
    assert(base<=at<=last);
    assert(current>0);
    loop
        invariant counter.loc()==points.loc(),dense(*points,base,last,n),n>0,
            base<=first,first+misses<=at<=last,current>0,
            points.hist().get(at).is_some(),points.hist().get(at).unwrap().0==current,
            points.get_timestamp(old(view)@).is_some() ==> points.get_timestamp(old(view)@).unwrap()<=first,
            points.get_timestamp(view@).is_some(),points.get_timestamp(view@).unwrap()>=at,
            view@.contains(old(view)@),
        decreases last-at,
    {
        let ghost prior=view@;
        let (next,Ghost(time))=observation::sample(counter,current,false,Tracked(points),Tracked(&mut *view));
        proof {ThreadView::contains_trans(view@,prior,old(view)@);}
        assert(at<=time<=last);
        if next==current {return (next,Ghost(first),Ghost(time),Ghost(misses));}
        assert(time>at);
        assert(next>0);
        current=next;
        proof {at=time;misses=misses+1;}
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn bounded_debit<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    ticket:Tracked<Group>,Tracked(view):Tracked<&mut ViewSeen>,key:Key)
    ->(out:(Result<Option<Key>,Tracked<Group>>,Ghost<nat>))
    requires linked(p,s),owns(s,owner),live(s,old(g)),held(old(g),&ticket@),key==old(g).key,
    ensures live(s,final(g)),final(g).auth.id()==old(g).auth.id(),final(g).key==key,
        final(view)@.contains(old(view)@),old(g).base+out.1@<=old(g).last,
        match out.0 {
            Err(retained)=>retained==ticket && *final(g)==*old(g),
            Ok(removed)=>final(g).n+1==old(g).n &&
                final(g).auth@==old(g).auth@.remove(ticket@.key()) &&
                removed==if final(g).n==0 {Some(key)} else {None},
        },
{
    proof {
        owner.agree(&s.credit);
        ticket.borrow().agree(&g.auth);
        assert(g.auth@.dom().contains(ticket@.key()));
        assert(g.auth@.dom().len()>0);
    }
    let node=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(owner))]);
    let (seen,_,_,Ghost(misses))=stable_read(&node.count,Tracked(&g.count),Tracked(&mut *view),
        Ghost(g.base),Ghost(g.last),Ghost(g.n));
    assert(g.base+misses<=g.last);
    let ghost prior=view@;
    let result=debit(p,Tracked(s),Tracked(owner),Tracked(&mut *g),ticket,Tracked(&mut *view),key,seen);
    proof {ThreadView::contains_trans(view@,prior,old(view)@);}
    (result,Ghost(misses))
}
}
