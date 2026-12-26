include!("ring.rs");
include!("../src/erase_steps.rs");
verus! {
// During the move the gap is empty, cells strictly before it have
// their final contents, and cells after it still hold the original suffix.
spec fn gap<T>(v:Seq<Option<T>>,h:int,n:int,q:Seq<T>,k:int,g:int)->bool {
    &&& 0<=h<v.len() && n==q.len() && n<=v.len() && 0<=k<=g<n
    &&& forall|j:int| 0<=j<v.len() ==> #[trigger] v[pos(h,j,v.len() as int)]
        == if j==g || j>=n {None} else if k<=j<g {Some(q[j+1])} else {Some(q[j])}
}
}
macro_rules! erase_checked {
    (fn erase_slot<T>($s:ident:&mut [Option<T>],$h:ident:usize,$n:ident:&mut usize,$k:ident:usize)
        ->Option<T> {
        let ($x:ident,mut $g:ident,mut $i:ident)=$init:block;
        while $idx:ident < *$limit:ident $body:block
        *$count:ident-=1;
        $result:ident
    }) => {
        verus! {
            fn erase_slot<T>($s:&mut [Option<T>],$h:usize,$n:&mut usize,$k:usize,Ghost(q):Ghost<Seq<T>>)
                -> (out:Option<T>)
                requires represents(old($s)@,$h,*old($n),q),$k<*old($n),
                ensures out==Some(q[$k as int]),*final($n)+1==*old($n),
                    final($s).len()==old($s).len(),
                    represents(final($s)@,$h,*final($n),q.remove($k as int)),
            {
                let ghost cap=$s.len() as int;
                let ghost h=$h as int;
                let ghost k=$k as int;
                let ($x,mut $g,mut $i)=$init;
                proof {
                    assert(old($s)@[pos(h,k,cap)]==Some(q[k]));
                    assert forall|j:int| 0<=j<cap implies #[trigger] $s@[pos(h,j,cap)]
                        == if j==k || j>=*($n) {None} else {Some(q[j])} by {
                        if j!=k {
                            assert(pos(h,j,cap)!=pos(h,k,cap));
                            assert(old($s)@[pos(h,j,cap)]==$s@[pos(h,j,cap)]);
                        }
                    }
                }
                while $idx<*$limit
                    invariant h==$h as int,k==$k as int,cap==old($s).len(),*$n==*old($n),$i<=*$n,$s.len()==cap,
                        gap($s@,h,*$n as int,q,k,$i-1),
                        $g==pos(h,$i-1,cap),$x==Some(q[k]),
                    decreases *$n-$i,
                {
                    let ghost before=$s@;
                    let ghost at=$i as int;
                    proof {
                        assert($s@[pos(h,at,cap)]==Some(q[at]));
                        assert($s@[pos(h,at-1,cap)].is_none());
                        assert(pos(h,at-1,cap)!=pos(h,at,cap));
                    }
                    $body;
                    proof {
                        assert forall|j:int| 0<=j<cap implies #[trigger] $s@[pos(h,j,cap)]
                            == if j==at || j>=*$n {None} else if k<=j<at {Some(q[j+1])} else {Some(q[j])} by {
                            if j!=at && j!=at-1 {
                                assert(pos(h,j,cap)!=pos(h,at-1,cap) && pos(h,j,cap)!=pos(h,at,cap));
                                assert(before[pos(h,j,cap)]==$s@[pos(h,j,cap)]);
                            }
                        }
                    }
                }
                *$count-=1;
                proof {
                    q.remove_ensures(k);
                    assert forall|j:int| 0<=j<cap implies #[trigger] $s@[pos(h,j,cap)]==
                        if j<*$n {Some(q.remove(k)[j])} else {None} by {}
                }
                $result
            }
        }
    };
}
erase_steps!(erase_checked);
