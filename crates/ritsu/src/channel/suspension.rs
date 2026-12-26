// Private state of a suspended FIFO operation. The receive side carries
// a unit token and the send side owns its uncommitted value.
macro_rules! suspension {
    ($emit:ident) => {
        $emit! {
            struct Suspended<P,const SEND:bool> {
                role: RetryRole<SEND>,
                payload: Option<P>,
            }
            fn suspend<P,const SEND:bool>(payload:P) -> Suspended<P,SEND> {
                Suspended { role:new_role::<SEND>(), payload:Some(payload) }
            }
            fn consume_pending<P,const SEND:bool>(pending:&mut Suspended<P,SEND>) -> P {
                pending.payload.take().unwrap()
            }
        }
    };
}
