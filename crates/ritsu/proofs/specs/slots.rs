// Definitions that contracts in src/ use for a batch of optional slots.
verus! {
// How many of the first end slots are occupied.
pub open spec fn remaining<T>(v:Seq<Option<T>>,end:nat)->nat
    recommends end<=v.len()
    decreases end,
{
    if end==0 {0} else {
        remaining(v,(end-1) as nat)+if v[end-1].is_some() {1nat} else {0nat}
    }
}
pub proof fn no_hidden<T>(v:Seq<Option<T>>,end:nat)
    requires end<=v.len(),
    ensures remaining(v,end)==0 <==> forall|j:int|0<=j<end ==> (#[trigger] v[j]).is_none(),
    decreases end,
{
    if end>0 {
        no_hidden(v,(end-1) as nat);
        assert(remaining(v,end)==0 ==> forall|j:int|0<=j<end ==> (#[trigger] v[j]).is_none());
    }
}
}
