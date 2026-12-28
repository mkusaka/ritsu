include!("../../src/prefix_steps.rs");
verus! {
spec fn prefix_gap<T>(v:Seq<Option<T>>,h:int,n:int,q:Seq<T>,k:int,g:int)->bool {
    &&& 0<=h<v.len() && n==q.len() && n<=v.len() && 0<=g<=k<n
    &&& forall|j:int|0<=j<v.len() ==> #[trigger] v[pos(h,j,v.len() as int)]==
        if j==g || j>=n {None} else if g<j<=k {Some(q[j-1])} else {Some(q[j])}
}
}
verus! {
// A ring stands for one sequence only.
proof fn one_content<T>(v:Seq<Option<T>>,h:usize,n:usize,p:Seq<T>,q:Seq<T>)
    requires represents(v,h,n,p),represents(v,h,n,q),
    ensures p==q,
{
    assert forall|i:int| 0<=i<n implies p[i]==q[i] by {
        assert(v[pos(h as int,i,v.len() as int)]==Some(p[i]));
        assert(v[pos(h as int,i,v.len() as int)]==Some(q[i]));
    }
    assert(p =~= q);
}
}
