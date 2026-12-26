macro_rules! blocking_steps {
    ($emit:ident) => {
        $emit! {
            fn finish_job<S,T,E>(sender:S, result:Result<T,E>) -> Result<(S,T),(S,E)> {
                match result {
                    Ok(value) => Ok((sender,value)),
                    Err(payload) => Err((sender,payload)),
                }
            }
        }
    };
}
