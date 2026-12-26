// A suffix starts after the last successful retain and last new borrow.
// The same owner and loan identities are used by the SC and iRC11 clients.
verus! {
struct Remaining {
    live:Set<nat>,
    loans:Set<(nat,nat)>,
    freed:bool,
}
enum Change { Idle, End(nat,nat), Release(nat), Finish }
struct Suffix {
    state:spec_fn(nat)->Remaining,
    action:spec_fn(nat)->Change,
}
spec fn clean(x:Remaining,h:nat)->bool {
    forall|b:nat| !#[trigger] x.loans.contains((h,b))
}
spec fn pending(x:Remaining)->bool {
    &&& x.freed ==> x.live.is_empty()
    &&& forall|pair:(nat,nat)| #[trigger] x.loans.contains(pair) ==> x.live.contains(pair.0)
}
spec fn changes(x:Remaining,y:Remaining,a:Change)->bool {
    match a {
        Change::Idle=>x==y,
        Change::End(h,b)=>x.loans.contains((h,b)) &&
            y==Remaining{loans:x.loans.remove((h,b)),..x},
        Change::Release(h)=>x.live.contains(h) && clean(x,h) &&
            y==Remaining{live:x.live.remove(h),..x},
        Change::Finish=>!x.freed && x.live.is_empty() && y==Remaining{freed:true,..x},
    }
}
spec fn step(r:Suffix,i:nat)->bool {
    let x=(r.state)(i);
    pending(x) && changes(x,(r.state)(i+1),(r.action)(i))
}
spec fn fair(r:Suffix,i:nat)->bool {
    let x=(r.state)(i);
    &&& forall|pair:(nat,nat)| #[trigger] x.loans.contains(pair) ==>
        exists|j:nat|j>=i && #[trigger] (r.action)(j)==Change::End(pair.0,pair.1)
    &&& forall|h:nat| #[trigger] x.live.contains(h) && clean(x,h) ==>
        exists|j:nat|j>=i && #[trigger] (r.action)(j)==Change::Release(h)
    &&& !x.freed && x.live.is_empty() ==>
        exists|j:nat|j>=i && #[trigger] (r.action)(j)==Change::Finish
}
spec fn service(r:Suffix)->bool {
    &&& forall|i:nat| #[trigger] step(r,i)
    &&& forall|i:nat| #[trigger] fair(r,i)
}
spec fn rank(x:Remaining)->nat {
    x.loans.len()+x.live.len()+(if x.freed {0nat} else {1nat})
}
proof fn account(x:Remaining,y:Remaining,a:Change)
    requires pending(x),changes(x,y,a),
    ensures pending(y),rank(y)<=rank(x),a!=Change::Idle ==> rank(y)+1==rank(x),
        y.live.subset_of(x.live),y.loans.subset_of(x.loans),
        y.live.len()+(if a is Release {1nat} else {0nat})==x.live.len(),
        x.freed ==> y==x && a==Change::Idle,
{
    if x.live.is_empty() {assert(x.loans =~= Set::empty());}
    match a {
        Change::Release(h)=>{
            assert forall|pair:(nat,nat)| #[trigger] y.loans.contains(pair)
                implies y.live.contains(pair.0) by {
                if pair.0==h {assert(!x.loans.contains((h,pair.1)));}
            }
        },
        _=>{},
    }
}
proof fn prefix(r:Suffix,i:nat,j:nat)
    requires service(r),i<=j,
    ensures rank((r.state)(j))<=rank((r.state)(i)),
        (r.state)(j).live.subset_of((r.state)(i).live),
        (r.state)(j).loans.subset_of((r.state)(i).loans),
        (r.state)(i).freed ==> (r.state)(j)==(r.state)(i),
    decreases j-i,
{
    if i<j {
        assert(step(r,i));
        account((r.state)(i),(r.state)(i+1),(r.action)(i));
        prefix(r,i+1,j);
    }
}

proof fn progress(r:Suffix,i:nat)->(j:nat)
    requires service(r),!(r.state)(i).freed,
    ensures j>=i,(r.action)(j)!=Change::Idle,rank((r.state)(j+1))<rank((r.state)(i)),
{
    let x=(r.state)(i);
    assert(fair(r,i));
    let j=if !x.loans.is_empty() {
        let pair=x.loans.choose();
        choose|j:nat|j>=i && #[trigger] (r.action)(j)==Change::End(pair.0,pair.1)
    } else if !x.live.is_empty() {
        let h=x.live.choose();
        assert(clean(x,h));
        choose|j:nat|j>=i && #[trigger] (r.action)(j)==Change::Release(h)
    } else {
        choose|j:nat|j>=i && #[trigger] (r.action)(j)==Change::Finish
    };
    prefix(r,i,j);
    assert(step(r,j));
    account((r.state)(j),(r.state)(j+1),(r.action)(j));
    j
}
proof fn complete(r:Suffix,i:nat)->(j:nat)
    requires service(r),
    ensures j>=i,(r.state)(j).freed,
        forall|k:nat|k>=j ==> #[trigger] (r.state)(k)==(r.state)(j),
    decreases rank((r.state)(i)),
{
    if (r.state)(i).freed {
        assert forall|k:nat|k>=i implies #[trigger] (r.state)(k)==(r.state)(i) by {prefix(r,i,k);}
        i
    } else {
        let k=progress(r,i);
        complete(r,k+1)
    }
}
}

