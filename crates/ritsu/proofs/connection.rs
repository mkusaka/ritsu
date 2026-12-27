// The OS supplies both observations. The proof checks the decision
// and the exact stream or error crossing the ownership boundary.
use vstd::prelude::*;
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
fn main() {}
