macro_rules! cleanup_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn after_cleanup<T>(result:T, cancelled:T, clean:bool) -> (T, Option<T>) {
                if clean { (result, None) } else { (cancelled, Some(result)) }
            }
        }
    };
}
