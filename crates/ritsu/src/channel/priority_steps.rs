// Smaller keys have higher service priority. The entire low word is a
// unique, monotone arrival number, independent of the priority byte.
macro_rules! priority_steps {
    ($emit:ident) => {
        $emit! {
            fn order(priority:u8,sequence:u64)->u128 {
                ((u8::MAX-priority) as u128)*18446744073709551616u128 + sequence as u128
            }
            fn enqueue<T>(queue:&mut BTreeMap<u128,(u8,T)>,next:&mut u64,priority:u8,value:T)->bool {
                let key=order(priority,*next);
                let prior=queue.insert(key,(priority,value));
                assert!(prior.is_none());
                if *next==u64::MAX {true} else {*next+=1; false}
            }
        }
    };
}
