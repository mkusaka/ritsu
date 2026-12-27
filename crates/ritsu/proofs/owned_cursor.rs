// The buffer is modeled at the post-syscall boundary. The permission
// follows the result through dispatch and one publication or discard.
include!("blocking.rs");
include!("../src/fs_steps.rs");
use vstd::simple_pptr::PPtr;

macro_rules! checked_cursor {
    (fn limit($l:ident:usize)->usize $lim:block
     fn check_count($a:ident:usize,$n:ident:usize)->Option<usize> $check:block) => {
        verus! {
            fn limit($l:usize)->(out:usize) ensures out<=$l, $lim
            fn check_count($a:usize,$n:usize)->(out:Option<usize>)
                ensures out==if $n<=$a {Some($n)} else {None},
            $check
        }
    };
    (fn finish_cursor<B,E>($b:ident:B,$len:ident:usize,$r:ident:Result<usize,E>)->(B,Result<Option<usize>,E>) $body:block) => {
        verus! {
            fn finish_cursor<B,E>($b:B,$len:usize,$r:Result<usize,E>)->(out:(B,Result<Option<usize>,E>))
                ensures out.0==$b, out.1==match $r {
                    Ok(n)=>Ok(if n<=$len{Some(n)}else{None}),
                    Err(e)=>Err(e),
                },
            $body
        }
    };
}
cursor_steps!(checked_cursor);
cursor_result!(checked_cursor);
verus! {
fn cursor_completion<E>(bytes:Vec<u8>,reported:Result<usize,E>,abandoned:bool)
    ->(out:(Vec<u8>,Result<Option<usize>,E>,bool))
    ensures out.0==bytes,out.2==abandoned,
        out.1==match reported {
            Ok(n)=>Ok(if n<=bytes.len(){Some(n)}else{None}),
            Err(e)=>Err(e),
        },
{
    let size=bytes.len();
    let (owner,Tracked(right))=PPtr::new(bytes);
    let result=finish_cursor(owner,size,reported);
    let mut queue=VecDeque::new();
    queue.push_back(if abandoned {Slot::Closed} else {Slot::Empty});
    let (mut reply,discard,_)=complete(&mut queue,false,Ok::<_,()>(result));
    let lost=discard.is_some();
    let (lease,count)=match discard {
        Some(v)=>v,
        None=>take(&mut reply).unwrap(),
    };
    (lease.into_inner(Tracked(right)),count,lost)
}
}

// Interpret the two explicit drops as consumption of distinct linear
// permissions in source order. Arc and semaphore destructors are external.
use vstd::simple_pptr::PointsTo;
macro_rules! ordered {
    (fn release_cursor<F,P,T>($f:ident:F,$p:ident:P,$o:ident:T)->T {
        drop($first:ident);
        drop($second:ident);
        $ret:ident
    }) => {
        verus! {
            fn release_cursor<W,T>($f:PPtr<W>,$p:PPtr<W>,$o:T,
                Tracked(file_right):Tracked<PointsTo<W>>,Tracked(permit_right):Tracked<PointsTo<W>>)
                ->(out:(W,W,T))
                requires file_right.pptr()==$f,permit_right.pptr()==$p,
                    file_right.is_init(),permit_right.is_init(),
                ensures out==(file_right.value(),permit_right.value(),$o),
            {
                let a=$first.into_inner(Tracked(file_right));
                let b=$second.into_inner(Tracked(permit_right));
                (a,b,$ret)
            }
        }
    };
}
cursor_release!(ordered);

// A normal return borrows precisely the descriptor protected by the
// lease, then consumes the two permissions in the checked release path.
macro_rules! checked_lease {
    ($structure:item
     impl<F,P> CursorLease<F,P> {
        fn execute<T>($this:ident,$op:ident:impl FnOnce(&F)->T)->T {
            let $out:ident = $op2:ident(&$s:ident.$borrow:ident);
            release_cursor($x:ident.$first:ident,$y:ident.$second:ident,$ret:ident)
        }
     }) => {
        verus! {
            $structure
            impl<W> CursorLease<PPtr<W>,PPtr<W>> {
                fn execute<T,A:FnOnce(&PPtr<W>)->T>($this,$op:A,
                    Tracked(f):Tracked<PointsTo<W>>,Tracked(p):Tracked<PointsTo<W>>)
                    ->(result:(W,W,T))
                    requires f.pptr()==$this.file,p.pptr()==$this.permit,
                        f.is_init(),p.is_init(),$op.requires((&$this.file,)),
                    ensures result.0==f.value(),result.1==p.value(),
                        $op.ensures((&$this.file,),result.2),
                {
                    let $out=$op2(&$s.$borrow);
                    release_cursor($x.$first,$y.$second,$ret,Tracked(f),Tracked(p))
                }
            }
        }
    };
}
cursor_lease!(checked_lease);

