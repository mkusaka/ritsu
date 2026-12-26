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

// Count physical slots after each drain pass, including the frozen suffix
// until it is actually removed. The proof emitter inserts loop invariants.
macro_rules! count_steps {
    ($emit:ident) => {
        $emit! {
            fn outstanding<T>(batch:&[Option<T>])->usize {
                let mut i=0usize;
                let mut n=0usize;
                while i < batch.len() {
                    if batch[i].is_some() { n+=1; }
                    i+=1;
                }
                n
            }
        }
    };
}