verus! {
proof fn last(r:Suffix,i:nat,j:nat)->(k:nat)
    requires service(r),i<j,!(r.state)(i).live.is_empty(),(r.state)(j).live.is_empty(),
    ensures i<=k<j,(r.action)(k) is Release,
        (r.state)(k).live.len()==1,(r.state)(k).loans.is_empty(),
        (r.state)(k+1).live.is_empty(),!(r.state)(k+1).freed,
    decreases j-i,
{
    assert(step(r,i));
    let x=(r.state)(i);
    let y=(r.state)(i+1);
    account(x,y,(r.action)(i));
    if y.live.is_empty() {
        assert(y.loans =~= Set::empty());
        assert((r.action)(i) is Release);
        i
    } else {
        last(r,i+1,j)
    }
}

proof fn finalizer(r:Suffix,i:nat,j:nat)->(f:nat)
    requires service(r),i<=j,!(r.state)(i).freed,(r.state)(i).live.is_empty(),(r.state)(j).freed,
    ensures i<=f<j,(r.action)(f)==Change::Finish,
        (r.state)(f+1).freed,
        forall|k:nat|k!=f ==> #[trigger] (r.action)(k)!=Change::Finish,
    decreases j-i,
{
    assert(i<j);
    assert(step(r,i));
    account((r.state)(i),(r.state)(i+1),(r.action)(i));
    if (r.state)(i+1).freed {
        assert((r.action)(i)==Change::Finish);
        assert forall|k:nat|k!=i implies #[trigger] (r.action)(k)!=Change::Finish by {
            assert(step(r,k));
            if k<i {prefix(r,k+1,i);} else {prefix(r,i+1,k);}
        }
        i
    } else {
        finalizer(r,i+1,j)
    }
}

proof fn terminal(r:Suffix)->(out:(nat,nat))
    requires service(r),!(r.state)(0).live.is_empty(),
    ensures out.0<out.1,(r.action)(out.0) is Release,
        (r.state)(out.0).live.len()==1,(r.state)(out.0).loans.is_empty(),
        (r.state)(out.0+1).live.is_empty(),!(r.state)(out.0+1).freed,
        (r.action)(out.1)==Change::Finish,
        forall|k:nat|k!=out.1 ==> #[trigger] (r.action)(k)!=Change::Finish,
        forall|k:nat|k>out.1 ==> #[trigger] (r.state)(k).freed && (r.action)(k)==Change::Idle,
{
    let end=complete(r,0);
    assert(step(r,end));
    let k=last(r,0,end);
    let f=finalizer(r,k+1,end);
    assert forall|j:nat|j>f implies #[trigger] (r.state)(j).freed && (r.action)(j)==Change::Idle by {
        prefix(r,f+1,j);
        assert(step(r,j));
        account((r.state)(j),(r.state)(j+1),(r.action)(j));
    }
    (k,f)
}
}

verus! {
// Skip all stutters and loan returns up to the next physical decrement.
proof fn next_release(r:Suffix,i:nat,j:nat)->(out:(nat,nat))
    requires service(r),i<=j,(r.action)(j) is Release,
    ensures i<=out.0<=j,(r.action)(out.0)==Change::Release(out.1),
        (r.state)(i).live==(r.state)(out.0).live,
        (r.state)(i).live.contains(out.1),clean((r.state)(out.0),out.1),
        (r.state)(out.0+1).live==(r.state)(i).live.remove(out.1),
        (r.state)(out.0+1).live.len()+1==(r.state)(i).live.len(),
    decreases j-i,
{
    assert(step(r,i));
    account((r.state)(i),(r.state)(i+1),(r.action)(i));
    match (r.action)(i) {
        Change::Release(h)=>(i,h),
        _=>next_release(r,i+1,j),
    }
}
}

verus! {
proof fn release_of(r:Suffix,i:nat,h:nat)->(j:nat)
    requires service(r),(r.state)(i).live.contains(h),
    ensures i<=j,(r.action)(j)==Change::Release(h),clean((r.state)(j),h),
        forall|k:nat|k!=j ==> #[trigger] (r.action)(k)!=Change::Release(h),
    decreases rank((r.state)(i)),
{
    assert(step(r,i));
    let k=progress(r,i);
    if (r.state)(k+1).live.contains(h) {
        release_of(r,k+1,h)
    } else {
        find_removal(r,i,k+1,h)
    }
}
proof fn find_removal(r:Suffix,i:nat,end:nat,h:nat)->(j:nat)
    requires service(r),i<end,(r.state)(i).live.contains(h),!(r.state)(end).live.contains(h),
    ensures i<=j<end,(r.action)(j)==Change::Release(h),clean((r.state)(j),h),
        forall|k:nat|k!=j ==> #[trigger] (r.action)(k)!=Change::Release(h),
    decreases end-i,
{
    assert(step(r,i));
    if (r.state)(i+1).live.contains(h) {
        find_removal(r,i+1,end,h)
    } else {
        assert forall|k:nat|k!=i implies #[trigger] (r.action)(k)!=Change::Release(h) by {
            assert(step(r,k));
            if k<i {prefix(r,k+1,i);} else {prefix(r,i+1,k);}
        }
        i
    }
}
}
