// A steal installs the destination credit and returns the displaced
// source credit for immediate release by the thief.
macro_rules! transfer_steps {
    ($emit:ident) => {
        $emit! {
            fn transfer_credit<C>(current:&mut C,mut incoming:C)->C {
                std::mem::swap(current,&mut incoming);
                incoming
            }
        }
    };
}
