// An existing unwind selects the isolated callback adapter. Otherwise
// use the ordinary adapter, which can propagate a new failure.
macro_rules! finish_steps {
    ($emit:ident) => {
        $emit! {
            #[inline]
            fn finish_one<T,R>(item:T,unwinding:bool,
                guarded:impl FnOnce(T)->R,ordinary:impl FnOnce(T)->R)->R {
                if unwinding { guarded(item) } else { ordinary(item) }
            }
        }
    };
}