verus! {
spec fn requested_bytes(v:Seq<Vec<u8>>,k:nat)->nat
    recommends k<=v.len()
    decreases k,
{
    if k==0 {0} else {requested_bytes(v,(k-1) as nat)+v[k-1].len()}
}

spec fn valid_parts(v:Seq<Vec<u8>>,k:nat,cap:usize)->bool {
    requested_bytes(v,k)<=usize::MAX &&
        forall|j:int|0<=j<k ==> (#[trigger] v[j]).len()<=cap
}
}

macro_rules! checked_extent {
    (fn vector_extent($v:ident:&[Vec<u8>],$cap:ident:usize)->Option<usize> {
        let mut $i:ident=0usize;
        let mut $n:ident=Some(0usize);
        while $cursor:ident<$list:ident.len() $body:block
        $answer:ident
    }) => {
        verus! {
            fn vector_extent($v:&[Vec<u8>],$cap:usize)->(out:Option<usize>)
                ensures out.is_some()==valid_parts($v@,$v@.len(),$cap),
                    out.is_some() ==> out.unwrap()==requested_bytes($v@,$v@.len()),
            {
                let mut $i=0usize;
                let mut $n=Some(0usize);
                while $cursor<$list.len()
                    invariant $i<=$v.len(),
                        $n.is_some()==valid_parts($v@,$i as nat,$cap),
                        $n.is_some() ==> $n.unwrap()==requested_bytes($v@,$i as nat),
                    decreases $v.len()-$i,
                {
                    proof {
                        let k=$i as nat;
                        assert(requested_bytes($v@,k+1)==requested_bytes($v@,k)+$v@[k as int].len());
                        assert(valid_parts($v@,k+1,$cap)==(valid_parts($v@,k,$cap)
                            && $v@[k as int].len()<=$cap && requested_bytes($v@,k+1)<=usize::MAX)) by {
                            if valid_parts($v@,k,$cap) && $v@[k as int].len()<=$cap {
                                assert forall|j:int|0<=j<k+1 implies (#[trigger] $v@[j]).len()<=$cap by {
                                    if j>=k {assert(j==k);}
                                }
                            }
                        }
                    }
                    $body
                }
                $answer
            }
        }
    };
}
cursor_extent!(checked_extent);

verus! {
// One observer or one disposer takes the whole vector, including
// the short tail. The I/O count is measured against all segments.
fn vector_reply<E>(parts:Vec<Vec<u8>>,cap:usize,reported:Result<usize,E>,
    invalid:E,abandoned:bool)->(out:(Vec<Vec<u8>>,Result<Option<usize>,E>,bool))
    ensures out.0==parts,out.2==abandoned,
        out.1==if valid_parts(parts@,parts@.len(),cap) {
            match reported {
                Ok(n)=>Ok(if n<=requested_bytes(parts@,parts@.len()) {Some(n)} else {None}),
                Err(e)=>Err(e),
            }
        } else {Err(invalid)},
{
    let extent=vector_extent(parts.as_slice(),cap);
    let (owner,Tracked(right))=PPtr::new(parts);
    let result=match extent {
        Some(requested)=>{
            let limit=if cfg!(vector_limit_control) {usize::MAX} else {requested};
            let result=finish_cursor(owner,limit,reported);
            assert(result.1.is_ok() && result.1.unwrap().is_some()
                ==> result.1.unwrap().unwrap()<=requested);
            result
        },
        None=>(owner,Err(invalid)),
    };
    let mut queue=VecDeque::new();
    queue.push_back(if abandoned {Slot::Closed} else {Slot::Empty});
    let (mut reply,discard,_)=complete(&mut queue,false,Ok::<_,()>(result));
    let lost=discard.is_some();
    let (lease,count)=match discard {
        Some(v)=>v,
        None=>take(&mut reply).unwrap(),
    };
    (lease.into_inner(Tracked(right)),count,lost)
}
}
