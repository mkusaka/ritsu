// Executed in the checkpoint hot path and checked by the Verus client.
macro_rules! budget_steps {
    ($wrapper:ident) => {
        $wrapper! {
            pub fn charge(remaining: u32) -> (u32, bool) {
                if remaining == 0 { (0, true) } else { (remaining - 1, false) }
            }
        }
    };
}
