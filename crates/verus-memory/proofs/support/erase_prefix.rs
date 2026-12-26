include!("../../src/prefix_steps.rs");
verus! {
spec fn prefix_gap<T>(v:Seq<Option<T>>,h:int,n:int,q:Seq<T>,k:int,g:int)->bool {
    &&& 0<=h<v.len() && n==q.len() && n<=v.len() && 0<=g<=k<n
    &&& forall|j:int|0<=j<v.len() ==> #[trigger] v[pos(h,j,v.len() as int)]==
        if j==g || j>=n {None} else if g<j<=k {Some(q[j-1])} else {Some(q[j])}
}
}
macro_rules! prefix_checked {
    (fn erase_prefix<T>($s:ident:&mut [Option<T>],$head:ident:&mut usize,$n:ident:&mut usize,$k:ident:usize)
        ->Option<T> {
        let ($x:ident,mut $g:ident,mut $i:ident)=$init:block;
        while $idx:ident>0 $body:block
        $($finish:tt)*
    }) => {
        verus! {
            fn erase_prefix<T>($s:&mut [Option<T>],$head:&mut usize,$n:&mut usize,$k:usize,Ghost(q):Ghost<Seq<T>>)
                ->(out:Option<T>)
                requires represents(old($s)@,*old($head),*old($n),q),$k<*old($n),
                ensures out==Some(q[$k as int]),*final($n)+1==*old($n),
                    final($s).len()==old($s).len(),
                    represents(final($s)@,*final($head),*final($n),q.remove($k as int)),
            {
                let ghost cap=$s.len() as int;
                let ghost h=*$head as int;
                let ghost k=$k as int;
                let ($x,mut $g,mut $i)=$init;
                proof {
                    assert(old($s)@[pos(h,k,cap)]==Some(q[k]));
                    assert forall|j:int| 0<=j<cap implies #[trigger] $s@[pos(h,j,cap)]
                        ==if j==k || j>=*$n {None} else {Some(q[j])} by {
                        if j!=k {
                            assert(pos(h,j,cap)!=pos(h,k,cap));
                            assert(old($s)@[pos(h,j,cap)]==$s@[pos(h,j,cap)]);
                        }
                    }
                }
                while $idx>0
                    invariant h==*$head as int,k==$k as int,cap==old($s).len(),*$n==*old($n),$s.len()==cap,
                        prefix_gap($s@,h,*$n as int,q,k,$i as int),
                        $g==pos(h,$i as int,cap),$x==Some(q[k]),
                    decreases $i,
                {
                    let ghost before=$s@;
                    let ghost at=$i as int;
                    proof {
                        assert($s@[pos(h,at-1,cap)]==Some(q[at-1]));
                        assert($s@[pos(h,at,cap)].is_none());
                        assert(pos(h,at-1,cap)!=pos(h,at,cap));
                    }
                    $body;
                    proof {
                        assert forall|j:int| 0<=j<cap implies #[trigger] $s@[pos(h,j,cap)]
                            ==if j==at-1 || j>=*$n {None} else if at<=j<=k {Some(q[j-1])} else {Some(q[j])} by {
                            if j!=at && j!=at-1 {
                                assert(pos(h,j,cap)!=pos(h,at-1,cap) && pos(h,j,cap)!=pos(h,at,cap));
                                assert(before[pos(h,j,cap)]==$s@[pos(h,j,cap)]);
                            }
                        }
                    }
                }
                let out={ $($finish)* };
                proof {
                    q.remove_ensures(k);
                    assert forall|j:int|0<=j<cap implies #[trigger] $s@[pos(*$head as int,j,cap)]==
                        if j<*$n {Some(q.remove(k)[j])} else {None} by {
                        if j+1<cap {assert(pos(*$head as int,j,cap)==pos(h,j+1,cap));}
                        else {assert(pos(*$head as int,j,cap)==pos(h,0,cap));}
                    }
                }
                out
            }
        }
    };
}
prefix_steps!(prefix_checked);
