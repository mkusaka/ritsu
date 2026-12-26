include!("uring.rs");
include!("../src/drain_steps.rs");
include!("support/remaining.rs");

macro_rules! verify_retire {
    (fn retire_prefix<T,F:Fn(T)>($s:ident:&mut [Option<T>],$c:ident:bool,$f:ident:F)->usize {
        if !$ok:ident $early:block
        let mut $i:ident=0usize;
        let mut $r:ident=0usize;
        while $index:ident<$a:ident.len() $body:block
        $out:ident
    }) => {
        verus! {
            fn retire_prefix<T,F:Fn(T)>($s:&mut [Option<T>],$c:bool,$f:F)->(count:usize)
                requires forall|j:int| 0<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                    ==> $f.requires((old($s)@[j].unwrap(),)),
                ensures final($s).len()==old($s).len(),
                    if $c {
                        count==remaining(old($s)@,old($s)@.len())
                        && forall|j:int|0<=j<final($s).len() ==> (#[trigger] final($s)@[j]).is_none()
                    } else {count==0 && final($s)@==old($s)@},
            {
                if !$ok $early
                let mut $i=0usize;
                let mut $r=0usize;
                while $index<$a.len()
                    invariant $c,$r<=$i<=$s.len(),$s.len()==old($s).len(),
                        $r==remaining(old($s)@,$i as nat),
                        forall|j:int|0<=j<$i ==> (#[trigger] $s@[j]).is_none(),
                        forall|j:int|$i<=j<$s.len() ==> #[trigger] $s@[j]==old($s)@[j],
                        forall|j:int|0<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                            ==> $f.requires((old($s)@[j].unwrap(),)),
                    decreases $s.len()-$i,
                $body
                $out
            }
        }
    };
}
retire_steps!(verify_retire);
