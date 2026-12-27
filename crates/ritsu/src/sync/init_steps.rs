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

            fn install_observer<T>(slot:&mut Option<T>, candidate:T) {
                *slot=Some(candidate);
            }

            fn publish_observers<T>(slot:&mut Option<T>) -> Option<T> {
                slot.take()
            }

            fn grant_single<W>(single:&mut BTreeMap<u128,()>, selected:&Option<(u128,W)>) {
                if let Some((ticket, _)) = selected {
                    single.insert(*ticket, ());
                }
            }

            fn finish_single(single:&mut BTreeMap<u128,()>, id:u128, end:u128) -> u128 {
                if single.remove(&id).is_some() { 0 } else { end }
            }

            fn redirect(selected:bool, ticket:u128, broadcast_end:u128) -> bool {
                selected && ticket >= broadcast_end
            }
        }
    };
}
