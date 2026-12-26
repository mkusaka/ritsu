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
