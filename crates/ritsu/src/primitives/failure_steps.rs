// On an existing unwind, no callback may provide a replacement panic.
// Otherwise keep the first payload and dispose of every later one.
macro_rules! failure_steps {
    ($emit:ident) => {
        $emit! {
            fn retain_failure<F>(first:&mut Option<F>,fault:F,unwinding:bool)->Option<F>{
                if !unwinding && first.is_none() {
                    *first=Some(fault);
                    None
                } else {
                    Some(fault)
                }
            }
        }
    };
}
