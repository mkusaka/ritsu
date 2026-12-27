// The enclosing mutex grants exclusive access to both the permission for
// the packed word and the payload array throughout each commit.
include!("../../verus-memory/proofs/word_cas.rs");
include!("../src/mailbox_steps.rs");

verus! {
spec fn full<T>(s:Seq<Option<T>>)->int {
    (if s[0].is_some(){1int}else{0})+(if s[1].is_some(){1int}else{0})+
    (if s[2].is_some(){1int}else{0})+(if s[3].is_some(){1int}else{0})+
    (if s[4].is_some(){1int}else{0})+(if s[5].is_some(){1int}else{0})+
    (if s[6].is_some(){1int}else{0})
}
spec fn aligned<T>(q:Seq<u8>,s:Seq<Option<T>>)->bool {
    &&& s.len()==7 && q.len()==full(s)
    &&& q.no_duplicates()
    &&& forall|i:int|0<=i<q.len() ==> #[trigger] q[i]<7 && s[q[i] as int].is_some()
}
spec fn payloads<T>(q:Seq<u8>,s:Seq<Option<T>>)->Seq<T>{
    Seq::new(q.len(),|i:int|s[q[i] as int].unwrap())
}
proof fn changed_count<T>(s:Seq<Option<T>>,i:int,v:Option<T>)
    requires s.len()==7,0<=i<7,
    ensures full(s.update(i,v))==full(s)+(if v.is_some(){1int}else{0})-(if s[i].is_some(){1int}else{0}),
{
    if i==0 {} else if i==1 {} else if i==2 {} else if i==3 {}
    else if i==4 {} else if i==5 {} else {}
}
}

macro_rules! check_slots {
    (fn vacancy<T>($s:ident:&[Option<T>;7])->Option<u8> $find:block
     fn install<T>($a:ident:&mut [Option<T>;7],$i:ident:u8,$v:ident:T) $put:block
     fn retire<T>($r:ident:&mut [Option<T>;7])->[Option<T>;7] $discard:block
     fn reclaim<T>($b:ident:&mut [Option<T>;7],$j:ident:u8)->T $take:block) => {
        verus! {
            fn vacancy<T>($s:&[Option<T>;7])->(out:Option<u8>)
                ensures out.is_some()==(full($s@)<7),
                    out.is_some() ==> out.unwrap()<7 && $s@[out.unwrap() as int].is_none(),
                    out.is_none() ==> full($s@)==7,
            $find
            fn install<T>($a:&mut [Option<T>;7],$i:u8,$v:T)
                requires $i<7,old($a)@[$i as int].is_none(),
                ensures final($a)@==old($a)@.update($i as int,Some($v)),
            $put
            fn retire<T>($r:&mut [Option<T>;7])->(out:[Option<T>;7])
                ensures out==*old($r),full(final($r)@)==0,forall|k:int|0<=k<7 ==> #[trigger] final($r)@[k].is_none(),
            $discard
            fn reclaim<T>($b:&mut [Option<T>;7],$j:u8)->(out:T)
                requires $j<7,old($b)@[$j as int].is_some(),
                ensures final($b)@==old($b)@.update($j as int,None),
                    old($b)@[$j as int]==Some(out),
            $take
        }
    }
}
mailbox_steps!(check_slots);

verus! {
spec fn next_tickets(q:Seq<u8>,op:Request)->Seq<u8> {
    match op {
        Request::Send(id)=>q.push(id),
        Request::Receive=>q.drop_first(),
        Request::Close=>q,
    }
}

// All users take the same exclusive lock. The first load and CAS observe
// the same word, so a retry would contradict the permission invariant.
fn locked_commit(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    op:Request,Ghost(b):Ghost<[u8;8]>)->(before:[u8;8])
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),
    ensures final(p).id()==cell.id(),before==b,
        !changes(b,op) ==> final(p).value()==enc(b),
        changes(b,op) ==> exists|after:[u8;8]| #[trigger] enc(after)==final(p).value() &&
            valid(after) && closed(after)==(closed(b) || op==Request::Close) &&
            contents(after)==next_tickets(contents(b),op),
{
    let ghost h=History{accepted:contents(b),delivered:seq![],sealed:closed(b)};
    let seen=decode_fifo(cell.load(Tracked(&*p)));
    proof {
        word_roundtrip(enc(b),b);
        word_roundtrip(enc(b),seen);
        assert(seen =~= b);
        assert(represents(b,h)) by {assert(seq![]+contents(b) =~= contents(b));}
    }
    let r=word_attempt(cell,Tracked(&mut *p),op,seen,Ghost(b),Ghost(h));
    proof {
        if changes(b,op) {
            let after=choose|a:[u8;8]| #[trigger] enc(a)==p.value() &&
                represents(a,committed(h,op,b)) && (clean(b) ==> clean(a));
            if op==Request::Receive {
                assert(contents(b)==seq![b[0]]+contents(after));
                assert(contents(b).drop_first() =~= contents(after));
            } else {
                assert(contents(after) =~= next_tickets(contents(b),op));
            }
            assert(valid(after) && closed(after)==(closed(b) || op==Request::Close));
        }
    }
    r.unwrap()
}

