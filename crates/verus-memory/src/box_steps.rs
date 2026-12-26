// One bit for each of seven payload cells. This decision is executed by
// the reservation CAS loop, the release fetch_or and the Verus client.
macro_rules! box_steps {
    ($emit:ident) => {
        $emit! {
            fn released(index: u8) -> u8 {
                1u8 << index
            }
            fn select(bits: u8) -> (u8, u8) {
                let index = bits.trailing_zeros() as u8;
                (index, bits & bits.wrapping_sub(1))
            }
        }
    };
}

macro_rules! mask_steps {
    ($emit:ident) => {
        $emit! {
            fn reserve_mask(bits: u8) -> Option<(u8, u8)> {
                if bits == 0 || bits >= 128 { None } else { Some(select(bits)) }
            }
        }
    };
}
