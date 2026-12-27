// A read-only projection for a nonspurious miss. A matching
// observation cannot replace the real CAS in slab_node.
mod observation {
include!("../src/group_steps.rs");
include!("retry.rs");
include!("../src/commit.rs");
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

include!("slab_claim.rs");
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
            Err(right)=>right@==ticket@ && *final(g)==*old(g),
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
            Err(retained)=>retained@==ticket@ && *final(g)==*old(g),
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

verus! {
#[verifier::spinoff_prover]
fn unwind_pending<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize)
    ->(out:(Tracked<Pool<Node<T>>>,Option<(Tracked<Share<Node<T>>>,Tracked<Group>)>))
    requires linked(p,&s),owns(&s,entry),live(&s,old(g)),admission(old(g)),
        !old(g).auth@.dom().contains(id),old(g).n<=s.n,0<candidate<usize::MAX,
    ensures linked(p,&out.0@),owns(&out.0@,entry),out.0@.free==s.free,
        out.0@.credit.resource()==s.credit.resource(),live(&out.0@,final(g)),
        admission(final(g)),final(g).n<=out.0@.n,retired ==> out.1.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(view)@.contains(old(view)@),
        match out.1 {
            None=>*final(g)==*old(g) && out.0@.n==s.n,
            Some(pair)=>owns(&out.0@,&pair.0@) && out.0@.n==s.n+1 &&
                held(final(g),&pair.1@) && pair.1@.key()==id && id!=0 &&
                final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    let tracked mut current=s;
    let result=acquire_and_refresh(p,retired,Tracked(&mut current),Tracked(entry),
        Tracked(&mut *g),Tracked(&mut *view),Ghost(id),candidate);
    let Some((fresh,logical))=result else {return (Tracked(current),None);};
    if let Some(ticket)=logical {return (Tracked(current),Some((fresh,ticket)));}
    let ghost retained=view@;
    let Tracked(rest)=release(p,Tracked(current),fresh,Tracked(&mut *view),|_unused:Node<T>| ()).unwrap_err();
    assert(rest.n==s.n);
    proof {ThreadView::contains_trans(view@,retained,old(view)@);}
    (Tracked(rest),None)
}
}

verus! {
#[verifier::spinoff_prover]
fn cancel_group<T>(p:*mut Allocation<Node<T>>,retired:bool,Tracked(s):Tracked<Pool<Node<T>>>,
    Tracked(entry):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(id):Ghost<nat>,candidate:usize,key:Key)
    ->(out:(Tracked<Pool<Node<T>>>,Option<(Tracked<Share<Node<T>>>,Tracked<Group>)>))
    requires key==old(g).key,linked(p,&s),owns(&s,entry),live(&s,old(g)),admission(old(g)),
        !old(g).auth@.dom().contains(id),old(g).n<=s.n,0<candidate<usize::MAX,
    ensures linked(p,&out.0@),owns(&out.0@,entry),out.0@.free==s.free,
        out.0@.credit.resource()==s.credit.resource(),live(&out.0@,final(g)),
        admission(final(g)),final(g).n<=out.0@.n,retired ==> out.1.is_none(),
        final(g).key==old(g).key,final(g).auth.id()==old(g).auth.id(),
        final(view)@.contains(old(view)@),
        match out.1 {
            None=>final(g).auth@==old(g).auth@ && final(g).n==old(g).n && out.0@.n==s.n,
            Some(pair)=>owns(&out.0@,&pair.0@) && out.0@.n==s.n+1 &&
                held(final(g),&pair.1@) && pair.1@.key()==id && id!=0 &&
                final(g).n==old(g).n+1 && final(g).auth@==old(g).auth@.insert(id,old(g).key),
        },
{
    let (Tracked(current),pending)=unwind_pending(p,retired,Tracked(s),Tracked(entry),
        Tracked(&mut *g),Tracked(&mut *view),Ghost(id),candidate);
    let Some((fresh,ticket))=pending else {return (Tracked(current),None);};
    let ghost admitted_view=view@;
    let (attempt,_)=bounded_debit(p,Tracked(&current),Tracked(fresh.borrow()),
        Tracked(&mut *g),ticket,Tracked(&mut *view),key);
    proof {ThreadView::contains_trans(view@,admitted_view,old(view)@);}
    let removed=match attempt {
        Err(right)=>return (Tracked(current),Some((fresh,right))),
        Ok(removed)=>removed,
    };
    assert(g.auth@ =~= old(g).auth@);
    assert(g.n==old(g).n);
    assert(old(g).auth@.dom().len()>0);
    assert(removed.is_none());
    let ghost before=view@;
    let Tracked(done)=release(p,Tracked(current),fresh,Tracked(&mut *view),|_unused:Node<T>| ()).unwrap_err();
    assert(done.n==s.n);
    proof {ThreadView::contains_trans(view@,before,old(view)@);}
    (Tracked(done),None)
}
}

