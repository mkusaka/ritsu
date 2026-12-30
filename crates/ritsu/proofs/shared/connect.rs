include!("../deadline.rs");
#[path = "../../src/io/connect_steps.rs"]
mod connect_steps;
use connect_steps::*;

verus! {
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExAddress(std::net::SocketAddr);
pub uninterp spec fn v6(a: std::net::SocketAddr) -> bool;
pub assume_specification[std::net::SocketAddr::is_ipv6](a: &std::net::SocketAddr) -> (b: bool)
    ensures b == v6(*a);

// What the loop of connect.rs waits for. None denotes a timeout without a ready operation. A
// simultaneous ready value wins.
enum Event {
    Delay,
    Ended(Option<Result<usize,u8>>),
}
spec fn failed(event:Event)->bool {
    event is Ended && !(event->Ended_0 matches Some(Ok(_)))
}
spec fn failures(events:Seq<Event>,n:int)->int
    decreases n,
{
    if n<=0 {0} else {failures(events,n-1)+if failed(events[n-1]) {1int} else {0int}}
}

// The events of one list, in any order. An attempt runs whenever the loop waits, so every end of
// one is legal. The first success is the answer, and an error only comes after every address
// has failed.
fn race(addresses:usize,events:&[Event],timeout:u8)->(out:Option<Result<usize,u8>>)
    requires addresses>0,
    ensures match out {
        Some(Ok(value))=>exists|j:int| 0<=j<events.len() && #[trigger] events@[j]==Event::Ended(Some(Ok(value)))
            && forall|k:int| 0<=k<j ==> (#[trigger] events@[k] is Delay || failed(events@[k])),
        Some(Err(_))=>exists|j:int| 0<j<=events.len() && #[trigger] failures(events@,j)==addresses,
        None=>failures(events@,events.len() as int)<addresses,
    },
{
    let mut attempts=Attempts::new(addresses);
    let mut i=0usize;
    while i<events.len()
        invariant i<=events.len(), attempts.is_sound(), attempts.addresses==addresses,
            attempts.failed==failures(events@,i as int),
            forall|k:int| 0<=k<i ==> (#[trigger] events@[k] is Delay || failed(events@[k])),
        decreases events.len()-i,
    {
        if attempts.may_start() {
            let ghost before=attempts.started;
            let index=attempts.start();
            assert(index==before);
        }
        assert(attempts.failed<attempts.started);
        match &events[i] {
            Event::Delay=>{},
            Event::Ended(observed)=>{
                let result=match resolve(*observed,true,timeout).unwrap() {
                    Ok(value)=>value,
                    Err(error)=>Err(error),
                };
                proof {
                    assert(failed(events@[i as int])==result.is_err());
                    assert(failures(events@,i+1)==failures(events@,i as int)+if result.is_err() {1int} else {0int});
                }
                if let Some(answer)=attempts.finish(result) {
                    return Some(answer);
                }
            }
        }
        i+=1;
    }
    None
}
}

include!("attempt.rs");
verus! {
// One poll of a running attempt, including the operation-first tie. What is left are the addresses
// that have not failed, whether they have started or not.
fn candidate(attempts:&mut Attempts,obs:Option<Result<usize,u8>>,due:bool,timeout:u8)
    ->(out:Option<Result<usize,u8>>)
    requires old(attempts).is_sound(), old(attempts).failed<old(attempts).started,
    ensures
        observed(Attempt{left:(old(attempts).addresses-old(attempts).failed) as nat,due},
            Attempt{left:if out.is_some(){0nat}else{(final(attempts).addresses-final(attempts).failed) as nat},
                due:false},
            obs.is_some(),obs.is_some() && obs.unwrap().is_ok()),
        out.is_none() ==> final(attempts).is_sound(),
        out.is_some() && out.unwrap().is_ok() ==> out==obs,
        !due && obs.is_none() ==> *final(attempts)==*old(attempts) && out.is_none(),
{
    match resolve(obs,due,timeout) {
        None=>None,
        Some(Ok(value))=>attempts.finish(value),
        Some(Err(e))=>attempts.finish(Err(e)),
    }
}
}
