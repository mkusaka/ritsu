verus! {
// Addresses that have not failed, and whether the limit of one that runs has passed. After it has
// failed, the limit of another one can have passed as well.
pub struct Attempt {
    pub left:nat,
    pub due:bool,
}
pub open spec fn observed(s:Attempt,t:Attempt,ready:bool,success:bool)->bool {
    &&& s.left>0
    &&& if ready || s.due {
        if success || s.left==1 { t.left==0 }
            else { t.left+1==s.left }
    } else { t==s }
}
}
