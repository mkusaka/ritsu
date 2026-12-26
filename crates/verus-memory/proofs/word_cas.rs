// Successful CAS uses the *current* history even if the earlier snapshot
// has reappeared. Unchanged words are rejections at the observation.
include!("words.rs");
use vstd::atomic::{PAtomicU64,PermissionU64};
verus! {
#[derive(Copy,Clone)]
enum Request { Send(u8), Receive, Close }
spec fn changes(b:[u8;8],op:Request)->bool {
    match op {Request::Send(_)=>b[7]<7,Request::Receive=>len(b)>0,Request::Close=>!closed(b)}
}
spec fn committed(h:History,op:Request,b:[u8;8])->History {
    match op {
        Request::Send(t)=>History{accepted:h.accepted.push(t),..h},
        Request::Receive=>History{delivered:h.delivered.push(b[0]),..h},
        Request::Close=>History{sealed:true,..h},
    }
}

fn word_attempt(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,op:Request,seen:[u8;8],
    Ghost(now):Ghost<[u8;8]>,Ghost(h):Ghost<History>)
    ->(out:Result<[u8;8],u64>)
    requires old(p).id()==cell.id(),old(p).value()==enc(now),represents(now,h),valid(seen),
    ensures final(p).id()==cell.id(),
        match out {
            Err(actual)=>actual==final(p).value() && actual==enc(now)
                && actual!=enc(seen) && changes(seen,op),
            Ok(before)=>before==seen && if changes(before,op) {
                &&& before==now
                &&& op==Request::Receive ==> h.delivered.len()<h.accepted.len()
                    && h.accepted[h.delivered.len() as int]==before[0]
                &&& exists|after:[u8;8]| #[trigger] enc(after)==final(p).value()
                    && represents(after,committed(h,op,before))
            } else { final(p).value()==enc(now) },
        },
{
    let current=u64_from_le_bytes(&seen);
    let byte=match op {Request::Send(t)=>t,_=>0u8};
    let candidates=fifo_equivalence(seen,byte);
    let (next,after)=match op {
        Request::Send(t)=>(send_byte(current,t),candidates.0),
        Request::Receive=>(receive_byte(current),candidates.1),
        Request::Close=>(close_word(current),candidates.2),
    };
    proof {
        word_roundtrip(current,seen);
        word_roundtrip(next,after);
        word_roundtrip(current,now);
        if current==next { assert(after =~= seen); }
        if current==enc(now) { assert(now =~= seen); }
        assert(changes(seen,op)==(current!=next));
    }
    let perm=Tracked(p);
    let reply=index_attempt!(current,next,seen,cell.compare_exchange(perm,current,next));
    proof {
        if reply.is_ok() && changes(seen,op) {
            match op {
                Request::Send(t)=>send_commit(now,after,h,t),
                Request::Receive=>pop_commit(now,after,h),
                Request::Close=>close_commit(now,after,h),
            }
            assert(enc(after)==p.value());
            assert(represents(after,committed(h,op,seen)));
        }
    }
    reply
}
}

include!("../src/word_reply.rs");
verus! {
enum SendError {Full(u8),Closed(u8)}
enum RecvError {Empty,Closed}
}
macro_rules! check_reply {
    (fn send_status($b:ident:[u8;8],$v:ident:u8)->Result<(),SendError> $send:block
     fn receive_status($c:ident:[u8;8])->Result<u8,RecvError> $recv:block
     fn close_status($d:ident:[u8;8])->bool $close:block) => {
        verus! {
            fn send_status($b:[u8;8],$v:u8)->(out:Result<(),SendError>)
                requires valid($b),
                ensures out==if closed($b) {Err(SendError::Closed($v))}
                    else if len($b)==7 {Err(SendError::Full($v))} else {Ok(())},
                    out.is_ok()==changes($b,Request::Send($v)),
            $send
            fn receive_status($c:[u8;8])->(out:Result<u8,RecvError>)
                requires valid($c),
                ensures out==if len($c)>0 {Ok($c[0])}
                    else if closed($c) {Err(RecvError::Closed)} else {Err(RecvError::Empty)},
                    out.is_ok()==changes($c,Request::Receive),
            $recv
            fn close_status($d:[u8;8])->(out:bool)
                requires valid($d),
                ensures out==changes($d,Request::Close),
            $close
        }
    };
}
word_reply!(check_reply);
