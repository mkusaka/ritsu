// Only the final consumer group discards outstanding payloads. A final
// producer seals the same FIFO and leaves it available for draining.
macro_rules! close_policy {
    ($emit:ident) => {
        $emit! {
            enum CloseKind { Explicit, ProducersGone, ConsumersGone }
            // (discard remaining payloads, isolate observer failures)
            fn policy(kind:CloseKind)->(bool,bool) {
                match kind {
                    CloseKind::Explicit=>(false,false),
                    CloseKind::ProducersGone=>(false,true),
                    CloseKind::ConsumersGone=>(true,true),
                }
            }
        }
    };
}
macro_rules! final_endpoint {
    ($shared:expr, $sending:expr) => {
        $shared.close(if $sending { CloseKind::ProducersGone } else { CloseKind::ConsumersGone })
    };
}
