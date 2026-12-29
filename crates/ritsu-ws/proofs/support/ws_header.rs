use crate::rules::network;
use vstd::prelude::*;

verus! {
pub proof fn data_bits(x: u8)
    requires x == 129 || x == 130,
    ensures (x & 112u8) == 0, (x & 128u8) == 128,
        (x & 15u8) == (if x == 129 { 1u8 } else { 2u8 }),
{
    assert((x & 112u8) == 0 && (x & 128u8) == 128 &&
        (x & 15u8) == (if x == 129 { 1u8 } else { 2u8 })) by(bit_vector)
        requires x == 129 || x == 130;
}

pub proof fn same_network(a: Seq<u8>, b: Seq<u8>, i: int)
    requires 2 <= i <= a.len(), i <= b.len(),
        forall|j: int| 0 <= j < i ==> #[trigger] a[j] == b[j],
    ensures network(a, i) == network(b, i),
    decreases i,
{
    reveal_with_fuel(network, 2);
    if i > 2 {
        assert(a[i - 1] == b[i - 1]);
        same_network(a, b, i - 1);
        assert(network(a, i) == ((network(a, i - 1) << 8) | a[i - 1] as u64));
        assert(network(b, i) == ((network(b, i - 1) << 8) | b[i - 1] as u64));
    }
}
}
