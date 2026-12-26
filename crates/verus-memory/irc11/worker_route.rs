// Recover a worker wake's publication from the packed FIFO history.
include!("worker_abort.rs");
include!("../proofs/support/history_origin.rs");
mod bytes {
    include!("../proofs/words.rs");
    verus! {
    pub open spec fn rows(word:u64)->Seq<u8> {
        let b=spec_u64_to_le_bytes(word);
        b.subrange(0, if b[7]<8 {b[7] as int} else {b[7]-8})
    }
    proof fn identity(b:[u8;8])
        requires valid(b),
        ensures rows(enc(b))==contents(b),
    {
        word_roundtrip(enc(b),b);
    }
    pub closed spec fn planned(w:u64,id:u8)->u64 { send_bits(w,id) }

    pub fn candidate(w:u64,id:u8)->(out:u64)
        ensures out==planned(w,id),
            (out==w)==(spec_u64_to_le_bytes(w)[7]>=7),
            out!=w ==> rows(out)==rows(w).push(id),
    {
        let next=send_byte(w,id);
        proof {header(w);}
        if w>>56<7 {
            let v=u64_to_le_bytes(w);
            let b=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
            proof {
                assert(v@ =~= b@);
                word_roundtrip(w,b);
                assert(enc(b)==w);
                identity(b);
            }
            let (put,_,_)=fifo_equivalence(b,id);
            proof {identity(put); assert(rows(next)==rows(w).push(id)); assert(rows(next).len()==rows(w).len()+1);}
        }
        next
    }

    pub closed spec fn taken(w:u64)->u64 { recv_bits(w) }

    pub proof fn zero_header()
        ensures spec_u64_to_le_bytes(0)[7]==0,
    {
        header(0);
        assert((0u64>>56)==0) by(bit_vector);
    }

    pub proof fn headers(w:u64,id:u8)
        requires spec_u64_to_le_bytes(w)[7]<16,
        ensures spec_u64_to_le_bytes(planned(w,id))[7]<16,
            spec_u64_to_le_bytes(taken(w))[7]<16,
            spec_u64_to_le_bytes(w | (1u64<<59))[7]<16,
    {
        header(w);
        header(planned(w,id));
        header(taken(w));
        header(w | (1u64<<59));
        if w>>56<7 {stamp_bit(w,id,0);}
        if w>>56>0 {shift_bit(w,0);}
        assert((w | (1u64<<59))>>56<16) by(bit_vector) requires w>>56<16;
    }

    pub fn take_candidate(w:u64)->(out:u64)
        requires spec_u64_to_le_bytes(w)[7]<16,
        ensures out==taken(w),
            (out==w)==(spec_u64_to_le_bytes(w)[7]==0 || spec_u64_to_le_bytes(w)[7]==8),
            out!=w ==> rows(w)==seq![spec_u64_to_le_bytes(w)[0]]+rows(out),
    {
        let next=receive_byte(w);
        let v=u64_to_le_bytes(w);
        let b=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
        proof {
            assert(v@ =~= b@);
            word_roundtrip(w,b);
            assert(enc(b)==w);
            identity(b);
        }
        let (_,take,_)=fifo_equivalence(b,0);
        proof {
            identity(take);
            if len(b)>0 {
                assert(rows(w)==seq![b[0]]+rows(next));
                assert(rows(w).len()==rows(next).len()+1);
            }
        }
        next
    }

    // Bridge the actual send, receive and close bodies to the projection.
    fn changes(b:[u8;8],v:u8)->(out:(u64,u64,u64))
        requires valid(b),
        ensures b[7]<7 ==> rows(out.0)==rows(enc(b)).push(v),
            len(b)>0 ==> rows(enc(b))==seq![b[0]]+rows(out.1),
            rows(out.2)==rows(enc(b)),
    {
        let (put,take,close)=fifo_equivalence(b,v);
        proof {
            identity(b);
            identity(put);
            identity(take);
            identity(close);
        }
        (u64_from_le_bytes(&put),u64_from_le_bytes(&take),u64_from_le_bytes(&close))
    }
    }
}

