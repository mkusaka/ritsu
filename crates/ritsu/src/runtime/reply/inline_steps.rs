macro_rules! inline_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn settle_inline<C,R>(credit: &mut Option<C>, outcome: Option<R>) -> Option<(C,R)> {
                match outcome {
                    Some(value) => Some((credit.take().unwrap(), value)),
                    None => None,
                }
            }
        }
    };
}

// The unique runner owns both the check and the move. A cancellation
// between them closes the observer but cannot project a pinned future.
#[allow(unused_macros)]
macro_rules! reclaim_steps {
    ($emit:ident) => {
        $emit! {
            fn never_started<W>(worker: &Option<Option<W>>) -> bool {
                matches!(worker, Some(None))
            }
            fn reclaim_body<T>(unstarted: bool, body: &mut Option<T>) -> Option<T> {
                if unstarted { body.take() } else { None }
            }
        }
    };
}
