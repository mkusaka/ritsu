mod storage {
    include!("../readiness.rs");
    include!("../support/cache_return.rs");
    verus! {
        pub fn wipe(mut bytes:Vec<u8>)->(out:Vec<u8>)
            ensures out.len()==bytes.len(),forall|j:int|0<=j<out.len() ==> #[trigger] out[j]==0,
        {
            clear_bytes(bytes.as_mut_slice());
            bytes
        }
        pub fn store(entries:&mut Vec<Vec<u8>>,bytes:Vec<u8>)
            requires old(entries).len()<usize::MAX,
            ensures final(entries)@==old(entries)@.push(bytes),
        {
            recycle(entries,bytes);
        }
        pub fn put(entries:&mut Vec<Vec<u8>>,bytes:Vec<u8>)
            requires old(entries).len()<usize::MAX,
            ensures final(entries)@.len()==old(entries)@.len()+1,
                final(entries)@.drop_last()==old(entries)@,
                final(entries)@.last().len()==bytes.len(),
                forall|j:int|0<=j<bytes.len() ==> #[trigger] final(entries)@.last()@[j]==0,
        {
            store(entries,wipe(bytes));
            assert(entries@.drop_last() =~= old(entries)@);
        }
        pub fn take(entries:&mut Vec<Vec<u8>>)->(bytes:Vec<u8>)
            requires old(entries).len()>0,
            ensures final(entries)@==old(entries)@.drop_last(),bytes==old(entries)@.last(),
        {
            checkout(entries).unwrap()
        }
    }
}