use bytes::rows;
verus! {
spec fn carries_byte(id:u8)->spec_fn(u64)->bool {
    |w:u64|rows(w).contains(id)
}

struct Kick {
    gate:Seq<Rmw<u8>>,
    claim:int,
    begin:int,
}

spec fn posted_byte(c:Rmw<u64>,id:u8,w:Kick)->bool {
    &&& rows(c.next)==rows(c.previous).push(id)
    &&& c.order==commit()
    &&& burst(w.gate,w.claim,w.begin)
    &&& c.start.contains(w.gate[w.claim].end)
}

spec fn popped_byte(c:Rmw<u64>,id:u8)->bool {
    &&& c.order==commit()
    &&& rows(c.previous)==seq![id]+rows(c.next)
    &&& rows(c.previous).no_duplicates()
}

proof fn destructive(c:Rmw<u64>,id:u8)
    requires popped_byte(c,id),
    ensures removed(c,carries_byte(id)),
{
    let b=rows(c.previous);
    let a=rows(c.next);
    assert(b[0]==id);
    assert(b.contains(id));
    if a.contains(id) {
        let i=a.index_of(id);
        assert(b[1+i]==id);
        assert(b[1+i]!=b[0]);
    }
}

// A successful pop identifies the unique publication, even when earlier
// generations used the same byte and all 64 bits have repeated.
proof fn dispatch_source(q:Seq<Rmw<u64>>,wakes:Seq<Kick>,id:u8,end:int)->(i:int)
    requires id<7,chain(q,0,end),rows(q[0].previous).len()==0,popped_byte(q[end],id),
        wakes.len()==q.len(),
        forall|k:int|0<=k<end && granted(#[trigger] q[k],carries_byte(id))
            ==> posted_byte(q[k],id,wakes[k]),
    ensures source(q,carries_byte(id),i,end),chain(q,i,end),
        posted_byte(q[i],id,wakes[i]),
        q[end].end.contains(wakes[i].gate[wakes[i].claim].end),
        forall|k:int| #[trigger] source(q,carries_byte(id),k,end) ==> k==i,
{
    destructive(q[end],id);
    let present=carries_byte(id);
    let i=origin(q,present,0,end);
    assert(posted_byte(q[i],id,wakes[i]));
    let w=wakes[i];
    published(q,i,end,w.gate[w.claim].end);
    assert forall|k:int| #[trigger] source(q,carries_byte(id),k,end) implies k==i by {
        unique(q,present,i,k,end);
    }
    i
}

proof fn selected_owner(q:Seq<Rmw<u64>>,wakes:Seq<Kick>,id:u8,end:int)->(i:int)
    requires id<7,chain(q,0,end),rows(q[0].previous).len()==0,popped_byte(q[end],id),
        wakes.len()==q.len(),
        forall|k:int|0<=k<end && granted(#[trigger] q[k],carries_byte(id))
            ==> posted_byte(q[k],id,wakes[k]),
        forall|k:int| #[trigger] source(q,carries_byte(id),k,end) ==> {
            let w=wakes[k];
            &&& w.gate[w.begin].order==begin_order()
            &&& w.gate[w.begin].next==IDLE
            &&& w.gate[w.begin].start.contains(q[end].end)
        },
    ensures source(q,carries_byte(id),i,end), {
        let w=wakes[i];
        &&& w.gate[w.begin].previous==QUEUED
        &&& forall|k:int|w.claim<=k<w.begin ==>
            #[trigger] w.gate[w.begin].end.contains(w.gate[k].start)
    },
{
    let i=dispatch_source(q,wakes,id,end);
    let w=wakes[i];
    owner_begin(w.gate,w.claim,w.begin,q,i,end);
    i
}
}

verus! {
enum Change { Push(u8), Pop(u8), Close }

spec fn transition(c:Rmw<u64>,op:Change,w:Kick)->bool {
    &&& c.order==commit()
    &&& match op {
        Change::Push(id)=>posted_byte(c,id,w) && (cfg!(ticket_duplicate_control) || !rows(c.previous).contains(id)),
        Change::Pop(id)=>rows(c.previous)==seq![id]+rows(c.next),
        Change::Close=>rows(c.previous)==rows(c.next),
    }
}

// The gate protocol supplies only absence at each push. It need not
// supply uniqueness of every queue state or annotate the matching pop.
proof fn preserve(c:Rmw<u64>,op:Change,w:Kick,id:u8)
    requires transition(c,op,w),rows(c.previous).no_duplicates(),
    ensures rows(c.next).no_duplicates(),
        granted(c,carries_byte(id)) ==> posted_byte(c,id,w),
{
    let a=rows(c.previous);
    let b=rows(c.next);
    match op {
        Change::Push(byte)=>{
            if b.contains(id) && !a.contains(id) {
                let i=b.index_of(id);
                if i<a.len() {
                    assert(a[i]==id);
                    assert(a.contains(id));
                }
                assert(id==byte);
            }
            assert forall|i:int,j:int|0<=i<b.len() && 0<=j<b.len() && i!=j
                implies #[trigger] b[i]!=#[trigger] b[j] by {
                if i<a.len() && j<a.len() {assert(a[i]!=a[j]);}
                else if i<a.len() {assert(a[i]!=byte);}
                else {assert(a[j]!=byte);}
            }
        },
        Change::Pop(_)=>{
            if b.contains(id) {
                let i=b.index_of(id);
                assert(a[1+i]==id);
                assert(a.contains(id));
            }
            assert forall|i:int,j:int|0<=i<b.len() && 0<=j<b.len() && i!=j
                implies #[trigger] b[i]!=#[trigger] b[j] by {
                assert(a[1+i]!=a[1+j]);
            }
        },
        Change::Close=>{},
    }
}

