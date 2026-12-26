verus! {
    pub open spec fn rows(word:u64)->Seq<u8> {
        let b=spec_u64_to_le_bytes(word);
        b.subrange(0, if b[7]<8 {b[7] as int} else {b[7]-8})
    }
}
