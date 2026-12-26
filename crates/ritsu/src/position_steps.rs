// A failed duplicate leaves the loan untouched. Rejection after a
// successful duplicate closes only the descriptor we would have sent.
macro_rules! position_steps {
    ($emit:ident) => {
        $emit! {
            fn attach<F,B,E>(dup:Result<F,E>,loan:B)->Result<(F,B),(E,B)> {
                match dup {
                    Ok(file)=>Ok((file,loan)),
                    Err(error)=>Err((error,loan)),
                }
            }
            pub(crate) fn release_descriptor<F,B>(file:F,loan:B)->B {
                drop(file);
                loan
            }
        }
    };
}
