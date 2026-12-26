// Advance exactly once on a nonterminal failure. Never retry a success.
macro_rules! connect_steps {
    ($emit:ident) => {
        $emit! {
            fn finish_attempt<T,E>(index:&mut usize,len:usize,result:Result<T,E>)->Option<Result<T,E>> {
                if result.is_err() && *index+1<len {
                    *index+=1;
                    None
                } else {
                    Some(result)
                }
            }
        }
    };
}
