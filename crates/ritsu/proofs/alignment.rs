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

include!("../src/io/window_steps.rs");
macro_rules! checked_window {
    (fn window_start($l:ident:usize,$n:ident:usize)->usize $body:block
     fn exposed($x:ident:&[u8],$len:ident:usize)->&[u8] $read:block
     fn exposed_mut($y:ident:&mut [u8],$sz:ident:usize)->&mut [u8] $write:block) => {
        verus! {
            fn window_start($l:usize,$n:usize)->(out:usize)
                requires $n<=$l,
                ensures out+$n==$l,
            $body
            pub(crate) fn exposed($x:&[u8],$len:usize)->(out:&[u8])
                requires $len<=$x.len(),
                ensures out@==$x@.subrange($x.len()-$len,$x.len() as int),out.len()==$len,
            $read
            pub(crate) fn exposed_mut($y:&mut [u8],$sz:usize)->(out:&mut [u8])
                requires $sz<=old($y).len(),
                ensures out@==old($y)@.subrange(old($y).len()-$sz,old($y).len() as int),
                    out.len()==$sz,
                    final($y)@==old($y)@.subrange(0,old($y).len()-$sz)+final(out)@,
            $write
        }
    }
}
window_steps!(checked_window);
