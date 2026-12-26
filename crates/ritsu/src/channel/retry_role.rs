// Send and receive waiters can both own ticket zero. Keep the queue
// role fixed through spurious polls, re-registration and destruction.
macro_rules! retry_role {
    ($emit:ident) => {
        $emit! {
            struct RetryRole<const SEND: bool> {
                ticket: Option<u128>,
            }
            fn new_role<const SEND: bool>() -> RetryRole<SEND> {
                RetryRole { ticket: None }
            }
            fn route<'a,Q,const SEND: bool>(readers:&'a mut Q, writers:&'a mut Q) -> &'a mut Q {
                if SEND { writers } else { readers }
            }
        }
    };
}
