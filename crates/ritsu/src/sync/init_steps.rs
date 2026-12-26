// The initializer rechecks publication under an owned FIFO permit.
macro_rules! init_steps {
    ($emit:ident) => {
        $emit! {
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            enum Init { Read, Acquire, Run }
            fn init_step(published: bool, owns_turn: bool) -> Init {
                if published { Init::Read }
                else if owns_turn { Init::Run }
                else { Init::Acquire }
            }

            fn redirect(selected:bool, ticket:u128, broadcast_end:u128) -> bool {
                selected && ticket >= broadcast_end
            }
        }
    };
}
