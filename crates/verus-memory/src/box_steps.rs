// One bit for each of seven payload cells. This decision is executed by
// the reservation CAS loop, the release fetch_or and the Verus client.
macro_rules! box_steps {
    ($emit:ident) => {
        $emit! {
            fn released(index: u8) -> u8 {
                1u8 << index
            }
            fn select(bits: u8) -> (u8, u8) {
                let index = if bits & 1 != 0 {0u8}
                    else if bits & 2 != 0 {1u8}
                    else if bits & 4 != 0 {2u8}
                    else if bits & 8 != 0 {3u8}
                    else if bits & 16 != 0 {4u8}
                    else if bits & 32 != 0 {5u8}
                    else {6u8};
                (index, bits & !(1u8 << index))
            }
        }
    };
}
