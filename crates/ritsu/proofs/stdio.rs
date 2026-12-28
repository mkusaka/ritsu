use vstd::prelude::*;
include!("../src/stdio_steps.rs");


verus! {

// Neither registering nor withdrawing a waiter consumes a byte or cancels
// an admitted job. A replacement sees Wait until publication. A successful
// completion is then partitioned into a prefix and a retained suffix.
fn replacement<E>(reply:Result<usize,E>,space:usize,Ghost(bytes):Ghost<Seq<u8>>)
    ->(out:(usize,Option<Result<(),E>>))
    requires space>0,
        match reply {Ok(n)=>bytes.len()==n,Err(_)=>bytes.len()==0},
    ensures out.0<=space,out.0<=bytes.len(),
        bytes.take(out.0 as int)+bytes.skip(out.0 as int)==bytes,
        match reply {
            Ok(n)=> if n==0 {out==(0usize,Some(Ok(())))} else {
                0<out.0 && (out.0==space || out.0==n) && out.1.is_none()
            },
            Err(e)=>out==(0usize,Some(Err(e))),
        },
{
    let submit=input_action(0,0,space,false,false);
    assert(submit==InputAction::Start);
    let pending=input_action(0,0,space,false,true);
    assert(pending==InputAction::Wait);
    let (n,mut end)=input_result(reply);
    let taken=match input_action(0,n,space,end.is_some(),false) {
        InputAction::Bytes(k)=>(k,None),
        InputAction::Terminal=>(0usize,end.take()),
        _=>{assert(false);(0usize,None)},
    };
    assert(end.is_none());
    assert(bytes.take(taken.0 as int)+bytes.skip(taken.0 as int) =~= bytes);
    taken
}
}
fn main() {}