verus! {
type Sole<T>=(Tracked<Pool<Node<T>>>,Tracked<Share<Node<T>>>,
    Tracked<Groups>,Tracked<Group>,Tracked<ViewSeen>);

spec fn sole<T>(p:*mut Allocation<Node<T>>,h:&Sole<T>,key:Key)->bool {
    &&& linked(p,&h.0@) && owns(&h.0@,&h.1@) && h.0@.n==1
    &&& live(&h.0@,&h.2@) && held(&h.2@,&h.3@)
    &&& h.2@.key==key && h.2@.n==1 && h.3@.key()==0
}

#[verifier::spinoff_prover]
fn release_admission<T>(p:*mut Allocation<Node<T>>,h:Sole<T>,key:Key)
    ->(out:Result<T,Sole<T>>)
    requires sole(p,&h,key),
    ensures match out {
        Ok(value)=>value==h.0@.credit.resource().value().value.value,
        Err(rest)=>sole(p,&rest,key) && rest.0==h.0 && rest.1==h.1 &&
            rest.2@==h.2@ && rest.3@==h.3@ && rest.4@@.contains(h.4@@),
    },
{
    let (pool,entry,Tracked(mut g),ticket,Tracked(mut view))=h;
    let (result,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(entry.borrow()),
        Tracked(&mut g),ticket,Tracked(&mut view),key);
    let removed=match result {
        Err(back)=>return Err((pool,entry,Tracked(g),back,Tracked(view))),
        Ok(elected)=>elected,
    };
    assert(removed==Some(key) && g.n==0);
    let detached=group_remove!(@steps removed,winner,verus_exec_expr!({
        assert(winner==key);
        (pool,entry)
    }));
    assert(detached.is_some());
    let (owned,share)=detached.unwrap();
    let value=release(p,owned,share,Tracked(&mut view),
        |node:Node<T>|->(x:T) ensures x==node.value, {node.value}).unwrap();
    Ok(value)
}
}

