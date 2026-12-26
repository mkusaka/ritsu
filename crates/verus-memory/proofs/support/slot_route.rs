verus! {
spec fn lane_matches(word:u64,k:u64,id:u8)->bool {
    k<((word>>56u64)&7u64) && ((word>>((k*8) as u64)) & 127u64)==id as u64
}
spec fn ticket(id:u8)->spec_fn(u64)->bool {
    |word:u64|exists|k:u64|#[trigger] lane_matches(word,k,id)
}
spec fn bit(id:u8)->spec_fn(u8)->bool {
    |word:u8|word & (1u8<<id)!=0
}
}
