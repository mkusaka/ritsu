// A missing poll means cancellation before entry. A failed poll
// means the worker caught a panic. Only Pending retains the lease.
macro_rules! poll_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn settle_poll<C,T,E>(credit:&mut Option<C>,poll:Option<Result<Poll<T>,()>>,cancelled:E)
                -> Option<(C,Result<T,E>)>
            {
                let outcome=match poll {
                    Some(Ok(Poll::Pending))=>None,
                    Some(Ok(Poll::Ready(value)))=>Some(Ok(value)),
                    Some(Err(_))|None=>Some(Err(cancelled)),
                };
                settle_inline(credit,outcome)
            }
        }
    };
}
