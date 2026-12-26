verus! {
proof fn free_mask(mask:u8)
    requires mask>=128,forall|k:u8|k<7 ==> #[trigger] free_bit(mask&127,k),
    ensures mask==255,
{
    assert(free_bit(mask&127,0));
    assert(free_bit(mask&127,1));
    assert(free_bit(mask&127,2));
    assert(free_bit(mask&127,3));
    assert(free_bit(mask&127,4));
    assert(free_bit(mask&127,5));
    assert(free_bit(mask&127,6));
    let low=mask&127;
    assert(mask==255u8) by(bit_vector)
        requires mask>=128u8,low==mask&127u8,low & (1u8<<0u8) != 0u8,low & (1u8<<1u8) != 0u8,low & (1u8<<2u8) != 0u8,
            low & (1u8<<3u8) != 0u8,low & (1u8<<4u8) != 0u8,low & (1u8<<5u8) != 0u8,low & (1u8<<6u8) != 0u8;
}
}
