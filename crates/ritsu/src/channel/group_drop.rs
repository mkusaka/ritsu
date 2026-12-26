// Only the final consumer group discards outstanding payloads. A final
// producer seals the same FIFO and leaves it available for draining.
macro_rules! final_endpoint {
    ($shared:expr, $sending:expr) => {
        $shared.close(!$sending)
    };
}
