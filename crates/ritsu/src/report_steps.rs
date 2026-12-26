// Take a live listener only after enrollment and a second status load.
macro_rules! report_steps {
    ($emit:ident) => {
        $emit! {
            fn pending_report<T>(unresolved:usize,listener:T)->Option<T> {
                if unresolved==0 {None} else {Some(listener)}
            }
        }
    };
}
