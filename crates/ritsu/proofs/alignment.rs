use vstd::prelude::*;
use vstd::arithmetic::div_mod::{lemma_add_mod_noop_right,lemma_mod_self_0};
include!("../src/io/alignment_steps.rs");
macro_rules! verify {
    (fn allocation_size($n:ident:usize,$a:ident:usize)->Option<usize> $size:block
     fn align_start($p:ident:usize,$q:ident:usize)->usize $start:block) => {
        verus! {
            fn allocation_size($n:usize,$a:usize)->(out:Option<usize>)
                ensures out.is_some() <==> $n>0 && $a>0 && $n+$a-1<=usize::MAX,
                    out.is_some() ==> out.unwrap()==$n+$a-1,
            $size
            fn align_start($p:usize,$q:usize)->(out:usize)
                requires $q>0,
                ensures out<$q, out==0 <==> $p%$q==0,
                    out>0 ==> out+$p%$q==$q,
            $start
        }
    }
}
alignment_steps!(verify);
verus! {
fn aligned_slice(address:usize,n:usize,a:usize)
    requires a>0,n>0,address as int+n+a-1<=usize::MAX,
{
    let capacity=allocation_size(n,a).unwrap();
    let offset=align_start(address,a);
    let length=offset+n;
    assert(length<=capacity && length-n==offset);
    proof {
        lemma_add_mod_noop_right(offset as int,address as int,a as int);
        lemma_mod_self_0(a as int);
        assert((address+offset)%(a as int)==0);
    }
}
}
fn main(){}
