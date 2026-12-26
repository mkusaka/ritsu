// A ready operation wins even when its deadline has expired.
macro_rules! race_steps {
    ($emit:ident) => {
        $emit! {
            fn resolve<T,E>(value:Option<T>,expired:bool,error:E)->Option<Result<T,E>> {
                match value {
                    Some(v)=>Some(Ok(v)),
                    None=>if expired {Some(Err(error))} else {None},
                }
            }
        }
    };
}