proof fn enqueue<T>(q:Seq<u8>,s:Seq<Option<T>>,id:u8,v:T)
    requires aligned(q,s),id<7,s[id as int].is_none(),
    ensures aligned(q.push(id),s.update(id as int,Some(v))),
        payloads(q.push(id),s.update(id as int,Some(v)))==payloads(q,s).push(v),
{
    let t=s.update(id as int,Some(v));
    changed_count(s,id as int,Some(v));
    assert forall|i:int|0<=i<q.len() implies #[trigger] q[i]!=id by {}
    assert(q.push(id).no_duplicates());
    assert(payloads(q.push(id),t) =~= payloads(q,s).push(v));
}

proof fn dequeue<T>(q:Seq<u8>,s:Seq<Option<T>>)
    requires aligned(q,s),q.len()>0,
    ensures aligned(q.drop_first(),s.update(q[0] as int,None)),
        payloads(q.drop_first(),s.update(q[0] as int,None))==payloads(q,s).drop_first(),
{
    let t=s.update(q[0] as int,None);
    changed_count(s,q[0] as int,None);
    let rest=q.drop_first();
    assert forall|i:int|0<=i<rest.len() implies #[trigger] rest[i]==q[i+1] && rest[i]!=q[0] by {}
    assert(rest.no_duplicates());
    assert(payloads(rest,t) =~= payloads(q,s).drop_first());
}
}

verus! {
spec fn mailbox<T>(word:u64,s:Seq<Option<T>>,values:Seq<T>,sealed:bool)->bool {
    exists|b:[u8;8]| #[trigger] enc(b)==word && valid(b) && closed(b)==sealed &&
        aligned(contents(b),s) && payloads(contents(b),s)==values
}

proof fn empty<T>(s:Seq<Option<T>>)
    requires s.len()==7,forall|i:int|0<=i<7 ==> #[trigger] s[i].is_none(),
    ensures mailbox(0,s,Seq::empty(),false),
{
    let b=[0u8,0,0,0,0,0,0,0];
    assert(enc(b)==0) by {
        header(0);
        assert forall|i:int|0<=i<8 implies #[trigger] spec_u64_to_le_bytes(0)[i]==b@[i] by {
            unpack(0,i as u64);
            let j=i as u64;
            assert((0u64>>(j*8))&255==0) by(bit_vector) requires j<8;
        }
        assert(spec_u64_to_le_bytes(0) =~= b@);
        word_roundtrip(0,b);
    }
    assert(full(s)==0) by {
        assert(s[0].is_none() && s[1].is_none() && s[2].is_none() && s[3].is_none());
        assert(s[4].is_none() && s[5].is_none() && s[6].is_none());
    }
    assert(contents(b) =~= Seq::<u8>::empty());
    assert(aligned(contents(b),s));
    assert(payloads(contents(b),s) =~= Seq::<T>::empty());
}

fn send<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],sealed:bool,value:T,Ghost(b):Ghost<[u8;8]>)->(reply:Result<(),T>)
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),sealed==closed(b),
        !sealed ==> aligned(contents(b),old(slots)@),
    ensures final(p).id()==cell.id(),reply.is_ok()==(!sealed && len(b)<7),
        reply.is_err() ==> reply==Err(value) && final(slots)@==old(slots)@ && final(p).value()==enc(b),
        reply.is_ok() ==> mailbox(final(p).value(),final(slots)@,
            payloads(contents(b),old(slots)@).push(value),false),
{
    if sealed {return Err(value);}
    if let Some(id)=vacancy(slots) {
        let before=locked_commit(cell,Tracked(&mut *p),Request::Send(id),Ghost(b));
        let status=send_status(before,id);
        assert(status.is_ok());
        proof {
            enqueue(contents(b),slots@,id,value);
            assert(exists|a:[u8;8]| #[trigger] enc(a)==p.value() && valid(a) && !closed(a)
                && contents(a)==contents(b).push(id));
        }
        install(slots,id,value);
        Ok(())
    } else {
        Err(value)
    }
}

