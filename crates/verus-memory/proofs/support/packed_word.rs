// What the contracts in src/packed_steps.rs say about a word.
verus! {
spec fn stamp(w:u64,t:u8)->u64 {
    let n=w>>56;
    let offset=(n*8) as u64;
    (w & 0x00ff_ffff_ffff_ffff & !(255u64<<offset)) | ((t as u64)<<offset) |
        (((n+1) as u64)<<56)
}
spec fn shift(w:u64)->u64 {
    ((w>>8)&0x0000_ffff_ffff_ffff) | (((((w>>56) as int)-1) as u64)<<56)
}
}
