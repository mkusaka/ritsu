// Follow a position, not value equality. Reused indices and equal
// payloads cannot accidentally discharge the original obligation.
verus! {
spec fn edit<T>(before:Seq<T>,removed:Option<int>,after:Seq<T>)->bool {
    match removed {
        None=>before==after || exists|x:T| after==before.push(x),
        Some(k)=>0<=k<before.len() && after==before.remove(k),
    }
}
struct History<T> {
    state:spec_fn(nat)->Seq<T>,
    action:spec_fn(nat)->Option<int>,
}
spec fn service<T>(h:History<T>)->bool {
    &&& forall|t:nat| #[trigger] edit((h.state)(t),(h.action)(t),(h.state)(t+1))
    &&& forall|t:nat| #[trigger] (h.state)(t).len()>0 ==>
        exists|j:nat|j>=t && ((#[trigger] (h.action)(j))==Some(0int) || (h.state)(j).len()==0)
}
spec fn shifted(p:int,k:Option<int>)->int {
    if k.is_some() && k.unwrap()<p {p-1} else {p}
}
spec fn consumed<T>(h:History<T>,i:nat,p:int,j:nat)->bool
    decreases j-i,
{
    if j<=i {j==i && (h.action)(i)==Some(p)} else {
        (h.action)(i)!=Some(p) && consumed(h,i+1,shifted(p,(h.action)(i)),j)
    }
}

proof fn follow<T>(h:History<T>,i:nat,p:int,owner:nat)->(end:nat)
    requires service(h),0<=p<(h.state)(i).len(),owner>=i,
        (h.action)(owner)==Some(0int) || (h.state)(owner).len()==0,
    ensures i<=end,consumed(h,i,p,end),(h.action)(end).is_some(),
        (h.state)(end)[(h.action)(end).unwrap()]==(h.state)(i)[p],
    decreases p,owner-i,
{
    let q=(h.state)(i);
    let k=(h.action)(i);
    if k==Some(p) {return i;}
    let next=(h.state)(i+1);
    let n=shifted(p,k);
    assert(edit(q,k,next));
    if let Some(x)=k {
        q.remove_ensures(x);
    }
    assert(0<=n<next.len() && next[n]==q[p]);
    let j=if n<p {
        choose|j:nat|j>=i+1 && ((#[trigger] (h.action)(j))==Some(0int) || (h.state)(j).len()==0)
    } else {owner};
    let end=follow(h,i+1,n,j);
    assert(consumed(h,i,p,end));
    end
}

proof fn progress<T>(h:History<T>,i:nat,p:int)->(end:nat)
    requires service(h),0<=p<(h.state)(i).len(),
    ensures i<=end,consumed(h,i,p,end),(h.action)(end).is_some(),
        (h.state)(end)[(h.action)(end).unwrap()]==(h.state)(i)[p],
{
    let j=choose|j:nat|j>=i && ((#[trigger] (h.action)(j))==Some(0int) || (h.state)(j).len()==0);
    follow(h,i,p,j)
}
}

verus! {
proof fn unique_removal<T>(h:History<T>,i:nat,p:int,a:nat,b:nat)
    requires consumed(h,i,p,a),consumed(h,i,p,b),
    ensures a==b,
    decreases a-i,
{
    if i<a && i<b {
        unique_removal(h,i+1,shifted(p,(h.action)(i)),a,b);
    }
}
}
