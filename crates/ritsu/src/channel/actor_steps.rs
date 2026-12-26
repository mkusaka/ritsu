// Admission releases the private response receiver only after the
// request has entered the mailbox. Rejection returns the original input.
macro_rules! actor_steps {
    ($emit:ident) => {
        $emit! {
            fn admitted<M,S,R>(outcome:Result<(),(M,Option<S>)>,receipt:R)->Result<R,M>{
                match outcome {
                    Ok(())=>Ok(receipt),
                    Err((message,_))=>Err(message),
                }
            }
        }
    };
}
