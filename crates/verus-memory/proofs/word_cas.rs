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
                    && represents(after,committed(h,op,before)) && (clean(before) ==> clean(after))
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
            if clean(seen) {normalized(seen,op,after);}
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

verus! {
// Environment changes can include recycling the whole word. Histories
// identify the accepted prefix and the deliveries already accounted for.
spec fn evolved(a:History,b:History)->bool {
    &&& a.accepted.is_prefix_of(b.accepted)
    &&& a.delivered.is_prefix_of(b.delivered)
    &&& a.sealed ==> b.sealed && a.accepted==b.accepted
}
spec fn clean(b:[u8;8])->bool {
    forall |k:int|len(b)<=k<7 ==> #[trigger] b[k]==0
}
spec fn samples(words:Seq<[u8;8]>,hs:Seq<History>)->bool {
    &&& 0<words.len()==hs.len()
    &&& forall|i:int|0<=i<words.len() ==> represents(#[trigger] words[i],hs[i]) && clean(words[i])
    &&& forall|i:int,j:int|0<=i<j<words.len() ==> evolved(#[trigger] hs[i],#[trigger] hs[j])
}

spec fn advances(a:History,b:History)->bool {
    a.accepted.len()<b.accepted.len() || a.delivered.len()<b.delivered.len() || (!a.sealed && b.sealed)
}
proof fn different(a:[u8;8],b:[u8;8],h:History,g:History)
    requires represents(a,h),represents(b,g),evolved(h,g),clean(a),clean(b),a!=b,
    ensures advances(h,g),
{
    if h==g {
        assert(contents(a).len()==contents(b).len());
        assert(a[7]==b[7]);
        assert(a =~= b) by {
            assert forall |k:int|0<=k<8 implies #[trigger] a[k]==b[k] by {
                if k<len(a) {
                    assert(contents(a)[k]==h.accepted[h.delivered.len()+k]);
                    assert(contents(b)[k]==g.accepted[g.delivered.len()+k]);
                }
            }
        }
    }
    if h.accepted.len()==g.accepted.len() {
        assert(h.accepted =~= g.accepted);
    }
    if h.delivered.len()==g.delivered.len() {
        assert(h.delivered =~= g.delivered);
    }
}
}

verus! {
proof fn normalized(b:[u8;8],op:Request,after:[u8;8])
    requires valid(b),clean(b),
        match op {
            Request::Send(t)=> b[7]<7 ==> after@==b@.update(b[7] as int,t).update(7,(b[7]+1) as u8),
            Request::Receive=>len(b)>0 ==> after==[b[1],b[2],b[3],b[4],b[5],b[6],0u8,(b[7]-1) as u8],
            Request::Close=>!closed(b) ==> after@==b@.update(7,(b[7]+8) as u8),
        },
        !changes(b,op) ==> after==b,
    ensures clean(after),
{
    assert forall |k:int|len(after)<=k<7 implies #[trigger] after[k]==0 by {
        if changes(b,op) && op==Request::Receive && k<6 {assert(b[k+1]==0);}
    }
}
}

verus! {
fn decode_fifo(word:u64)->(b:[u8;8])
    ensures enc(b)==word,
{
    let v=u64_to_le_bytes(word);
    let b=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
    proof {
        assert(v@ =~= b@);
        word_roundtrip(word,b);
    }
    b
}

fn fifo_until_quiet(
    cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    words:&Vec<[u8;8]>,Ghost(hs):Ghost<Seq<History>>,op:Request,
)->(out:(usize,[u8;8]))
    requires samples(words@,hs),old(p).id()==cell.id(),old(p).value()==enc(words@[0]),
    ensures final(p).id()==cell.id(),out.0<words.len(),out.1==words@[out.0 as int],
        forall|k:int|0<=k<out.0 ==> advances(#[trigger] hs[k],hs[k+1]),
        ({
            let i=out.0 as int;
            let j=if i+1<words.len(){i+1}else{i};
            if changes(out.1,op) {
                &&& out.1==words@[j]
                &&& op==Request::Receive ==> hs[j].delivered.len()<hs[j].accepted.len()
                    && hs[j].accepted[hs[j].delivered.len() as int]==out.1[0]
                &&& exists|after:[u8;8]| #[trigger] enc(after)==final(p).value()
                    && represents(after,committed(hs[j],op,out.1)) && clean(after)
            } else { final(p).value()==enc(words@[j]) }
        }),
{
    let mut current=cell.load(Tracked(&*p));
    let mut i=0usize;
    loop
        invariant samples(words@,hs),i<words.len(),p.id()==cell.id(),
            p.value()==current,current==enc(words@[i as int]),
            forall|k:int|0<=k<i ==> advances(#[trigger] hs[k],hs[k+1]),
        decreases words.len()-i,
    {
        let seen=decode_fifo(current);
        proof {
            word_roundtrip(current,seen);
            word_roundtrip(current,words@[i as int]);
            assert(seen =~= words@[i as int]);
        }
        let j=if i+1<words.len() {i+1} else {i};
        let now=words[j];
        if i<j {
            let _=cell.swap(Tracked(&mut *p),u64_from_le_bytes(&now));
        }
        let attempt=word_attempt(cell,Tracked(&mut *p),op,seen,Ghost(now),Ghost(hs[j as int]));
        if let Some(answer)=refresh_word!(current,attempt) {
            return (i,answer);
        }
        assert(current==enc(now));
        assert(words@[i as int]!=words@[j as int]);
        proof { different(seen,now,hs[i as int],hs[j as int]); }
        i+=1;
    }
}
}
