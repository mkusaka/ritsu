// After retirement no new group is admitted. Existing handles may be
// cloned. The fairness assumption concerns final group releases only.
include!("slab.rs");
verus! {
type Pending=Map<nat,Identity>;
spec fn outcome(before:Pending,after:Pending,who:nat,seen:usize)->bool {
    &&& before.dom().contains(who)
    &&& seen>0
    &&& after==if seen==before.dom().len() {before.remove(who)} else {before}
}

fn release_retired(counter:&PAtomicUsize,Tracked(g):Tracked<&mut Groups>,
    Tracked(t):Tracked<Group>,seen:usize,key:Identity)
    ->(result:Result<Option<Identity>,(usize,Tracked<Group>)>)
    requires live(counter,old(g)),held(old(g),&t), key==old(g).key,
        !admitted(old(g)),seen>0,
    ensures live(counter,final(g)),!admitted(final(g)),
        final(g).auth.id()==old(g).auth.id(),final(g).key==key,
        outcome(old(g).auth@,final(g).auth@,t.key(),seen),
        match result {
            Err((actual,right))=>actual==final(g).auth@.dom().len() && actual>0 &&
                actual!=seen && right@==t,
            Ok(v)=>seen==old(g).auth@.dom().len() &&
                v==if final(g).auth@.dom().len()==0 {Some(key)} else {None},
        },
{
    proof { t.agree(&g.auth); }
    release_group(counter,Tracked(&mut *g),seen,Tracked(t),key)
}

struct Suffix {
    pending:spec_fn(nat)->Pending,
    attempt:spec_fn(nat)->Option<(nat,usize)>,
}
spec fn count(r:Suffix,i:nat)->nat { (r.pending)(i).dom().len() }
spec fn acts(r:Suffix,i:nat,k:nat)->bool {
    let a=(r.attempt)(i);
    a.is_some() && a.unwrap().0==k
}
spec fn tick(r:Suffix,i:nat)->bool {
    match (r.attempt)(i) {
        None=>(r.pending)(i+1)==(r.pending)(i),
        Some((k,n))=>outcome((r.pending)(i),(r.pending)(i+1),k,n),
    }
}

// Each pending group's destructor eventually attempts a release. After
// CAS failure that destructor retries with the actual word it received.
spec fn scheduled(r:Suffix,i:nat)->bool {
    &&& forall|k:nat| #[trigger] (r.pending)(i).dom().contains(k) ==>
        exists|j:nat| j>=i && #[trigger] acts(r,j,k)
    &&& match (r.attempt)(i) {
        Some((k,n)) if n!=count(r,i) =>
            exists|j:nat| j>i && #[trigger] acts(r,j,k)
                && (r.attempt)(j).unwrap().1==count(r,i),
        _=>true,
    }
}
spec fn valid_suffix(r:Suffix)->bool {
    &&& forall|i:nat| #[trigger] tick(r,i)
    &&& forall|i:nat| #[trigger] scheduled(r,i)
}

proof fn decrease(r:Suffix,i:nat)
    requires valid_suffix(r),
    ensures count(r,i+1)<=count(r,i),
        match (r.attempt)(i) {
            Some((k,n)) if n==count(r,i)=>count(r,i+1)+1==count(r,i),
            _=>count(r,i+1)==count(r,i),
        },
{
    assert(tick(r,i));
    if let Some((k,n))=(r.attempt)(i) {
        if n==count(r,i) {
            assert((r.pending)(i+1).dom() =~= (r.pending)(i).dom().remove(k));
        }
    }
}
proof fn monotone(r:Suffix,i:nat,j:nat)
    requires valid_suffix(r),i<=j,
    ensures count(r,j)<=count(r,i),
    decreases j-i,
{
    if i<j {
        decrease(r,i);
        monotone(r,i+1,j);
    }
}

proof fn complete(r:Suffix,i:nat)->(end:nat)
    requires valid_suffix(r),
    ensures end>=i,count(r,end)==0,
        forall|j:nat|j>=end ==> #[trigger] count(r,j)==0,
    decreases count(r,i),
{
    if count(r,i)==0 {
        assert forall|j:nat|j>=i implies #[trigger] count(r,j)==0 by {monotone(r,i,j);}
        i
    } else {
        let k=(r.pending)(i).dom().choose();
        assert((r.pending)(i).dom().contains(k));
        assert(scheduled(r,i));
        let first=choose|j:nat| j>=i && #[trigger] acts(r,j,k);
        monotone(r,i,first);
        decrease(r,first);
        if count(r,first+1)<count(r,i) {
            complete(r,first+1)
        } else {
            let n=(r.attempt)(first).unwrap().1;
            assert((r.attempt)(first)==Some((k,n)));
            assert(n!=count(r,first));
            assert(scheduled(r,first));
            let retry=choose|j:nat| j>first && #[trigger] acts(r,j,k)
                && (r.attempt)(j).unwrap().1==count(r,first);
            monotone(r,first,retry);
            decrease(r,retry);
            assert(count(r,retry+1)<count(r,i));
            complete(r,retry+1)
        }
    }
}
}

verus! {
spec fn last(r:Suffix,i:nat)->bool {
    count(r,i)==1 && count(r,i+1)==0 && (r.attempt)(i).is_some()
    && (r.attempt)(i).unwrap().1==1
}

proof fn locate_last(r:Suffix,j:nat)->(winner:nat)
    requires valid_suffix(r),count(r,0)>0,count(r,j)==0,
    ensures winner<j,last(r,winner),
    decreases j,
{
    let i=(j-1) as nat;
    decrease(r,i);
    if count(r,i)==0 {
        locate_last(r,i)
    } else {i}
}

proof fn unique_cleanup(r:Suffix)->(winner:nat)
    requires valid_suffix(r),count(r,0)>0,
    ensures last(r,winner),forall|i:nat| #[trigger] last(r,i) ==> i==winner,
{
    let end=complete(r,0);
    let winner=locate_last(r,end);
    assert forall|i:nat| #[trigger] last(r,i) implies i==winner by {
        if winner<i { monotone(r,winner+1,i); }
        if i<winner { monotone(r,i+1,winner); }
    }
    winner
}
}
