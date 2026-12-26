use vstd::prelude::*;
include!("../src/io/close_steps.rs");
macro_rules! checked {
    (fn close_window($l:ident:usize)->usize $window:block
     fn close_progress($p:ident:&mut usize,$n:ident:usize)->Option<bool> $next:block) => {
        verus! {
            fn close_window($l:usize)->(k:usize)
                ensures 1<=k<=1024, $l==0 ==> k==1, $l!=0 ==> k<=$l,
                    k==width($l),
            $window
            fn close_progress($p:&mut usize,$n:usize)->(result:Option<bool>)
                ensures result.is_none()==($n>*old($p) || $n>width(*old($p))),
                    (result==Some(true)) == ($n==0),
                    result.is_some() ==> *final($p)+$n==*old($p),
                    result==Some(false) ==> *final($p)<*old($p),
                    result.is_none() ==> *final($p)==*old($p),
            $next
        }
    }
}
verus! {spec fn width(left:usize)->int {if left==0 {1} else if left<1024 {left as int} else {1024}}}
close_steps!(checked);
fn main() {}

verus! {
spec fn total(ns:Seq<usize>,i:nat)->nat
    decreases i,
{
    if i==0 {0} else {total(ns,(i-1) as nat)+ns[i-1] as nat}
}

// Truncate a trace at the first EOF or invalid read. Exhausting the
// recorded prefix by itself never authorizes a successful close.
fn replay(ns:&[usize],limit:usize)->(out:(usize,Option<Result<usize,()>>))
    ensures
        out.0<=ns.len(), out.1.is_none()==(out.0==ns.len()),
        total(ns@,out.0 as nat)<=limit,
        forall|j:int| 0<=j<out.0 ==> 0< #[trigger] ns@[j]<=1024,
        out.0<ns.len() ==> match out.1 {
            Some(Ok(count))=> ns@[out.0 as int]==0 && count==total(ns@,out.0 as nat) && count<=limit,
            Some(Err(_))=> ns@[out.0 as int]+total(ns@,out.0 as nat)>limit || ns@[out.0 as int]>1024,
            None=>false,
        },
{
    let mut left=limit;
    let mut i=0usize;
    while i<ns.len()
        invariant i<=ns.len(),left<=limit,total(ns@,i as nat)+left==limit,
            forall|j:int| 0<=j<i ==> 0< #[trigger] ns@[j]<=1024,
        decreases left,
    {
        let n=ns[i];
        let previous=left;
        match close_progress(&mut left,n) {
            None=>return (i,Some(Err(()))),
            Some(true)=>return (i,Some(Ok(limit-left))),
            Some(false)=>{
                assert(total(ns@,(i+1) as nat)==total(ns@,i as nat)+n);
                assert(n<=width(previous));
                i+=1;
            }
        }
    }
    (i,None)
}
}
