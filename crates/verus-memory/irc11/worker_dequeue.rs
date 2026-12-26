// Relate the actual receive response to the unique gate claim and
// generation for the exact packed dequeue that succeeded.
include!("worker_receive.rs");
verus! {
#[derive(Debug)]
enum RecvError { Empty, Closed }
spec fn packed(c:Rmw<u64>,op:Change)->bool {
    match op {
        Change::Push(id)=>c.next==bytes::planned(c.previous,id),
        Change::Pop(_)=>c.next==bytes::taken(c.previous),
        Change::Close=>c.next==c.previous | (1u64<<59),
    }
}
spec fn physical(f:Flow,j:int)->bool {
    &&& flow(f,j)
    &&& f.q[0].previous==0
    &&& forall|k:int|0<=k<=j ==> #[trigger] packed(f.q[k],f.ops[k])
}

proof fn headers(f:Flow,j:int)
    requires physical(f,j),
    ensures spec_u64_to_le_bytes(f.q[j].previous)[7]<16,
        spec_u64_to_le_bytes(f.q[j].next)[7]<16,
    decreases j,
{
    reveal(linked);
    if j==0 {
        bytes::zero_header();
    } else {
        headers(f,j-1);
        link(f.q[j-1],f.q[j]);
    }
    let c=f.q[j];
    assert(packed(c,f.ops[j]));
    match f.ops[j] {
        Change::Push(id)=>bytes::headers(c.previous,id),
        _=>bytes::headers(c.previous,0),
    }
}
}
macro_rules! dequeue_reply {
    ($send:item fn receive_status($b:ident:[u8;8])->Result<u8,RecvError> $body:block
     $close:item) => {
        verus! {
            fn receive_status($b:[u8;8])->(out:Result<u8,RecvError>)
                ensures out==if $b[7]==0 {Err(RecvError::Empty)}
                    else if $b[7]==8 {Err(RecvError::Closed)} else {Ok($b[0])},
            $body
        }
    };
}
word_reply!(dequeue_reply);

verus! {
fn commit_receive(mut current:u64,cas:Option<Result<u64,u64>>)->(out:Result<u8,RecvError>)
    requires spec_u64_to_le_bytes(current)[7]<16,
        if bytes::taken(current)==current {cas.is_none()} else {cas==Some(Ok(current))},
    ensures match out {
        Ok(id)=>cas.is_some() && rows(current)==seq![id]+rows(bytes::taken(current)),
        Err(err)=>cas.is_none() && rows(current).len()==0
            && (err==RecvError::Closed)==(spec_u64_to_le_bytes(current)[7]==8),
    },
{
    let next=bytes::take_candidate(current);
    let attempt=index_attempt!(current,next,current,cas.unwrap());
    let before=refresh_word!(current,attempt).unwrap();
    let b=vstd::bytes::u64_to_le_bytes(if cfg!(wrong_head_control) {next} else {before});
    receive_status([b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7]])
}
}

verus! {
spec fn selected_byte(f:Flow,j:int,id:u8)->bool {
    &&& id<7 && f.ops[j]==Change::Pop(id)
    &&& exists|i:int| #[trigger] source(f.q,carries_byte(id),i,j)
        && f.frames[i].post[id as int].generation==f.frames[j].pre[id as int].generation
        && f.frames[j].pre[id as int].publisher==Some(f.wakes[i].gate[f.wakes[i].claim])
        && f.q[j].end.contains(f.wakes[i].gate[f.wakes[i].claim].end)
        && forall|k:int| #[trigger] source(f.q,carries_byte(id),k,j) ==> k==i
}

fn take_owner(current:u64,cas:Result<u64,u64>,Ghost(f):Ghost<Flow>,Ghost(j):Ghost<int>)
        ->(out:Result<u8,RecvError>)
    requires physical(f,j),current==f.q[j].previous,cas==Ok(current),f.ops[j] is Pop,
    ensures out.is_ok(),selected_byte(f,j,out.unwrap()),
{
    proof {
        headers(f,j);
        assert(frame(f,j));
        assert(packed(f.q[j],f.ops[j]));
        assert(rows(current).len()==rows(f.q[j].next).len()+1);
    }
    let result=commit_receive(current,Some(cas));
    proof {
        let id=result.unwrap();
        assert(rows(current)[0]==id);
        assert(f.ops[j]==Change::Pop(id));
        let i=selection(f,id,j);
        assert(source(f.q,carries_byte(id),i,j));
    }
    result
}
}
