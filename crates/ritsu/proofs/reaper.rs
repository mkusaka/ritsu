include!("gate_loop.rs");
mod worker {
    include!("channel.rs");
    include!("../src/reaper_steps.rs");
    macro_rules! verify_reaper {
        (fn fallback<T>($s:ident:Result<(),TrySendError<T>>)->Option<T> $body:block) => {
            verus! {
                fn fallback<T>($s:Result<(),TrySendError<T>>)->(out:Option<T>)
                    ensures out==match $s {
                        Ok(())=>None,
                        Err(TrySendError::Closed(w))=>Some(w),
                        Err(TrySendError::Full(w))=>Some(w),
                    },
                $body
            }
        };
    }
    reaper_steps!(verify_reaper);
    verus! {
    pub(super) fn transfer<T>(work:T,spawned:bool,closed:bool)->(out:(bool,T))
        ensures out.0==(spawned && !closed),out.1==work,
    {
        if !spawned {return (false,work);}
        let mut inbox=VecDeque::new();
        let result=commit(&mut inbox,closed,1,work);
        match fallback(result) {
            Some(local)=>{
                assert(inbox@.len()==0);
                (false,local)
            },
            None=>{
                let remote=consume(&mut inbox,closed).unwrap();
                assert(inbox@.len()==0);
                (true,remote)
            },
        }
    }
    }
}

verus! {
// Disconnection can change the thread, never the terminal witness.
fn handoff<T>(owner:FlightRight<T>,Ghost(v):Ghost<T>,id:u64,armed:bool,
    events:Vec<(u64,i32)>,spawned:bool,closed:bool)->(out:Result<T,FlightRight<T>>)
    requires id<u64::MAX,id%256==0,holds(owner,v),size_of::<T>()>0,
    ensures out.is_ok() <==> terminal(events@,id,0,armed),
        match out {Ok(payload)=>payload==v,Err(r)=>r==owner},
{
    let (_,live)=worker::transfer(owner,spawned,closed);
    match drain_history(live,1,0,id,armed,events) {
        Ok(ready)=>Ok(release_payload(ready,Ghost(v))),
        Err(retained)=>Err(retained),
    }
}
}

verus! {
// A frozen read or write batch. Before the marker is known consumed,
// only matching data completions are usable. A single subsequent
// successful drain covers even a lost first drain. The failure branch
// returns the original allocation permission to the reaper.
fn failed_transfer<const N:usize>(gate:&Gate,owner:FlightRight<[u8;N]>,v:[u8;N],
    epoch:u64,n:usize,i:usize,pending:usize,offset:u64,write:bool,image:[u8;N],changed:usize,spawned:bool,closed:bool,
    before:Vec<(u64,i32)>,depth:usize,after:Vec<(u64,i32)>)
    ->(out:(bool,Result<[u8;N],FlightRight<[u8;N]>>))
    requires gate.wf(),0<N<=i32::MAX,holds(owner,v),size_of::<[u8;N]>()==N,
        epoch<u64::MAX/256,i<n<=256,offset<=i64::MAX,changed<=N,
        forall|j:int| changed<=j<N ==> #[trigger] image[j]==v[j],
    ensures out.1.is_ok() <==> (!out.0 || i>=consumed_prefix_spec(n,pending) ||
        terminal(before@,(epoch*256+i) as u64,pending,false) ||
        terminal(after@,(epoch*256+i) as u64,pending,depth==0)),
        match out.1 {
            Ok(bytes)=>bytes==(if !out.0 || i>=consumed_prefix_spec(n,pending) || write {v} else {image}),
            Err(r)=>out.0 && r.data==owner.data && holds(r,if write {v} else {image}),
        },
{
    let (started,stage)=start_or_return(gate,owner,v,epoch,n,i,pending,offset,write,image,changed,false,before);
    let retained=match stage {
        Ok(bytes)=>return (started,Ok(bytes)),
        Err(r)=>r,
    };
    assert(started);
    let (remote,work)=worker::transfer(retained,spawned,closed);
    assert(remote==(spawned && !closed));
    let token=data_tag(epoch,i).unwrap();
    assert(token%256==i) by(nonlinear_arith)
        requires token==epoch*256+i,i<256;
    let marker=if can_fence(n,consumed_prefix(n,pending),pending) {Marker::Queued} else {Marker::Absent};
    let armed=matches!(marker_state(marker,depth),Marker::Armed);
    match drain_history(work,n,pending,token,armed,after) {
        Ok(done)=>(true,Ok(release_payload(done,Ghost(if write {v}else{image})))),
        Err(r)=>(true,Err(r)),
    }
}
}

verus! {
// Typed allocation boundary for a fresh gate. The OS and Vec adapter
// remain outside the proof. A buffered but unentered request is never
// modified even when a fabricated matching data CQE is supplied.
fn fresh_request<const N:usize>(v:[u8;N],epoch:u64,n:usize,i:usize,pending:usize,
    offset:u64,write:bool,image:[u8;N],changed:usize,spawned:bool,closed:bool,
    before:Vec<(u64,i32)>,depth:usize,after:Vec<(u64,i32)>)
    ->(out:(bool,Result<[u8;N],FlightRight<[u8;N]>>))
    requires 0<N<=i32::MAX,size_of::<[u8;N]>()==N,
        epoch<u64::MAX/256,i<n<=256,offset<=i64::MAX,changed<=N,
        forall|j:int| changed<=j<N ==> #[trigger] image[j]==v[j],
    ensures out.1.is_ok() <==> (!out.0 || i>=consumed_prefix_spec(n,pending) ||
        terminal(before@,(epoch*256+i) as u64,pending,false) ||
        terminal(after@,(epoch*256+i) as u64,pending,depth==0)),
        match out.1 {
            Ok(bytes)=>bytes==(if !out.0 || i>=consumed_prefix_spec(n,pending) || write {v} else {image}),
            Err(r)=>out.0 && i<consumed_prefix_spec(n,pending) && holds(r,if write {v} else {image}),
        },
{
    layout_for_type_is_valid::<[u8;N]>();
    let (raw,Tracked(region),Tracked(free))=allocate(core::mem::size_of::<[u8;N]>(),core::mem::align_of::<[u8;N]>());
    let tracked mut bytes=region.into_typed::<[u8;N]>(raw.addr());
    let data=raw as *mut [u8;N];
    ptr_mut_write(data,Tracked(&mut bytes),v);
    let owner=FlightRight{data,bytes:Tracked(bytes),free:Tracked(free)};
    assert(holds(owner,v));
    let gate=Gate::new();
    failed_transfer(&gate,owner,v,epoch,n,i,pending,offset,write,image,changed,spawned,closed,before,depth,after)
}
}