fn receive<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],Ghost(b):Ghost<[u8;8]>)->(reply:Result<T,RecvError>)
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),
        aligned(contents(b),old(slots)@),
    ensures final(p).id()==cell.id(),reply.is_ok()==(len(b)>0),
        reply.is_err() ==> reply==Err(if closed(b){RecvError::Closed}else{RecvError::Empty})
            && final(slots)@==old(slots)@ && final(p).value()==enc(b),
        reply.is_ok() ==> reply==Ok(payloads(contents(b),old(slots)@)[0]) &&
            mailbox(final(p).value(),final(slots)@,payloads(contents(b),old(slots)@).drop_first(),closed(b)),
{
    let before=locked_commit(cell,Tracked(&mut *p),Request::Receive,Ghost(b));
    match receive_status(before) {
        Ok(id)=>{
            proof {
                assert(id==contents(b)[0]);
                dequeue(contents(b),slots@);
                assert(exists|a:[u8;8]| #[trigger] enc(a)==p.value() && valid(a) && closed(a)==closed(b)
                    && contents(a)==contents(b).drop_first());
            }
            Ok(reclaim(slots,id))
        },
        Err(e)=>Err(e),
    }
}

fn close_mailbox<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&[Option<T>;7],sealed:&mut bool,Ghost(b):Ghost<[u8;8]>)->(changed:bool)
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),*old(sealed)==closed(b),
        !*old(sealed) ==> aligned(contents(b),slots@),
    ensures final(p).id()==cell.id(),changed==!closed(b),*final(sealed),
        *old(sealed) ==> final(p).value()==old(p).value(),
        aligned(contents(b),slots@) ==> mailbox(final(p).value(),slots@,payloads(contents(b),slots@),true),
{
    if *sealed {return false;}
    *sealed=true;
    let before=locked_commit(cell,Tracked(&mut *p),Request::Close,Ghost(b));
    close_status(before)
}
}


// After the exclusive receiver retires, producers can only observe closure.
// No producer may use the residual tickets to index the empty array.
verus! {
fn discard<T>(slots:&mut [Option<T>;7],Ghost(b):Ghost<[u8;8]>)->(out:[Option<T>;7])
    requires valid(b),closed(b),aligned(contents(b),old(slots)@),
    ensures out==*old(slots),full(final(slots)@)==0,
        payloads(contents(b),out@)==payloads(contents(b),old(slots)@),
        forall|i:int|0<=i<7 ==> #[trigger] final(slots)@[i].is_none(),
{
    retire(slots)
}
}

verus! {
// Receiver retirement intentionally breaks ticket/slot alignment. The
// surviving producers use only the sealed branch, including on reentry
// from destruction of an element in the detached array.
fn retire_then_reject<T>(cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    slots:&mut [Option<T>;7],sealed:&mut bool,value:T,Ghost(b):Ghost<[u8;8]>)
    ->(out:([Option<T>;7],Result<(),T>,Ghost<[u8;8]>))
    requires old(p).id()==cell.id(),old(p).value()==enc(b),valid(b),
        *old(sealed)==closed(b),aligned(contents(b),old(slots)@),
    ensures final(p).id()==cell.id(),*final(sealed),out.0==*old(slots),out.1==Err(value),
        final(p).value()==enc(out.2@),valid(out.2@),closed(out.2@),
        full(final(slots)@)==0,forall|i:int|0<=i<7 ==> #[trigger] final(slots)@[i].is_none(),
        aligned(contents(out.2@),out.0@),
        payloads(contents(out.2@),out.0@)==payloads(contents(b),old(slots)@),
        len(b)>0 ==> !aligned(contents(out.2@),final(slots)@),
{
    let _=close_mailbox(cell,Tracked(&mut *p),slots,sealed,Ghost(b));
    let ghost c=choose|a:[u8;8]| #[trigger] enc(a)==p.value() && valid(a) && closed(a)
        && aligned(contents(a),slots@) && payloads(contents(a),slots@)==payloads(contents(b),old(slots)@);
    let detached=discard(slots,Ghost(c));
    let rejected=send(cell,Tracked(&mut *p),slots,*sealed,value,Ghost(c));
    let again=close_mailbox(cell,Tracked(&mut *p),slots,sealed,Ghost(c));
    assert(!again);
    assert(contents(c).len()==contents(b).len());
    (detached,rejected,Ghost(c))
}
}
