// Include after history_origin.rs. The caller tracks only the newest rising edge.
verus! {
spec fn newest<T>(cuts:Seq<Rmw<T>>,flag:spec_fn(T)->bool,i:int,j:int)->bool {
    &&& 0<=i<j<cuts.len() && granted(cuts[i],flag)
    &&& forall|k:int| i<k<j ==> !granted(#[trigger] cuts[k],flag)
}
proof fn latest_grant<T>(cuts:Seq<Rmw<T>>,flag:spec_fn(T)->bool,start:int,i:int,j:int)
    requires start<=i,chain(cuts,start,j),!flag(cuts[start].previous),removed(cuts[j],flag),newest(cuts,flag,i,j),
    ensures source(cuts,flag,i,j),chain(cuts,i,j),
        forall|k:int| #[trigger] source(cuts,flag,k,j) ==> k==i,
{
    let k=origin(cuts,flag,start,j);
    if k<i {assert(flag(cuts[i].previous));}
    if i<k {assert(!granted(cuts[k],flag));}
    assert forall|h:int| #[trigger] source(cuts,flag,h,j) implies h==i by {
        unique(cuts,flag,h,k,j);
    }
}
}
