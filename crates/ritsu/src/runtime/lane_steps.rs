macro_rules! lane_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn lane_mask(remaining:usize) -> u8 {
                let width = if remaining < 7 { remaining } else { 7 };
                (1u8 << width) - 1
            }
        }
    };
}
