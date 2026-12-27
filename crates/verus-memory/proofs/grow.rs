include!("ring.rs");
include!("../src/grow_steps.rs");
macro_rules! check_growth {
    (fn grow_and_push<T>($s:ident:&mut [Option<T>],$h:ident:usize,$d:ident:&mut [Option<T>],$x:ident:T)
        ->usize {
        let mut $i:ident=0usize;
        while $idx:ident < $limit:ident.len() $body:block
        $($finish:tt)*
    }) => {
        verus! {
            fn grow_and_push<T>($s:&mut [Option<T>],$h:usize,$d:&mut [Option<T>],$x:T,Ghost(q):Ghost<Seq<T>>)
                ->(out:usize)
                requires represents(old($s)@,$h,old($s).len() as usize,q),
                    old($d).len()>old($s).len(),
                    forall|j:int|0<=j<old($d).len() ==> #[trigger] old($d)@[j].is_none(),
                ensures out==q.len()+1,final($d).len()==old($d).len(),
                    represents(final($d)@,0,out,q.push($x)),
                    forall|j:int|0<=j<final($s).len() ==> #[trigger] final($s)@[j].is_none(),
            {
                let ghost cap=old($s).len() as int;
                let mut $i=0usize;
                while $idx<$limit.len()
                    invariant $i<=cap, $s.len()==cap,cap==q.len(),$d.len()==old($d).len(),
                        cap<$d.len(), cap>0 ==> $h<cap,
                        forall|j:int|0<=j<cap ==> #[trigger] $s@[pos($h as int,j,cap)]==
                            if j<$i {None} else {Some(q[j])},
                        forall|j:int|0<=j<$d.len() ==> #[trigger] $d@[j]==
                            if j<$i {Some(q[j])} else {None},
                    decreases cap-$i,
                {
                    let ghost before=$s@;
                    let ghost index=$i as int;
                    proof {
                        assert($s@[pos($h as int,index,cap)]==Some(q[index]));
                    }
                    $body;
                    proof {
                        assert forall|j:int|0<=j<cap implies #[trigger] $s@[pos($h as int,j,cap)]==
                            if j<$i {None} else {Some(q[j])} by {
                            if j!=index {
                                assert(pos($h as int,j,cap)!=pos($h as int,index,cap));
                                assert($s@[pos($h as int,j,cap)]==before[pos($h as int,j,cap)]);
                            }
                        }
                    }
                }
                proof {
                    assert forall|j:int|0<=j<$s.len() implies #[trigger] $s@[j].is_none() by {
                        let offset=if j<$h {cap+j-$h} else {j-$h};
                        assert(pos($h as int,offset,cap)==j);
                        assert($s@[pos($h as int,offset,cap)].is_none());
                    }
                }
                let result={ $($finish)* };
                proof {
                    assert forall|j:int|0<=j<$d.len() implies #[trigger] $d@[pos(0,j,$d.len() as int)]==
                        if j<result {Some(q.push($x)[j])} else {None} by {
                        assert(pos(0,j,$d.len() as int)==j);
                    }
                }
                result
            }
        }
    };
}
grow_steps!(check_growth);

verus! {
fn capacity_for(n:usize)->(out:Option<usize>)
    ensures out.is_none()==(n>usize::MAX/2),
        out.is_some() ==> out.unwrap()>n && out.unwrap()==if n<2 {4} else {2*n},
{
    growth_capacity!(n)
}

fn append<T>(slots:Vec<Option<T>>,head:usize,len:usize,x:T,Ghost(q):Ghost<Seq<T>>)
    ->(out:(Vec<Option<T>>,usize,usize))
    requires represents(slots@,head,len,q),
        len==slots.len() ==> len<=usize::MAX/2,
    ensures represents(out.0@,out.1,out.2,q.push(x)),
        len<slots.len() ==> out.0.len()==slots.len() && out.1==head,
        len==slots.len() ==> out.1==0 && out.0.len()==if len<2 {4} else {2*len},
{
    let mut source=slots;
    let mut start=head;
    let mut count=len;
    append_or_grow!(
        verus_exec_expr!(enqueue(&mut source,head,&mut count,x,Ghost(q))),
        returned,count,capacity,verus_exec_expr!({assert(false);unreachable!()}),
        verus_exec_expr!({
            assert(capacity>count);
            let mut larger=Vec::<Option<T>>::new();
            while larger.len()<capacity
                invariant larger.len()<=capacity,
                    forall|k:int|0<=k<larger.len() ==> #[trigger] larger@[k].is_none(),
                decreases capacity-larger.len(),
            {
                larger.push(None);
            }
            count=grow_and_push(&mut source,head,&mut larger,returned,Ghost(q));
            source=larger;
            start=0;
        }),
    );
    (source,start,count)
}
}
