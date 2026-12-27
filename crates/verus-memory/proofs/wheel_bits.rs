include!("wheel.rs");
include!("../src/wheel_bits.rs");
use vstd::std_specs::bits::{axiom_u64_trailing_zeros,u64_trailing_zeros};

verus! {
spec fn set(bits:u64,i:u64)->bool {
    bits & (1u64 << i) != 0
}
proof fn decrease(bits:u64,i:u64,j:u64)
    requires i<64,j<64,
        (bits >> i) & 1u64 == 1u64,
        bits << sub(64u64,i) == 0u64,
    ensures bits & sub(bits,1u64)<bits,
        set(bits,i),
        set(bits & sub(bits,1u64),j)==(j>i && set(bits,j)),
{
    assert(bits & sub(bits,1u64)<bits &&
        bits & (1u64<<i)!=0u64 &&
        ((bits & sub(bits,1u64)) & (1u64<<j)!=0u64)==(j>i && bits & (1u64<<j)!=0u64))
        by(bit_vector) requires i<64,j<64,(bits>>i)&1u64==1u64,bits<<sub(64u64,i)==0u64;
}
}
verus! {
fn consume(bits:u64,j:u64)
    requires bits>0,j<64,
    ensures set(bits,u64_trailing_zeros(bits) as u64),
        set(bits,j) ==> u64_trailing_zeros(bits)<=j,
{
    let (i,rest)=take_low(bits);
    proof {
        axiom_u64_trailing_zeros(bits);
        decrease(bits,i as u64,j);
    }
    if j<i as u64 {
        assert((bits>>j)&1u64==0u64);
        assert(bits & (1u64<<j)==0u64) by(bit_vector) requires (bits>>j)&1u64==0u64;
        assert(!set(bits,j));
    }
    assert(rest<bits);
    assert(set(bits,i as u64));
    assert(set(rest,j)==(j>i && set(bits,j)));
}
}
verus! {
fn occupancy(bits:u64,index:usize,live:bool,j:u64)
    requires index<64,j<64,
{
    let new=mark(bits,index,live);
    let k=index as u64;
    assert((new & (1u64<<j)!=0u64) == (if k==j {live} else {bits & (1u64<<j)!=0u64}))
        by(bit_vector) requires k<64,j<64,
            new==if live {bits | (1u64 << k)} else {bits & !(1u64 << k)};
    assert(set(new,j)==if index==j {live} else {set(bits,j)});
}

fn partition(bits:u64,lo:usize,hi:usize,j:u64)
    requires lo<64,0<hi<=64,j<64,
{
    let mut rest=bits;
    let drained=take_range(&mut rest,lo,hi);
    let l=lo as u64;
    let h=hi as u64;
    proof {
        mask_select(bits,l,h,j);
        assert(drained==bits & (u64::MAX << l) & (u64::MAX >> sub(64u64,h)));
    }
    assert(set(drained,j)==(lo<=j<hi && set(bits,j)));
    assert((rest & (1u64<<j)!=0u64)==
        ((bits & (1u64<<j)!=0u64)!=(drained & (1u64<<j)!=0u64)))
        by(bit_vector) requires rest==bits^drained;
    assert(set(rest,j)==(!(lo<=j<hi) && set(bits,j)));
}
}

verus! {
fn peek(bits:u64,lo:usize,hi:usize,j:u64)->(found:Option<usize>)
    requires lo<64,0<hi<=64,j<64,
    ensures
        found.is_some() ==> lo<=found.unwrap()<hi && set(bits,found.unwrap() as u64),
        lo<=j<hi && set(bits,j) ==> found.is_some() && found.unwrap()<=j,
{
    let selected=mask(bits,lo,hi);
    let result=first_bit(bits,lo,hi);
    proof {
        let l=lo as u64;
        let h=hi as u64;
        mask_select(bits,l,h,j);
        assert(selected==bits & (u64::MAX << l) & (u64::MAX >> sub(64u64,h)));
        assert(set(selected,j)==(lo<=j<hi && set(bits,j)));
    }
    if let Some(bit)=result {
        consume(selected,j);
        proof {
            mask_select(bits,lo as u64,hi as u64,bit as u64);
            assert(set(selected,j) ==> bit<=j);
            assert(set(selected,bit as u64));
            assert(lo<=bit<hi && set(bits,bit as u64));
        }
    } else {
        assert(selected==0);
        assert((selected & (1u64<<j))==0u64) by(bit_vector) requires selected==0u64,j<64;
        assert(!set(selected,j));
    }
    result
}
}