proof fn prefix(q:Seq<Rmw<u64>>,ops:Seq<Change>,wakes:Seq<Kick>,id:u8,end:int)
    requires chain(q,0,end),rows(q[0].previous).len()==0,
        q.len()==ops.len()==wakes.len(),
        forall|k:int|0<=k<=end ==> transition(#[trigger] q[k],ops[k],wakes[k]),
    ensures rows(q[end].previous).no_duplicates(),rows(q[end].next).no_duplicates(),
        forall|k:int|0<=k<=end && granted(#[trigger] q[k],carries_byte(id))
            ==> posted_byte(q[k],id,wakes[k]),
    decreases end,
{
    reveal(linked);
    if end>0 {
        prefix(q,ops,wakes,id,end-1);
        link(q[end-1],q[end]);
    }
    preserve(q[end],ops[end],wakes[end],id);
}

proof fn delivery(q:Seq<Rmw<u64>>,ops:Seq<Change>,wakes:Seq<Kick>,id:u8,end:int)->(i:int)
    requires id<7,chain(q,0,end),rows(q[0].previous).len()==0,ops[end]==Change::Pop(id),
        q.len()==ops.len()==wakes.len(),
        forall|k:int|0<=k<=end ==> transition(#[trigger] q[k],ops[k],wakes[k]),
    ensures source(q,carries_byte(id),i,end),posted_byte(q[i],id,wakes[i]),
        q[end].end.contains(wakes[i].gate[wakes[i].claim].end),
        forall|k:int| #[trigger] source(q,carries_byte(id),k,end) ==> k==i,
{
    prefix(q,ops,wakes,id,end);
    dispatch_source(q,wakes,id,end)
}
}

verus! {
// Join the matching append to the abort-store history without taking an
// append index from the caller. The terminal gate swap must belong to the
// owner of the key that was actually removed.
proof fn delivered_abort(q:Seq<Rmw<u64>>,ops:Seq<Change>,wakes:Seq<Kick>,id:u8,end:int,
        stores:Seq<Abort>,index:int,init:nat,view:ThreadView,abort:int,
        before:ThreadView,after:ThreadView,msg:ThreadView,time:nat,value:bool)->(i:int)
    requires id<7,chain(q,0,end),rows(q[0].previous).len()==0,ops[end]==Change::Pop(id),
        q.len()==ops.len()==wakes.len(),
        forall|k:int|0<=k<=end ==> transition(#[trigger] q[k],ops[k],wakes[k]),
        0<=index<stores.len(),stores[0].before.hist().is_singleton(init,(false,view)),
        forall|k:int|0<=k<stores.len() ==> posted(#[trigger] stores[k]) && init<stores[k].ts,
        forall|k:int|0<k<stores.len() ==> #[trigger] stores[k].before==stores[k-1].after,
        forall|k:int| #[trigger] source(q,carries_byte(id),k,end) ==> {
            let w=wakes[k];
            &&& w.claim<=abort<w.begin
            &&& w.gate[abort].start.contains(stores[index].end)
            &&& w.gate[w.begin].order==begin_order()
            &&& w.gate[w.begin].next==IDLE
            &&& w.gate[w.begin].start.contains(q[end].end)
            &&& before.contains(w.gate[w.begin].end)
        },
        load_acquire(stores.last().after,before,after,value,time,msg),
    ensures source(q,carries_byte(id),i,end),!allowed(value),
        time>=stores[index].ts,after.contains(stores[index].start),
        publishes(wakes[i].gate[abort].previous)==(abort==wakes[i].claim),
{
    let i=delivery(q,ops,wakes,id,end);
    let w=wakes[i];
    reveal(linked);
    cancelled_in_burst(stores[index],stores,index,init,view,
        w.gate,w.claim,abort,w.begin,q,i,end,stores.last().after,before,after,msg,time,value);
    i
}
}
