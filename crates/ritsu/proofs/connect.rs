include!("deadline.rs");
include!("../src/io/connect_steps.rs");

macro_rules! checked_attempt {
    (fn finish_attempt<T,E>($i:ident:&mut usize,$n:ident:usize,$r:ident:Result<T,E>)->Option<Result<T,E>> $body:block) => {
        verus! {
            fn finish_attempt<T,E>($i:&mut usize,$n:usize,$r:Result<T,E>)->(out:Option<Result<T,E>>)
                requires *old($i)<$n,
                ensures *final($i)<$n,
                    if $r.is_ok() || *old($i)+1==$n {
                        out==Some($r) && *final($i)==*old($i)
                    } else {
                        out.is_none() && *final($i)==*old($i)+1
                    },
            $body
        }
    }
}
connect_steps!(checked_attempt);

verus! {
// A trace of terminal observations, one per address. None denotes
// timeout without a ready operation. A simultaneous ready value wins.
fn ordered(attempts:&[Option<Result<usize,u8>>],timeout:u8)->(out:(usize,Result<usize,u8>))
    requires attempts.len()>0,
    ensures out.0<attempts.len(),
        forall|j:int|0<=j<out.0 ==> !(#[trigger] attempts@[j]).is_some() || attempts@[j].unwrap().is_err(),
        out.1==if attempts@[out.0 as int].is_some() {attempts@[out.0 as int].unwrap()} else {Err(timeout)},
        out.1.is_err() ==> out.0+1==attempts.len(),
{
    let mut i=0usize;
    loop
        invariant i<attempts.len(),
            forall|j:int|0<=j<i ==> !(#[trigger] attempts@[j]).is_some() || attempts@[j].unwrap().is_err(),
        decreases attempts.len()-i,
    {
        let obs=attempts[i];
        let result=match resolve(obs,true,timeout).unwrap() {
            Ok(r)=>r,
            Err(e)=>Err(e),
        };
        let n=attempts.len();
        if let Some(v)=finish_attempt(&mut i,n,result) {
            return (i,v);
        }
    }
}
}

include!("shared/attempt.rs");
verus! {
// One poll of an active candidate, including the operation-first tie.
fn candidate(i:&mut usize,n:usize,obs:Option<Result<usize,u8>>,due:bool,timeout:u8)
    ->(out:Option<Result<usize,u8>>)
    requires *old(i)<n,
    ensures *final(i)<n,
        observed(Attempt{left:(n-*old(i)) as nat,due},
            Attempt{left:if out.is_some(){0nat}else{(n-*final(i)) as nat},due:false},
            obs.is_some(),obs.is_some() && obs.unwrap().is_ok()),
        out.is_some() && out.unwrap().is_ok() ==> out==obs,
        !due && obs.is_none() ==> *final(i)==*old(i) && out.is_none(),
{
    match resolve(obs,due,timeout) {
        None=>None,
        Some(Ok(value))=>finish_attempt(i,n,value),
        Some(Err(e))=>finish_attempt(i,n,Err(e)),
    }
}
}
