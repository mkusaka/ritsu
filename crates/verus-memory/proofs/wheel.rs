use vstd::prelude::*;
include!("../src/wheel_steps.rs");

verus! {
spec fn at(c:int, w:int, d:int) -> int {
    if d < w-c { c+d } else { d-(w-c) }
}
spec fn admitted(n:u64, t:u64, w:usize) -> bool {
    n<t && t-n<=w
}
}
macro_rules! checked_wheel {
    (fn bucket($c:ident:usize,$w:ident:usize,$d:ident:usize)->usize $b:block
     fn schedule($n:ident:u64,$t:ident:u64,$k:ident:usize,$l:ident:usize)->Option<usize> $s:block
     fn ranges($x:ident:usize,$y:ident:usize,$z0:ident:usize)->(usize,usize) $f:block
     fn mask($bits:ident:u64,$lo:ident:usize,$hi:ident:usize)->u64 $g:block
     fn visits($a:ident:u64,$z:ident:u64,$m:ident:usize)->usize $v:block) => {
        verus! {
            fn bucket($c:usize,$w:usize,$d:usize)->(r:usize)
                requires $c<$w,$d<=$w,
                ensures r<$w,r==at($c as int,$w as int,$d as int),
            $b
            fn schedule($n:u64,$t:u64,$k:usize,$l:usize)->(r:Option<usize>)
                requires $k<$l,
                ensures r.is_some()==admitted($n,$t,$l),
                    r.is_some() ==> r.unwrap()<$l &&
                        r.unwrap()==at($k as int,$l as int,$t-$n-1),
            $s
            fn ranges($x:usize,$y:usize,$z0:usize)->(r:(usize,usize))
                requires $x<$y,$z0<=$y,
                ensures $x<=r.0<=$y,r.1<=$x,r.0-$x+r.1==$z0,
                    r.1>0 ==> r.0==$y,
            $f
            fn mask($bits:u64,$lo:usize,$hi:usize)->(r:u64)
                requires $lo<64,0<$hi<=64,
                ensures r==$bits & (u64::MAX << $lo) & (u64::MAX >> (64 - $hi)),
            $g
            fn visits($a:u64,$z:u64,$m:usize)->(r:usize)
                ensures r<=$m,r==if $a>=$z {0} else if $z-$a>=$m {$m as int} else {$z-$a},
            $v
        }
    };
}
wheel_steps!(checked_wheel);

verus! {
proof fn mask_select(bits:u64,lo:u64,hi:u64,i:u64)
    requires lo<64,0<hi<=64,i<64,
    ensures ((bits & (u64::MAX << lo) & (u64::MAX >> (sub(64u64, hi)))) & (1u64<<i))
        
        == (if lo<=i<hi {bits & (1u64<<i)} else {0u64}),
    {
    assert(((bits & (u64::MAX << lo) & (u64::MAX >> (sub(64u64, hi)))) & (1u64<<i))
        == (if lo<=i<hi {bits & (1u64<<i)} else {0u64}))
        by(bit_vector) requires lo<64,0<hi<=64,i<64;
}


// For every admitted entry a scan reaches its slot exactly once iff
// due. All survivors still route to their original physical bucket.
fn scan(n:u64,t:u64,target:u64,c:usize,w:usize,i:usize)
    requires c<w,admitted(n,t,w),i<w,
{
    let old=schedule(n,t,c,w).unwrap();
    let count=visits(n,target,w);
    let probe=bucket(c,w,i);
    let (end,wrap)=ranges(c,w,count);
    assert((c<=old<end || old<wrap) == (t<=target));
    assert((probe==old) == (i==t-n-1));
    assert((t<=target) == (t-n-1<count));
    let next=bucket(c,w,count);
    if t>target {
        let now=if target>n {target} else {n};
        let kept=schedule(now,t,next,w).unwrap();
        assert(kept==old);
    }
}
}
fn main() {}
