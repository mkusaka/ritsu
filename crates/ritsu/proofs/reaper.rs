include!("submission.rs");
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