verus! {
type Pair<T>=(Tracked<Share<Node<T>>>,Tracked<Group>);
type Interrupted<T>=(*mut Allocation<Node<T>>,Sole<T>,Option<Pair<T>>);

spec fn suspended<T>(r:&Interrupted<T>,value:T,key:Key)->bool {
    let p=r.0;
    let h=r.1;
    &&& h.0@.credit.resource().value().value.value==value
    &&& match r.2 {
        None=>sole(p,&h,key),
        Some(pair)=> {
            &&& linked(p,&h.0@) && owns(&h.0@,&h.1@) && owns(&h.0@,&pair.0@)
            &&& live(&h.0@,&h.2@) && held(&h.2@,&h.3@) && held(&h.2@,&pair.1@)
            &&& h.2@.key==key && h.3@.key()==0 && pair.1@.key()==1
            &&& h.0@.n==2 && h.2@.n==2
        },
    }
}

#[verifier::spinoff_prover]
fn cycle<T>(value:T,key:Key)->(out:Result<T,Interrupted<T>>)
    requires size_of::<Allocation<Node<T>>>()>0,
    ensures match out { Ok(v)=>v==value, Err(r)=>suspended(&r,value,key) },
{
    let (p,pool,entry,Tracked(mut g),ticket,Tracked(mut view),_)=initial(value,Ghost(key));
    proof {
        ticket.borrow().agree(&g.auth);
        let dom=g.auth@.dom();
        assert(dom.contains(0nat));
        assert(dom.len()==1);
        assert(dom.remove(0nat).len()==0);
        assert(!dom.remove(0nat).contains(1nat));
        assert(!dom.contains(1nat));
    }
    let mut retired=false;
    let (current,pending)=cancel_group(p,retired,pool,Tracked(entry.borrow()),
        Tracked(&mut g),Tracked(&mut view),Ghost(1nat),1,key);
    let rights=(current,entry,Tracked(g),ticket,Tracked(view));
    if let Some(pair)=pending {
        return Err((p,rights,Some(pair)));
    }
    let won=retire_once(&mut retired);
    assert(won && retired);
    assert(sole(p,&rights,key));
    match release_admission(p,rights,key) {
        Ok(v)=>Ok(v),
        Err(rest)=>Err((p,rest,None)),
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn resume_node<T>(state:Interrupted<T>,key:Key,Ghost(value):Ghost<T>)
    ->(out:Result<T,(Interrupted<T>,bool)>)
    requires suspended(&state,value,key),
    ensures match out {
        Ok(v)=>v==value && state.2.is_none(),
        Err((next,progress))=> {
            &&& suspended(&next,value,key) && next.0==state.0
            &&& next.1.0@.credit.resource()==state.1.0@.credit.resource()
            &&& next.1.0@.free==state.1.0@.free
            &&& next.1.4@@.contains(state.1.4@@)
            &&& if progress {state.2.is_some() && next.2.is_none()}
                else {next.2.is_some()==state.2.is_some()}
        },
    },
{
    let (p,rights,pending)=state;
    let Some((extra,lease))=pending else {
        return match release_admission(p,rights,key) {
            Ok(v)=>Ok(v),
            Err(rest)=>Err(((p,rest,None),false)),
        };
    };
    let (pool,entry,Tracked(mut g),ticket,Tracked(mut view))=rights;
    let (result,_)=bounded_debit(p,Tracked(pool.borrow()),Tracked(extra.borrow()),
        Tracked(&mut g),lease,Tracked(&mut view),key);
    let removed=match result {
        Err(back)=>{
            let kept=(pool,entry,Tracked(g),ticket,Tracked(view));
            return Err(((p,kept,Some((extra,back))),false));
        },
        Ok(removed)=>removed,
    };
    assert(removed.is_none() && g.n==1);
    let ghost before=view@;
    let rest=release(p,pool,extra,Tracked(&mut view),|_unused:Node<T>| ()).unwrap_err();
    proof {ThreadView::contains_trans(view@,before,state.1.4@@);}
    let mut retired=false;
    let first=retire_once(&mut retired);
    assert(first && retired);
    let sole_rights=(rest,entry,Tracked(g),ticket,Tracked(view));
    assert(sole(p,&sole_rights,key));
    Err(((p,sole_rights,None),true))
}
}

verus! {
spec fn debt<T>(r:&Interrupted<T>)->nat {
    if r.2.is_some() {2nat} else {1nat}
}

#[verifier::spinoff_prover]
fn service_node<T>(state:Interrupted<T>,key:Key,Ghost(value):Ghost<T>,budget:usize)
    ->(out:(Result<T,Interrupted<T>>,Ghost<nat>,Ghost<nat>))
    requires suspended(&state,value,key),
    ensures out.1@+out.2@<=budget,
        match out.0 {
            Ok(v)=>v==value && out.1@==debt(&state),
            Err(next)=>suspended(&next,value,key) && next.0==state.0 &&
                next.1.0@.free==state.1.0@.free && next.1.4@@.contains(state.1.4@@) &&
                out.1@+out.2@==budget && debt(&next)+out.1@==debt(&state) && out.1@<2,
        },
{
    let mut pending=state;
    let mut used=0usize;
    let ghost mut wins=0nat;
    let ghost mut failures=0nat;
    proof {ThreadView::contains_refl(pending.1.4@@);}
    while used<budget
        invariant used<=budget,used==wins+failures,debt(&pending)+wins==debt(&state),
            suspended(&pending,value,key),pending.0==state.0,
            pending.1.0@.free==state.1.0@.free,pending.1.4@@.contains(state.1.4@@),
        decreases budget-used,
    {
        let ghost before=pending.1.4@@;
        let result=resume_node(pending,key,Ghost(value));
        let (next,progress)=match result {
            Ok(v)=>return (Ok(v),Ghost(wins+1),Ghost(failures)),
            Err(retained)=>retained,
        };
        proof {
            ThreadView::contains_trans(next.1.4@@,before,state.1.4@@);
            if progress {wins=wins+1;} else {failures=failures+1;}
        }
        assert(debt(&next)+wins==debt(&state));
        pending=next;
        used+=1;
    }
    (Err(pending),Ghost(wins),Ghost(failures))
}
}
