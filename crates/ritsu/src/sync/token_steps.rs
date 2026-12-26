macro_rules! token_steps {
    ($emit:ident) => {
        $emit! {
            fn set_token(flag:&AtomicBool)->bool {
                flag.swap(true,Ordering::AcqRel)
            }
            fn read_token(flag:&AtomicBool)->bool {
                flag.load(Ordering::Acquire)
            }
        }
    };
}
