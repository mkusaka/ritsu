// The OS supplies both observations. The proof checks the decision
// and the exact stream or error crossing the ownership boundary.
#![feature(proc_macro_hygiene)]
include!("shared/connect.rs");
include!("../src/io/connection_steps.rs");

macro_rules! verify_connection {
    (fn poll_ready($n:ident:usize)->bool $ready:block
     fn connected<S,E,A,F:FnOnce(&S)->Result<A,E>>($s:ident:S,$s0:ident:Result<Option<E>,E>,$p:ident:F)->Result<S,E> $finish:block) => {
        verus! {
            fn poll_ready($n:usize)->(ready:bool)
                ensures ready==($n>0),
            $ready

            fn connected<S,E,A,F:FnOnce(&S)->Result<A,E>>($s:S,$s0:Result<Option<E>,E>,$p:F)
                ->(out:Result<S,E>)
                requires $s0==Ok::<Option<E>,E>(None) ==> $p.requires((&$s,)),
                ensures match $s0 {
                    Err(error)=>out==Err::<S,E>(error),
                    Ok(Some(error))=>out==Err::<S,E>(error),
                    Ok(None)=>exists|reply:Result<A,E>| #[trigger] $p.ensures((&$s,),reply)
                        && out==match reply {Ok(_)=>Ok($s),Err(error)=>Err(error)},
                },
            $finish
        }
    };
}
connection_steps!(verify_connection);

// Finish a timed attempt from the two concrete socket observations.
verus! {
fn terminal_candidate(attempts:&mut Attempts,stream:usize,
    status:Result<Option<u8>,u8>,peer:Result<(),u8>,due:bool,timeout:u8)
    ->(out:Option<Result<usize,u8>>)
    requires old(attempts).is_sound(), old(attempts).failed<old(attempts).started,
    ensures
        ({
            let result=match status {
                Err(e)=>Err::<usize,u8>(e),
                Ok(Some(e))=>Err::<usize,u8>(e),
                Ok(None)=>match peer {Ok(())=>Ok(stream),Err(e)=>Err(e)},
            };
            if result.is_ok() || old(attempts).failed+1==old(attempts).addresses {
                out==Some(result)
            } else {out.is_none() && final(attempts).is_sound() && final(attempts).failed==old(attempts).failed+1}
        }),
{
    let probe=|_s:&usize| ->(r:Result<(),u8>) ensures r==peer, {peer};
    let attempt=connected(stream,status,probe);
    let obs=if cfg!(discard_connection_control) {None} else {Some(attempt)};
    let ready=resolve(obs,due,timeout);
    assert(ready==Some(Ok::<Result<usize,u8>,u8>(attempt)));
    attempts.finish(ready.unwrap().unwrap())
}
}
