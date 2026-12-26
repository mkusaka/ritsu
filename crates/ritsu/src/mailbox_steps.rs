// Executed under the same mutex as the inline ticket word.
macro_rules! mailbox_steps {
    ($emit:ident) => {
        $emit! {
            fn vacancy<T>(slots: &[Option<T>;7])-> Option<u8> {
                if slots[0].is_none() {Some(0)}
                else if slots[1].is_none() {Some(1)}
                else if slots[2].is_none() {Some(2)}
                else if slots[3].is_none() {Some(3)}
                else if slots[4].is_none() {Some(4)}
                else if slots[5].is_none() {Some(5)}
                else if slots[6].is_none() {Some(6)}
                else {None}
            }
            fn install<T>(slots: &mut [Option<T>;7],id:u8,value:T) {
                slots[id as usize] = Some(value);
            }
            fn retire<T>(slots: &mut [Option<T>;7])->[Option<T>;7] {
                let mut copy=[None,None,None,None,None,None,None];
                std::mem::swap(slots,&mut copy);
                copy
            }
            fn reclaim<T>(slots: &mut [Option<T>;7],id:u8)->T {
                slots[id as usize].take().unwrap()
            }
        }
    };
}
